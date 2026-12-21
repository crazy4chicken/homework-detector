use crate::detection::DetectionError;
use crate::input::{DetectionScope, Exclusion, RunInput, Submission, VersionManifest};
use crate::snapshot::{self, SnapshotFile};
use crate::validation;
use crate::ComparisonMode;

/// Immutable prepared run: validated scope, verified file snapshots installed
/// from the raw input, and the exclusion ledger.
#[derive(Debug)]
pub struct PreparedRun {
    pub(crate) scope: DetectionScope,
    pub(crate) mode: ComparisonMode,
    pub(crate) versions: VersionManifest,
    pub(crate) submissions: Vec<SnapshotSubmission>,
    pub(crate) sources: Vec<SnapshotSource>,
    pub(crate) exclusions: Vec<Exclusion>,
}

/// One submission retained in the prepared run, including submissions whose
/// files were all excluded. Author and language metadata are retained without
/// raw content.
pub struct SnapshotSubmission {
    pub(crate) submission_id: String,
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
    /// Validate the input, then consume it into immutable snapshots.
    ///
    /// Submissions are retained even when they have no usable files and are
    /// sorted by `submission_id` for deterministic preparation. Shared-source
    /// registry metadata from the manifest is extracted into [`SnapshotSource`]
    /// entries; raw base64 content and other request data are not retained.
    pub fn prepare(self, max_file_bytes: usize) -> Result<PreparedRun, DetectionError> {
        let scope = validation::validate(&self)?;

        let RunInput {
            manifest,
            mut submissions,
            ..
        } = self;

        let mut exclusions = Vec::new();
        submissions.sort_by(|left, right| left.submission_id.cmp(&right.submission_id));

        let submissions = submissions
            .into_iter()
            .map(|submission| {
                let Submission {
                    submission_id,
                    author_key,
                    language,
                    files,
                } = submission;
                let files = snapshot::snapshot_files(
                    files,
                    Some(&submission_id),
                    max_file_bytes,
                    &mut exclusions,
                );
                SnapshotSubmission {
                    submission_id,
                    author_key,
                    language,
                    files,
                }
            })
            .collect();

        let sources = manifest
            .shared_sources
            .into_iter()
            .map(|source| {
                let files =
                    snapshot::snapshot_files(source.files, None, max_file_bytes, &mut exclusions);
                SnapshotSource {
                    registry_id: source.registry_id,
                    provenance: source.provenance,
                    cohort_id: source.cohort_id,
                    assignment_id: source.assignment_id,
                    files,
                }
            })
            .collect();

        Ok(PreparedRun {
            scope,
            mode: manifest.mode,
            versions: manifest.versions,
            submissions,
            sources,
            exclusions,
        })
    }
}

impl PreparedRun {
    pub fn scope(&self) -> &DetectionScope {
        &self.scope
    }

    pub fn mode(&self) -> &ComparisonMode {
        &self.mode
    }

    pub fn versions(&self) -> &VersionManifest {
        &self.versions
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
