use sha2::{Digest, Sha256};

use crate::input::{Exclusion, ExclusionOwner, ExclusionReason};
use crate::{MediaType, PreparedRun, SnapshotFile, SnapshotSource, SnapshotSubmission};

const SNAPSHOT_DIGEST_DOMAIN: &[u8] = b"homework-detector/input-snapshot/v1";

/// Canonical lowercase SHA-256 digest streamed over the immutable prepared
/// snapshot: submitted and shared-source owners, their admitted files, and the
/// exclusion ledger. Content, messages, timestamps, versions, and the declared
/// digest itself are excluded.
pub(crate) fn snapshot_digest(run: &PreparedRun) -> String {
    let mut hash = Sha256::new();
    update_framed(&mut hash, SNAPSHOT_DIGEST_DOMAIN);

    // `PreparedRun::prepare` guarantees submissions are sorted by ID.
    let submissions = run.submissions();
    update_framed(&mut hash, b"submissions");
    update_u64(&mut hash, submissions.len() as u64);
    let assignment_id = run.scope().assignment_id.as_str();
    for submission in submissions {
        update_submission(&mut hash, submission, assignment_id);
    }

    let mut sources: Vec<&SnapshotSource> = run.sources().iter().collect();
    sources.sort_by(|left, right| {
        left.registry_id()
            .as_bytes()
            .cmp(right.registry_id().as_bytes())
    });
    update_framed(&mut hash, b"shared_sources");
    update_u64(&mut hash, sources.len() as u64);
    for source in sources {
        update_source(&mut hash, source);
    }

    let mut exclusions: Vec<&Exclusion> = run.exclusions().iter().collect();
    exclusions.sort_by(|left, right| {
        let (left_rank, _, left_owner) = exclusion_owner_key(&left.owner);
        let (right_rank, _, right_owner) = exclusion_owner_key(&right.owner);
        left_rank
            .cmp(&right_rank)
            .then_with(|| left_owner.as_bytes().cmp(right_owner.as_bytes()))
            .then_with(|| {
                left.file_id
                    .as_deref()
                    .map(str::as_bytes)
                    .cmp(&right.file_id.as_deref().map(str::as_bytes))
            })
            .then_with(|| {
                exclusion_reason_label(left.reason)
                    .as_bytes()
                    .cmp(exclusion_reason_label(right.reason).as_bytes())
            })
    });
    update_framed(&mut hash, b"exclusions");
    update_u64(&mut hash, exclusions.len() as u64);
    for exclusion in exclusions {
        update_exclusion(&mut hash, exclusion);
    }

    render_lowercase_hex(hash.finalize().as_slice())
}

fn update_submission(hash: &mut Sha256, submission: &SnapshotSubmission, assignment_id: &str) {
    update_framed(hash, b"submission");
    update_framed(hash, submission.submission_id().as_bytes());
    update_framed(hash, assignment_id.as_bytes());
    update_framed(hash, submission.cohort_id().as_bytes());
    update_files(hash, submission.files());
}

fn update_source(hash: &mut Sha256, source: &SnapshotSource) {
    update_framed(hash, b"shared_source");
    update_framed(hash, source.registry_id().as_bytes());
    update_framed(hash, source.provenance().as_bytes());
    update_framed(hash, source.assignment_id().as_bytes());
    update_framed(hash, source.cohort_id().as_bytes());
    update_files(hash, source.files());
}

fn update_files(hash: &mut Sha256, files: &[SnapshotFile]) {
    let mut sorted: Vec<&SnapshotFile> = files.iter().collect();
    sorted.sort_by(|left, right| left.file_id().as_bytes().cmp(right.file_id().as_bytes()));
    update_u64(hash, sorted.len() as u64);
    for file in sorted {
        update_framed(hash, file.file_id().as_bytes());
        update_framed(hash, media_type_label(*file.media_type()).as_bytes());
        update_u64(hash, file.decoded_byte_length() as u64);
        update_framed(hash, file.content_sha256().as_bytes());
    }
}

fn update_exclusion(hash: &mut Sha256, exclusion: &Exclusion) {
    let (_, kind, owner_id) = exclusion_owner_key(&exclusion.owner);
    update_framed(hash, kind.as_bytes());
    update_framed(hash, owner_id.as_bytes());
    match &exclusion.file_id {
        Some(file_id) => {
            update_u64(hash, 1);
            update_framed(hash, file_id.as_bytes());
        }
        None => update_u64(hash, 0),
    }
    update_framed(hash, exclusion_reason_label(exclusion.reason).as_bytes());
}

fn exclusion_owner_key(owner: &ExclusionOwner) -> (u8, &'static str, &str) {
    match owner {
        ExclusionOwner::Submission(owner_id) => (0, "submission", &**owner_id),
        ExclusionOwner::SharedSource(owner_id) => (1, "shared_source", &**owner_id),
    }
}

fn media_type_label(media_type: MediaType) -> &'static str {
    match media_type {
        MediaType::Text => "text",
        MediaType::Code => "code",
        MediaType::Mixed => "mixed",
    }
}

fn exclusion_reason_label(reason: ExclusionReason) -> &'static str {
    match reason {
        ExclusionReason::Unreadable => "unreadable",
        ExclusionReason::UnsafePath => "unsafe_path",
        ExclusionReason::UnsupportedMedia => "unsupported_media",
        ExclusionReason::Undecodable => "undecodable",
        ExclusionReason::HashMismatch => "hash_mismatch",
        ExclusionReason::Oversized => "oversized",
        ExclusionReason::DuplicateSubmissionId => "duplicate_submission_id",
        ExclusionReason::DuplicateFileId => "duplicate_file_id",
        ExclusionReason::MissingScope => "missing_scope",
        ExclusionReason::UnauthorizedCrossCohort => "unauthorized_cross_cohort",
        ExclusionReason::Other => "other",
    }
}

fn update_framed(hash: &mut Sha256, field: &[u8]) {
    update_u64(hash, field.len() as u64);
    hash.update(field);
}

fn update_u64(hash: &mut Sha256, value: u64) {
    hash.update(value.to_be_bytes());
}

fn render_lowercase_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut rendered = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        rendered.push(HEX[(byte >> 4) as usize] as char);
        rendered.push(HEX[(byte & 0x0f) as usize] as char);
    }
    rendered
}
