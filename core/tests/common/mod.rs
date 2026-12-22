#![allow(dead_code)]

use std::collections::BTreeMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use homework_core::{
    ComparisonMode, ComparisonScope, MediaType, NamedParameter, PreparedRun, RawFile, RunInput,
    RunManifest, Submission, TrustedRunContext, VersionManifest,
};
use sha2::{Digest, Sha256};

pub const RUN_ASSIGNMENT: &str = "assignment-1";
pub const RUN_COHORT: &str = "cohort-1";
pub const MAX_FILE_BYTES: usize = 1_048_576;
pub const MAX_TOTAL_BYTES: usize = 33_554_432;
pub const MAX_SUBMISSIONS: usize = 500;
pub const DEFAULT_FILE_ID: &str = "f1";

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest.iter() {
        hex.push_str(&format!("{:02x}", *byte));
    }
    hex
}

pub fn encode(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

pub fn param(name: &str, value: &str) -> NamedParameter {
    NamedParameter {
        name: name.to_owned(),
        value: value.to_owned(),
    }
}

pub fn versions() -> VersionManifest {
    VersionManifest {
        input_snapshot_sha256: sha256_hex(b"snapshot"),
        pipeline_version: "pipeline-1".to_owned(),
        normalization_versions: vec!["normalization-1".to_owned()],
        chunking_version: "chunking-1".to_owned(),
        candidate_index_version: None,
        candidate_index_parameters: Vec::new(),
        encoder_artifact_id: "encoder-1".to_owned(),
        encoder_artifact_sha256: sha256_hex(b"encoder"),
        tokenizer_revision: "tokenizer-1".to_owned(),
        calibration_version: None,
        threshold_policy_version: "threshold-1".to_owned(),
        configuration_version: "configuration-1".to_owned(),
        random_seed: 7,
        runtime_version: "runtime-1".to_owned(),
        handoff_version: "handoff-1".to_owned(),
    }
}

pub fn manifest_for(cohort_ids: &[&str]) -> RunManifest {
    RunManifest {
        schema_version: "schema-1".to_owned(),
        policy_version: "policy-1".to_owned(),
        run_id: "run-1".to_owned(),
        cohort_id: RUN_COHORT.to_owned(),
        assignment_id: RUN_ASSIGNMENT.to_owned(),
        comparison_scope: ComparisonScope {
            cohort_ids: cohort_ids.iter().map(|id| (*id).to_owned()).collect(),
            cross_cohort_authorized: false,
        },
        mode: ComparisonMode::Exhaustive,
        candidate_policy: None,
        shared_sources: Vec::new(),
        collaboration_groups: Vec::new(),
        versions: versions(),
    }
}

pub fn raw_file(file_id: &str, filename: &str, media_type: MediaType, content: &[u8]) -> RawFile {
    RawFile {
        file_id: file_id.to_owned(),
        filename: filename.to_owned(),
        media_type,
        content_base64: encode(content),
        content_sha256: sha256_hex(content),
    }
}

pub fn text_file(file_id: &str, content: &[u8]) -> RawFile {
    raw_file(file_id, "essay.txt", MediaType::Text, content)
}

pub fn submission(id: &str, files: Vec<RawFile>) -> Submission {
    Submission {
        submission_id: id.to_owned(),
        author_key: Some(format!("author-{id}")),
        language: Some("en".to_owned()),
        files,
    }
}

pub fn memberships(entries: &[(&str, &str)]) -> BTreeMap<String, String> {
    entries
        .iter()
        .map(|entry| (entry.0.to_owned(), entry.1.to_owned()))
        .collect()
}

pub fn input_with(
    submissions: Vec<Submission>,
    submission_cohorts: BTreeMap<String, String>,
    manifest: RunManifest,
) -> RunInput {
    RunInput {
        manifest,
        submissions,
        trusted_context: TrustedRunContext {
            submission_cohorts,
            cross_cohort_authorization: None,
        },
    }
}

/// Compute the canonical snapshot digest and record it as the declared value so
/// that `prepare` accepts the run only through real digest verification.
pub fn seal(mut run: RunInput) -> RunInput {
    let digest = match run.produce_input_snapshot_sha256() {
        Ok(digest) => digest,
        Err(error) => panic!("expected snapshot digest production to succeed: {error:?}"),
    };
    run.manifest.versions.input_snapshot_sha256 = digest;
    run
}

/// Build a real exhaustive run from `(submission_id, body)` pairs, one text
/// file per submission with a fixed file ID. Submission IDs are trusted to be
/// distinct and are sorted by preparation.
pub fn prepared(files: &[(&str, &str)]) -> PreparedRun {
    assert!(
        !files.is_empty(),
        "prepared requires at least one submission"
    );
    let submissions: Vec<Submission> = files
        .iter()
        .map(|(id, body)| submission(id, vec![text_file(DEFAULT_FILE_ID, body.as_bytes())]))
        .collect();
    let entries: Vec<(&str, &str)> = files.iter().map(|(id, _)| (*id, RUN_COHORT)).collect();
    let cohorts = memberships(&entries);
    let run = seal(input_with(
        submissions,
        cohorts,
        manifest_for(&[RUN_COHORT]),
    ));
    match run.prepare() {
        Ok(prepared) => {
            let digest = match prepared.verify_input_snapshot_sha256() {
                Ok(digest) => digest,
                Err(error) => panic!("expected prepared helper verification to succeed: {error:?}"),
            };
            assert_eq!(
                digest,
                prepared.versions().input_snapshot_sha256,
                "prepared helper must return the verified digest"
            );
            prepared
        }
        Err(error) => panic!("expected prepared helper run to succeed: {error:?}"),
    }
}

#[cfg(feature = "evaluation")]
pub mod evaluation;
