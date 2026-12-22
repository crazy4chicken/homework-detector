//! Read-only package-to-bundle projection and verified package content resolver
//! construction (REQ-065).
//!
//! The adapter consumes a fully validated canonical package (`full` or
//! `development_subset`) and its exact original bytes, projects one-to-one over
//! included rows into an `EvaluationBundle`, preserves the original verified
//! `SplitProof` unchanged, and records a separate linked projection identity.
//! Canonical package files and fields are never rewritten or resealed.

use std::collections::BTreeMap;

use crate::resolver::PackageAuthorizedContentResolver;
use crate::sha256::sha256_hex;
use crate::{
    Adjudication, DatasetError, DecodedPackage, EvaluationArtifactDigests, EvaluationBundle,
    ExampleMetadata, PACKAGE_PROJECTION_VERSION, PackageKind, PackageProjection,
    PackageProofBinding, Side, Split, decode_content_manifest_json, decode_exchange_json,
    decode_package_files, decode_package_manifest, decode_split_proof_json,
};

/// Projection scope accepted by the package-to-bundle adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageProjectionMode {
    /// Development-only handoff: accepts only `development_subset` packages
    /// and rejects full packages, test rows, test content references,
    /// held-out trigger ids, and test content access.
    DevelopmentOnly,
    /// B-controlled evaluation conversion: includes every validated split
    /// present in the package.
    IncludedSplits,
}

impl PackageProjectionMode {
    fn allows_test(self) -> bool {
        matches!(self, Self::IncludedSplits)
    }
}

/// Validated evaluation bundle and verified package-backed content resolver
/// produced together from the same package bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectedPackage {
    bundle: EvaluationBundle,
    resolver: PackageAuthorizedContentResolver,
}

impl ProjectedPackage {
    /// The projected bundle carrying the preserved package proof and linked
    /// projection provenance.
    pub fn bundle(&self) -> &EvaluationBundle {
        &self.bundle
    }

    /// The verified package-backed content resolver paired with the bundle.
    pub fn resolver(&self) -> &PackageAuthorizedContentResolver {
        &self.resolver
    }

    /// Mutable resolver access for evaluation runs over the paired bundle.
    pub fn resolver_mut(&mut self) -> &mut PackageAuthorizedContentResolver {
        &mut self.resolver
    }

    /// Borrow the paired bundle and mutable resolver together.
    pub fn as_mut_parts(&mut self) -> (&EvaluationBundle, &mut PackageAuthorizedContentResolver) {
        (&self.bundle, &mut self.resolver)
    }

    /// Consume the verified pairing into its bundle and resolver.
    pub fn into_parts(self) -> (EvaluationBundle, PackageAuthorizedContentResolver) {
        (self.bundle, self.resolver)
    }

    /// Require and verify the linked package projection at the package entry
    /// point. Legacy native-sealed bundles are not accepted here.
    pub fn verify_linked_projection(&self) -> Result<(), DatasetError> {
        if self.bundle.package_projection.is_none() {
            return Err(DatasetError::InvalidInput(
                "missing_linked_package_projection",
            ));
        }
        self.bundle.verify_linked_projection()
    }
}

/// Decode, validate, and project a canonical `full` or `development_subset`
/// package including every validated included split.
pub fn project_package_files(
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<ProjectedPackage, DatasetError> {
    let decoded = decode_package_files(files)?;
    project_validated_decoded_package(files, &decoded, PackageProjectionMode::IncludedSplits)
}

/// Decode, validate, and project a development-only package (train and
/// calibration rows only).
pub fn project_development_package_files(
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<ProjectedPackage, DatasetError> {
    preflight_development_files(files)?;
    let decoded = decode_package_files(files)?;
    project_validated_decoded_package(files, &decoded, PackageProjectionMode::DevelopmentOnly)
}

/// Project an already decoded package against the exact original package bytes.
///
/// The bytes and decoded record are checked for exact agreement before
/// projection, so mutated bytes or a mutated in-memory decoded package fail
/// closed with a typed reason and emit no partial bundle.
pub fn project_decoded_package(
    files: &BTreeMap<String, Vec<u8>>,
    decoded: &DecodedPackage,
    mode: PackageProjectionMode,
) -> Result<ProjectedPackage, DatasetError> {
    if mode == PackageProjectionMode::DevelopmentOnly {
        preflight_development_files(files)?;
    }
    let validated = decode_package_files(files)?;
    if validated.digests != decoded.digests {
        return Err(DatasetError::InvalidInput(
            "projection_package_digest_mismatch",
        ));
    }
    if &validated != decoded {
        return Err(DatasetError::InvalidInput(
            "projection_package_bytes_mismatch",
        ));
    }
    project_validated_decoded_package(files, &validated, mode)
}

fn project_validated_decoded_package(
    files: &BTreeMap<String, Vec<u8>>,
    decoded: &DecodedPackage,
    mode: PackageProjectionMode,
) -> Result<ProjectedPackage, DatasetError> {
    validate_projection_mode(decoded, mode)?;
    let split_proof_sha256 = sha256_hex(
        files
            .get("split_proof.json")
            .map(Vec::as_slice)
            .ok_or(DatasetError::InvalidInput("missing_package_artifact"))?,
    );
    let bundle = build_bundle(decoded, split_proof_sha256)?;
    let resolver = PackageAuthorizedContentResolver::from_verified_package(
        files,
        decoded,
        mode.allows_test(),
    )?;
    Ok(ProjectedPackage { bundle, resolver })
}

fn preflight_development_files(files: &BTreeMap<String, Vec<u8>>) -> Result<(), DatasetError> {
    let get = |name: &str| -> Result<&[u8], DatasetError> {
        files
            .get(name)
            .map(Vec::as_slice)
            .ok_or(DatasetError::InvalidInput("missing_package_artifact"))
    };
    let manifest = decode_package_manifest(get("manifest.json")?)?;
    if manifest.package_kind != PackageKind::DevelopmentSubset {
        return Err(DatasetError::InvalidInput(
            "full_package_in_development_projection",
        ));
    }
    let exchange = decode_exchange_json(get("exchange.json")?)?;
    if exchange
        .examples
        .iter()
        .any(|row| row.split == Split::Test)
    {
        return Err(DatasetError::InvalidInput(
            "test_split_in_development_projection",
        ));
    }
    let split_proof = decode_split_proof_json(get("split_proof.json")?)?;
    if split_proof.held_out_example_ids.is_some() {
        return Err(DatasetError::InvalidInput(
            "held_out_example_ids_in_development_projection",
        ));
    }
    let content_manifest = decode_content_manifest_json(get("content_manifest.json")?)?;
    let visible_ids: std::collections::BTreeSet<&str> = exchange
        .examples
        .iter()
        .map(|row| row.example_id.as_str())
        .collect();
    if content_manifest
        .entries
        .iter()
        .any(|entry| !visible_ids.contains(entry.example_id.as_str()))
    {
        return Err(DatasetError::InvalidInput(
            "test_content_reference_in_development_projection",
        ));
    }
    Ok(())
}

fn validate_projection_mode(
    decoded: &DecodedPackage,
    mode: PackageProjectionMode,
) -> Result<(), DatasetError> {
    if mode == PackageProjectionMode::DevelopmentOnly {
        if decoded.manifest.package_kind != PackageKind::DevelopmentSubset {
            return Err(DatasetError::InvalidInput(
                "full_package_in_development_projection",
            ));
        }
        if decoded
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
        {
            return Err(DatasetError::InvalidInput(
                "test_split_in_development_projection",
            ));
        }
        if decoded.split_proof.held_out_example_ids.is_some() {
            return Err(DatasetError::InvalidInput(
                "held_out_example_ids_in_development_projection",
            ));
        }
        let visible_ids: std::collections::BTreeSet<&str> = decoded
            .exchange
            .examples
            .iter()
            .map(|row| row.example_id.as_str())
            .collect();
        if decoded
            .content_manifest
            .entries
            .iter()
            .any(|entry| !visible_ids.contains(entry.example_id.as_str()))
        {
            return Err(DatasetError::InvalidInput(
                "test_content_reference_in_development_projection",
            ));
        }
    }
    Ok(())
}

fn build_bundle(
    decoded: &DecodedPackage,
    split_proof_sha256: String,
) -> Result<EvaluationBundle, DatasetError> {
    let rows_by_id: BTreeMap<&str, &crate::SplitExample> = decoded
        .exchange
        .examples
        .iter()
        .map(|row| (row.example_id.as_str(), row))
        .collect();
    let mut metadata = BTreeMap::new();
    let mut adjudications = BTreeMap::new();
    let mut strata = BTreeMap::new();
    let mut calibration_partition = BTreeMap::new();
    for (example_id, record) in &decoded.companion {
        let row = rows_by_id
            .get(example_id.as_str())
            .ok_or(DatasetError::InvalidInput("missing_exchange_row"))?;
        metadata.insert(
            example_id.clone(),
            ExampleMetadata {
                hard_negative_class: record.hard_negative_class,
                synthetic: record.synthetic,
                adjudication_id: record.adjudication_id.clone(),
                component_id: record.component_id.clone(),
                leakage_units: record.leakage_units.clone(),
            },
        );
        strata.insert(example_id.clone(), record.stratum.clone());
        if let Some(part) = record.calibration_part {
            calibration_partition.insert(example_id.clone(), part);
        }
        let annotation = decoded
            .annotations
            .get(&record.adjudication_id)
            .ok_or(DatasetError::InvalidInput("missing_annotation_record"))?;
        let same_order = annotation.left_id == row.left_id && annotation.right_id == row.right_id;
        let swapped_order =
            annotation.left_id == row.right_id && annotation.right_id == row.left_id;
        if !same_order && !swapped_order {
            return Err(DatasetError::InvalidInput("annotation_pair_mismatch"));
        }
        let mut supporting_spans = annotation.supporting_spans.clone();
        if swapped_order {
            for span in &mut supporting_spans {
                span.side = match span.side {
                    Side::Left => Side::Right,
                    Side::Right => Side::Left,
                };
            }
        }
        let adjudication = Adjudication {
            adjudication_id: annotation.adjudication_id.clone(),
            definition_version: annotation.definition_version.clone(),
            rationale: annotation.rationale.clone(),
            supporting_spans,
            group_id: annotation.group_id.clone(),
        };
        match adjudications.get(annotation.adjudication_id.as_str()) {
            Some(existing) if *existing == adjudication => {}
            Some(_) => {
                return Err(DatasetError::InvalidInput(
                    "reused_adjudication_side_mismatch",
                ));
            }
            None => {
                adjudications.insert(annotation.adjudication_id.clone(), adjudication);
            }
        }
    }
    for row in &decoded.exchange.examples {
        if !metadata.contains_key(&row.example_id) || !strata.contains_key(&row.example_id) {
            return Err(DatasetError::InvalidInput("missing_companion_metadata"));
        }
    }

    let binding = PackageProofBinding {
        package_id: decoded.manifest.package_id.clone(),
        package_version: decoded.manifest.package_version.clone(),
        package_kind: decoded.manifest.package_kind,
        package_sha256: decoded.digests.package_sha256.clone(),
        split_proof_sha256,
        artifact_digests: EvaluationArtifactDigests {
            exchange_sha256: decoded.split_proof.exchange_sha256.clone(),
            metadata_sha256: decoded.split_proof.metadata_sha256.clone(),
            adjudication_sha256: decoded.split_proof.adjudication_sha256.clone(),
            content_manifest_sha256: decoded.split_proof.content_manifest_sha256.clone(),
        },
        source_package_sha256: decoded.split_proof.source_package_sha256.clone(),
        source_split_proof_sha256: decoded.split_proof.source_split_proof_sha256.clone(),
    };
    let bundle_id = decoded.manifest.package_id.clone();
    let bundle_version = decoded.manifest.package_version.clone();
    let projection_sha256 = crate::canonical::linked_projection_sha256(
        &bundle_id,
        &bundle_version,
        &decoded.manifest.scope,
        &decoded.manifest.ontology_version,
        &decoded.split_proof.policy_version,
        &decoded.split_proof.seed,
        &decoded.exchange,
        &metadata,
        &adjudications,
        &strata,
        &calibration_partition,
        &decoded.content_manifest,
        &binding,
    );
    let package_projection = Some(PackageProjection {
        projection_version: PACKAGE_PROJECTION_VERSION.to_owned(),
        projection_sha256,
        package_binding: binding,
    });
    let bundle = EvaluationBundle {
        bundle_id,
        bundle_version,
        scope: decoded.manifest.scope.clone(),
        ontology_version: decoded.manifest.ontology_version.clone(),
        policy_version: decoded.split_proof.policy_version.clone(),
        seed: decoded.split_proof.seed.clone(),
        exchange: decoded.exchange.clone(),
        metadata,
        adjudications,
        strata,
        calibration_partition,
        split_proof: decoded.split_proof.clone(),
        content_manifest: decoded.content_manifest.clone(),
        package_projection,
    };
    bundle.verify_linked_projection()?;
    Ok(bundle)
}
