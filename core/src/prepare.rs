use std::collections::{BTreeMap, BTreeSet};

use crate::ComparisonMode;
use crate::detection::DetectionError;
use crate::digest;
use crate::input::{
    CandidatePolicy, CollaborationGroup, DetectionScope, Exclusion, ExclusionOwner, RunInput,
    VersionManifest,
};
use crate::snapshot::{self, SnapshotFile};
use crate::validation;

/// Immutable prepared run: validated scope, verified file snapshots installed
/// from the raw input, validated manifest policy/collaboration context, and the
/// exclusion ledger.
#[derive(Debug)]
pub struct PreparedRun {
    pub(crate) scope: DetectionScope,
    pub(crate) mode: ComparisonMode,
    pub(crate) versions: VersionManifest,
    pub(crate) candidate_policy: Option<CandidatePolicy>,
    pub(crate) collaboration_groups: Vec<CollaborationGroup>,
    pub(crate) submissions: Vec<SnapshotSubmission>,
    pub(crate) sources: Vec<SnapshotSource>,
    pub(crate) exclusions: Vec<Exclusion>,
}

/// One submission retained in the prepared run, including submissions whose
/// files were all excluded. Author, language, and trusted cohort metadata are
/// retained without raw content.
pub struct SnapshotSubmission {
    pub(crate) submission_id: String,
    pub(crate) cohort_id: String,
    pub(crate) author_key: Option<String>,
    pub(crate) language: Option<String>,
    pub(crate) files: Vec<SnapshotFile>,
}

/// One shared-source registry entry retained in the prepared run. Registry
/// metadata is preserved while raw file content becomes immutable snapshots.
pub struct SnapshotSource {
    pub(crate) registry_id: String,
    pub(crate) provenance: String,
    pub(crate) cohort_id: String,
    pub(crate) assignment_id: String,
    pub(crate) files: Vec<SnapshotFile>,
}

impl RunInput {
    /// Compute the canonical aggregate input-snapshot SHA-256 digest.
    ///
    /// Applies run-level validation except declared-digest format and
    /// equality, trusted authorization, pinned limits, and per-file
    /// admission/isolation rules as preparation to a temporary analysis. The
    /// declared `input_snapshot_sha256` value is ignored entirely, and this
    /// input is not mutated.
    pub fn produce_input_snapshot_sha256(&self) -> Result<String, DetectionError> {
        let prepared = analyze(self, false)?;
        Ok(digest::snapshot_digest(&prepared))
    }

    /// Validate the input, enforce pinned limits, then consume it into
    /// immutable snapshots and verify the aggregate input-snapshot digest.
    ///
    /// Submissions are retained even when they have no usable files and are
    /// sorted by `submission_id` for deterministic preparation. Shared-source
    /// registry metadata from the manifest is extracted into [`SnapshotSource`]
    /// entries; raw base64 content and other request data are not retained.
    pub fn prepare(mut self) -> Result<PreparedRun, DetectionError> {
        let mut prepared = analyze(&self, true)?;
        let computed = digest::snapshot_digest(&prepared);
        if computed != prepared.versions.input_snapshot_sha256 {
            return Err(snapshot_digest_mismatch());
        }
        prepared.candidate_policy = self.manifest.candidate_policy.take();
        prepared.collaboration_groups = std::mem::take(&mut self.manifest.collaboration_groups);
        Ok(prepared)
    }
}

fn analyze(
    input: &RunInput,
    require_declared_snapshot_hash: bool,
) -> Result<PreparedRun, DetectionError> {
    let scope = validation::validate(input, require_declared_snapshot_hash)?;
    snapshot::validate_decoded_size_limits(input)?;

    let manifest = &input.manifest;
    let mut exclusions = Vec::new();

    let mut submission_indices: Vec<usize> = (0..input.submissions.len()).collect();
    submission_indices.sort_by(|&left, &right| {
        input.submissions[left]
            .submission_id
            .cmp(&input.submissions[right].submission_id)
    });

    let mut submissions = Vec::with_capacity(input.submissions.len());
    for index in submission_indices {
        let submission = &input.submissions[index];
        let cohort_id = input
            .trusted_context
            .submission_cohorts
            .get(&submission.submission_id)
            .ok_or_else(missing_trusted_membership)?;
        let owner = ExclusionOwner::Submission(submission.submission_id.clone().into());
        let files = snapshot::snapshot_files(&submission.files, &owner, &mut exclusions);
        submissions.push(SnapshotSubmission {
            submission_id: submission.submission_id.clone(),
            cohort_id: cohort_id.clone(),
            author_key: submission.author_key.clone(),
            language: submission.language.clone(),
            files,
        });
    }

    let mut sources = Vec::with_capacity(manifest.shared_sources.len());
    for source in &manifest.shared_sources {
        let owner = ExclusionOwner::SharedSource(source.registry_id.clone().into());
        let files = snapshot::snapshot_files(&source.files, &owner, &mut exclusions);
        sources.push(SnapshotSource {
            registry_id: source.registry_id.clone(),
            provenance: source.provenance.clone(),
            cohort_id: source.cohort_id.clone(),
            assignment_id: source.assignment_id.clone(),
            files,
        });
    }

    let prepared = PreparedRun {
        scope,
        mode: manifest.mode,
        versions: manifest.versions.clone(),
        candidate_policy: None,
        collaboration_groups: Vec::new(),
        submissions,
        sources,
        exclusions,
    };

    if let Some(policy) = &manifest.candidate_policy {
        if let Some(ceiling) = policy.budget_pair_ceiling {
            if ceiling < prepared.mandatory_exact_duplicate_pair_count() {
                return Err(candidate_budget_below_mandatory());
            }
        }
    }

    Ok(prepared)
}

fn candidate_budget_below_mandatory() -> DetectionError {
    DetectionError {
        code: "candidate_budget_below_mandatory".to_owned(),
        message: "candidate pair budget cannot contain all mandatory exact-content pairs"
            .to_owned(),
    }
}

fn missing_trusted_membership() -> DetectionError {
    DetectionError {
        code: "missing_trusted_membership".to_owned(),
        message: "every submission requires trusted cohort membership".to_owned(),
    }
}

fn snapshot_digest_mismatch() -> DetectionError {
    DetectionError {
        code: "snapshot_digest_mismatch".to_owned(),
        message: "input snapshot digest does not match the verified snapshot".to_owned(),
    }
}

impl PreparedRun {
    /// Recompute the aggregate input-snapshot digest from the immutable
    /// prepared scope, admitted files, and exclusions, verify it against the
    /// manifest's declared digest without mutating state, and return the
    /// verified lowercase digest.
    pub fn verify_input_snapshot_sha256(&self) -> Result<String, DetectionError> {
        let computed = digest::snapshot_digest(self);
        if computed != self.versions.input_snapshot_sha256 {
            return Err(snapshot_digest_mismatch());
        }
        Ok(computed)
    }

    /// Visit each distinct unordered pair of submissions that is a mandatory
    /// exact-content candidate: any admitted file on each side has the same
    /// verified content hash. Submission indices refer to `self.submissions()`.
    pub(crate) fn visit_mandatory_exact_pairs(&self, mut visit: impl FnMut(usize, usize)) {
        let submission_count = self.submissions.len();
        if submission_count < 2 {
            return;
        }

        let mut hash_groups: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
        for (index, submission) in self.submissions.iter().enumerate() {
            let mut hashes: BTreeSet<&str> = BTreeSet::new();
            for file in submission.files() {
                hashes.insert(file.content_sha256());
            }
            for hash in hashes {
                hash_groups.entry(hash).or_default().push(index);
            }
        }

        let pair_slots = submission_count * submission_count;
        let mut seen = vec![0u64; (pair_slots + 63) / 64];
        for members in hash_groups.values() {
            for left_pos in 0..members.len() {
                for right_pos in (left_pos + 1)..members.len() {
                    let left = members[left_pos];
                    let right = members[right_pos];
                    let bit = left * submission_count + right;
                    let word = bit / 64;
                    let mask = 1u64 << (bit % 64);
                    if seen[word] & mask == 0 {
                        seen[word] |= mask;
                        visit(left, right);
                    }
                }
            }
        }
    }

    /// Count distinct mandatory exact-content candidate pairs for candidate
    /// budget acceptance.
    pub(crate) fn mandatory_exact_duplicate_pair_count(&self) -> u64 {
        let mut count = 0u64;
        self.visit_mandatory_exact_pairs(|_, _| count += 1);
        count
    }

    pub fn scope(&self) -> &DetectionScope {
        &self.scope
    }

    pub fn mode(&self) -> &ComparisonMode {
        &self.mode
    }

    pub fn versions(&self) -> &VersionManifest {
        &self.versions
    }

    /// Validated candidate policy retained from the original manifest.
    pub fn candidate_policy(&self) -> Option<&CandidatePolicy> {
        self.candidate_policy.as_ref()
    }

    /// Validated collaboration groups retained from the original manifest.
    pub fn collaboration_groups(&self) -> &[CollaborationGroup] {
        &self.collaboration_groups
    }

    pub fn submissions(&self) -> &[SnapshotSubmission] {
        &self.submissions
    }

    pub fn sources(&self) -> &[SnapshotSource] {
        &self.sources
    }

    pub fn exclusions(&self) -> &[Exclusion] {
        &self.exclusions
    }
}

impl SnapshotSubmission {
    pub fn submission_id(&self) -> &str {
        &self.submission_id
    }

    /// Trusted cohort membership resolved from `TrustedRunContext`.
    pub fn cohort_id(&self) -> &str {
        &self.cohort_id
    }

    pub fn author_key(&self) -> Option<&str> {
        self.author_key.as_deref()
    }

    pub fn language(&self) -> Option<&str> {
        self.language.as_deref()
    }

    pub fn files(&self) -> &[SnapshotFile] {
        &self.files
    }
}

impl SnapshotSource {
    pub fn registry_id(&self) -> &str {
        &self.registry_id
    }

    pub fn provenance(&self) -> &str {
        &self.provenance
    }

    pub fn cohort_id(&self) -> &str {
        &self.cohort_id
    }

    pub fn assignment_id(&self) -> &str {
        &self.assignment_id
    }

    pub fn files(&self) -> &[SnapshotFile] {
        &self.files
    }
}

impl std::fmt::Debug for SnapshotSubmission {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SnapshotSubmission")
            .field("submission_id", &self.submission_id)
            .field("cohort_id", &self.cohort_id)
            .field("file_count", &self.files.len())
            .finish()
    }
}

impl std::fmt::Debug for SnapshotSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SnapshotSource")
            .field("registry_id", &self.registry_id)
            .field("file_count", &self.files.len())
            .finish()
    }
}
