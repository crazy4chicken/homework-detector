//! Read-only in-memory package-to-bundle projection (REQ-065).
//!
//! The adapter accepts only exact canonical package bytes that pass the
//! independent package reader gate (digests, canonical JSON, typed
//! cross-validation, original-file hashes/lengths/UTF-8, and content-only
//! near-duplicate verification). It never rewrites canonical package files,
//! never re-seals the original proof, and emits either a complete validated
//! bundle (and resolver) or no result.

use std::collections::BTreeMap;

use crate::canonical::package_projection_sha256;
use crate::reader::DecodedPackage;
use crate::resolver::InMemoryAuthorizedContentResolver;
use crate::sha256::sha256_hex;
use crate::{
    Adjudication, DatasetError, EvaluationBundle, ExampleMetadata, ExampleStratum,
    PACKAGE_PROJECTION_VERSION, PackageKind, PackageProjectionBinding, PackageProjectionMode, Side,
    Split, SupportingSpan,
};

/// Require the caller mode to agree with the validated package kind and,
/// for development-only access, forbid every trace of the test split before
/// any projection or content access.
pub(crate) fn validate_package_for_projection(
    package: &DecodedPackage,
    mode: PackageProjectionMode,
) -> Result<(), DatasetError> {
    match (mode, package.manifest.package_kind) {
        (PackageProjectionMode::FullEvaluation, PackageKind::Full) => {}
        (PackageProjectionMode::FullEvaluation, PackageKind::DevelopmentSubset) => {
            return Err(DatasetError::InvalidInput(
                "full_evaluation_requires_full_package",
            ));
        }
        (PackageProjectionMode::DevelopmentOnly, PackageKind::Full) => {
            return Err(DatasetError::InvalidInput(
                "development_only_requires_development_subset",
            ));
        }
        (PackageProjectionMode::DevelopmentOnly, PackageKind::DevelopmentSubset) => {}
    }
    if package.split_proof.package_kind != package.manifest.package_kind {
        return Err(DatasetError::InvalidInput("package_kind_mismatch"));
    }
    if mode == PackageProjectionMode::DevelopmentOnly {
        if package
            .exchange
            .examples
            .iter()
            .any(|row| row.split == Split::Test)
        {
            return Err(DatasetError::InvalidInput(
                "test_rows_not_allowed_in_development_projection",
            ));
        }
        let proof = &package.split_proof;
        let proof_has_test_key = proof.counts_by_split.contains_key(&Split::Test)
            || proof.target_group_counts.contains_key(&Split::Test)
            || proof.actual_group_counts.contains_key(&Split::Test)
            || proof.target_example_counts.contains_key(&Split::Test)
            || proof.group_count_deviations.contains_key(&Split::Test)
            || proof.unit_assignments.contains_key(&Split::Test)
            || proof
                .hard_negative_class_counts
                .values()
                .any(|counts| counts.contains_key(&Split::Test));
        if proof_has_test_key {
            return Err(DatasetError::InvalidInput(
                "test_proof_key_in_development_subset",
            ));
        }
        if package
            .content_manifest
            .entries
            .iter()
            .any(|entry| !package.companion.contains_key(&entry.example_id))
        {
            return Err(DatasetError::InvalidInput("orphan_content_reference"));
        }
    }
    Ok(())
}

/// Decode and fully validate raw canonical package files, then capture the
/// exact original `split_proof.json` hash before any projection.
fn decode_for_projection(
    files: &BTreeMap<String, Vec<u8>>,
    mode: PackageProjectionMode,
) -> Result<(DecodedPackage, String), DatasetError> {
    let decoded = crate::decode_package_files(files)?;
    validate_package_for_projection(&decoded, mode)?;
    let raw_proof = files
        .get("split_proof.json")
        .ok_or(DatasetError::InvalidInput("missing_package_artifact"))?;
    if decoded.split_proof.to_json_string().as_bytes() != raw_proof.as_slice() {
        return Err(DatasetError::InvalidInput(
            "projection_proof_bytes_mismatch",
        ));
    }
    let proof_sha256 = sha256_hex(raw_proof);
    Ok((decoded, proof_sha256))
}

/// Project a fully validated package into an evaluation bundle.
///
/// A `full` package is projected only in `FullEvaluation` mode and carries
/// its validated `train`, `calibration`, and `test` rows for B-controlled
/// evaluation. A `development_subset` package is projected only in
/// `DevelopmentOnly` mode and carries only its validated `train` and
/// `calibration` rows. The original proof is copied unchanged.
///
/// The projected bundle identity/version is the verified package
/// identity/version. Its linked projection identity is stored separately in
/// `EvaluationBundle::package_projection` and is what
/// `EvaluationBundle::compute_bundle_sha256` returns.
pub fn project_package_to_bundle(
    files: &BTreeMap<String, Vec<u8>>,
    mode: PackageProjectionMode,
) -> Result<EvaluationBundle, DatasetError> {
    let (decoded, proof_sha256) = decode_for_projection(files, mode)?;
    build_bundle(&decoded, &proof_sha256, mode)
}

/// Project a validated package into a bundle and construct the authorized
/// immutable-content resolver from the same verified manifest, exchange,
/// companion/content metadata, and exact original bytes. No fallback source
/// or other package is consulted.
pub fn project_package_to_bundle_and_resolver(
    files: &BTreeMap<String, Vec<u8>>,
    mode: PackageProjectionMode,
) -> Result<(EvaluationBundle, InMemoryAuthorizedContentResolver), DatasetError> {
    let (decoded, proof_sha256) = decode_for_projection(files, mode)?;
    let bundle = build_bundle(&decoded, &proof_sha256, mode)?;
    let resolver =
        InMemoryAuthorizedContentResolver::from_validated_package(files, &decoded, mode)?;
    Ok((bundle, resolver))
}

/// Independently verify an adapter-produced bundle against the exact original
/// package bytes it claims to project from. This checks the original package
/// digest, exact `split_proof.json` hash, preserved proof, binding values, and
/// separate linked projection identity, and rejects any projection drift.
pub fn verify_projected_bundle_against_package(
    bundle: &EvaluationBundle,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<(), DatasetError> {
    let binding = bundle
        .package_projection
        .as_ref()
        .ok_or(DatasetError::InvalidInput(
            "bundle_not_projected_from_package",
        ))?;
    let (decoded, proof_sha256) = decode_for_projection(files, binding.projection_mode)?;
    if decoded.manifest.package_id != binding.package_id
        || decoded.manifest.package_version != binding.package_version
        || decoded.digests.package_sha256 != binding.package_sha256
        || proof_sha256 != binding.split_proof_sha256
    {
        return Err(DatasetError::InvalidInput(
            "projection_original_package_mismatch",
        ));
    }
    let expected = build_bundle(&decoded, &proof_sha256, binding.projection_mode)?;
    if &expected != bundle {
        return Err(DatasetError::InvalidInput(
            "projection_does_not_match_original_package",
        ));
    }
    bundle.verify_split_proof_hashes()?;
    Ok(())
}

fn build_bundle(
    decoded: &DecodedPackage,
    proof_sha256: &str,
    mode: PackageProjectionMode,
) -> Result<EvaluationBundle, DatasetError> {
    let manifest = &decoded.manifest;
    let proof = &decoded.split_proof;
    let mut metadata: BTreeMap<String, ExampleMetadata> = BTreeMap::new();
    let mut adjudications: BTreeMap<String, Adjudication> = BTreeMap::new();
    let mut strata: BTreeMap<String, ExampleStratum> = BTreeMap::new();
    let mut calibration_partition: BTreeMap<String, crate::CalibrationPart> = BTreeMap::new();

    for row in &decoded.exchange.examples {
        let companion = decoded
            .companion
            .get(&row.example_id)
            .ok_or(DatasetError::InvalidInput("missing_companion_metadata"))?;
        let annotation = decoded
            .annotations
            .get(&companion.adjudication_id)
            .ok_or(DatasetError::InvalidInput("missing_annotation_record"))?;
        let same_orientation =
            annotation.left_id == row.left_id && annotation.right_id == row.right_id;
        let swapped_orientation =
            annotation.left_id == row.right_id && annotation.right_id == row.left_id;
        if !same_orientation && !swapped_orientation {
            return Err(DatasetError::InvalidInput("annotation_pair_mismatch"));
        }
        // Bundle adjudications have no package-only left/right pair fields.
        // Gold spans in the bundle must be expressed in the exchange row's
        // orientation so their side selects the exchange left/right
        // submission. A package annotation recorded with reversed orientation
        // is projected by flipping only the span side label; file identity,
        // content hash, and raw byte offsets remain byte-exact.
        let supporting_spans: Vec<SupportingSpan> = annotation
            .supporting_spans
            .iter()
            .map(|span| {
                let side = if swapped_orientation {
                    match span.side {
                        Side::Left => Side::Right,
                        Side::Right => Side::Left,
                    }
                } else {
                    span.side
                };
                SupportingSpan {
                    side,
                    file_id: span.file_id.clone(),
                    content_sha256: span.content_sha256.clone(),
                    start_byte: span.start_byte,
                    end_byte: span.end_byte,
                }
            })
            .collect();
        let projected_adjudication = Adjudication {
            adjudication_id: annotation.adjudication_id.clone(),
            adjudicator: annotation.adjudicator.clone(),
            adjudicated_on: annotation.adjudicated_on.clone(),
            definition_version: annotation.definition_version.clone(),
            rationale: annotation.rationale.clone(),
            supporting_spans,
            group_id: annotation.group_id.clone(),
        };
        if let Some(existing) = adjudications.get(&annotation.adjudication_id) {
            if existing != &projected_adjudication {
                return Err(DatasetError::InvalidInput(
                    "projection_adjudication_orientation_conflict",
                ));
            }
        } else {
            adjudications.insert(annotation.adjudication_id.clone(), projected_adjudication);
        }
        metadata.insert(
            row.example_id.clone(),
            ExampleMetadata {
                hard_negative_class: companion.hard_negative_class,
                synthetic: companion.synthetic,
                adjudication_id: companion.adjudication_id.clone(),
                component_id: companion.component_id.clone(),
            },
        );
        strata.insert(row.example_id.clone(), companion.stratum.clone());
        if let Some(part) = companion.calibration_part {
            calibration_partition.insert(row.example_id.clone(), part);
        }
    }

    let mut bundle = EvaluationBundle {
        bundle_id: manifest.package_id.clone(),
        bundle_version: manifest.package_version.clone(),
        scope: manifest.scope.clone(),
        ontology_version: manifest.ontology_version.clone(),
        policy_version: proof.policy_version.clone(),
        seed: proof.seed.clone(),
        exchange: decoded.exchange.clone(),
        metadata,
        adjudications,
        strata,
        calibration_partition,
        split_proof: proof.clone(),
        content_manifest: decoded.content_manifest.clone(),
        package_projection: None,
    };
    let mut binding = PackageProjectionBinding {
        projection_version: PACKAGE_PROJECTION_VERSION.to_owned(),
        projection_mode: mode,
        package_id: manifest.package_id.clone(),
        package_version: manifest.package_version.clone(),
        package_sha256: decoded.digests.package_sha256.clone(),
        split_proof_sha256: proof_sha256.to_owned(),
        package_kind: manifest.package_kind,
        source_package_sha256: proof.source_package_sha256.clone(),
        source_split_proof_sha256: proof.source_split_proof_sha256.clone(),
        exchange_sha256: proof.exchange_sha256.clone(),
        metadata_sha256: proof.metadata_sha256.clone(),
        adjudication_sha256: proof.adjudication_sha256.clone(),
        content_manifest_sha256: proof.content_manifest_sha256.clone(),
        projection_sha256: String::new(),
    };
    binding.projection_sha256 = package_projection_sha256(&bundle, &binding);
    bundle.package_projection = Some(binding);
    // Verify the projected bundle, preserved proof binding, and linked
    // projection identity before releasing any value.
    bundle.verify_split_proof_hashes()?;
    Ok(bundle)
}
