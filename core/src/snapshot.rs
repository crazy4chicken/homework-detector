use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use sha2::{Digest, Sha256};

use crate::input::{Exclusion, ExclusionReason, RawFile};
use crate::MediaType;

/// Immutable validated raw file content retained for a run.
#[derive(Clone, PartialEq, Eq)]
pub struct SnapshotFile {
    file_id: String,
    filename: String,
    media_type: MediaType,
    text: String,
    content_sha256: String,
}

impl SnapshotFile {
    /// Opaque file identifier within its owner.
    pub fn file_id(&self) -> &str {
        &self.file_id
    }

    /// Original safe relative filename.
    pub fn filename(&self) -> &str {
        &self.filename
    }

    /// Declared media type.
    pub fn media_type(&self) -> &MediaType {
        &self.media_type
    }

    /// Original immutable UTF-8 content.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Verified lowercase SHA-256 digest of the raw content bytes.
    pub fn content_sha256(&self) -> &str {
        &self.content_sha256
    }
}

impl fmt::Debug for SnapshotFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SnapshotFile")
            .field("file_id", &self.file_id)
            .field("filename", &self.filename)
            .field("media_type", &self.media_type)
            .field("content_sha256", &self.content_sha256)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}

/// Validate and snapshot the raw files of one owner (a submission or shared source).
///
/// Defective files are recorded as redacted exclusions and omitted. Duplicate
/// `file_id` values within the owner are all excluded as ambiguous.
pub(crate) fn snapshot_files(
    files: Vec<RawFile>,
    submission_id: Option<&str>,
    max_file_bytes: usize,
    exclusions: &mut Vec<Exclusion>,
) -> Vec<SnapshotFile> {
    let mut id_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for file in &files {
        *id_counts.entry(file.file_id.as_str()).or_default() += 1;
    }
    let duplicate_ids: BTreeSet<String> = id_counts
        .into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(file_id, _)| file_id.to_owned())
        .collect();

    let mut snapshots = Vec::with_capacity(files.len());
    for file in files {
        let RawFile {
            file_id,
            filename,
            media_type,
            content_base64,
            content_sha256,
        } = file;

        if duplicate_ids.contains(file_id.as_str()) {
            push_exclusion(
                exclusions,
                submission_id,
                file_id,
                ExclusionReason::DuplicateFileId,
                "duplicate file identifier",
            );
            continue;
        }

        if !is_safe_filename(&filename) {
            push_exclusion(
                exclusions,
                submission_id,
                file_id,
                ExclusionReason::UnsafePath,
                "unsafe file path",
            );
            continue;
        }

        let Some(decoded_len) = decoded_len_preflight(&content_base64) else {
            push_exclusion(
                exclusions,
                submission_id,
                file_id,
                ExclusionReason::Undecodable,
                "invalid base64 content",
            );
            continue;
        };

        if decoded_len > max_file_bytes {
            push_exclusion(
                exclusions,
                submission_id,
                file_id,
                ExclusionReason::Oversized,
                "decoded content exceeds size limit",
            );
            continue;
        }

        let Ok(decoded) = STANDARD.decode(content_base64.as_bytes()) else {
            push_exclusion(
                exclusions,
                submission_id,
                file_id,
                ExclusionReason::Undecodable,
                "invalid base64 content",
            );
            continue;
        };

        let Ok(text) = String::from_utf8(decoded) else {
            push_exclusion(
                exclusions,
                submission_id,
                file_id,
                ExclusionReason::Undecodable,
                "content is not valid UTF-8",
            );
            continue;
        };

        if !digest_matches(&content_sha256, text.as_bytes()) {
            push_exclusion(
                exclusions,
                submission_id,
                file_id,
                ExclusionReason::HashMismatch,
                "content hash is malformed or does not match",
            );
            continue;
        }

        snapshots.push(SnapshotFile {
            file_id,
            filename,
            media_type,
            text,
            content_sha256,
        });
    }

    snapshots
}

fn push_exclusion(
    exclusions: &mut Vec<Exclusion>,
    submission_id: Option<&str>,
    file_id: String,
    reason: ExclusionReason,
    message: &'static str,
) {
    exclusions.push(Exclusion {
        submission_id: submission_id.map(str::to_owned),
        file_id: Some(file_id),
        reason,
        message: message.to_owned(),
    });
}

fn is_safe_filename(filename: &str) -> bool {
    if filename.is_empty() {
        return false;
    }
    if filename.chars().any(|c| {
        c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*')
    }) {
        return false;
    }
    filename.split(['/', '\\']).all(is_safe_segment)
}

fn is_safe_segment(segment: &str) -> bool {
    if segment.is_empty() || segment == "." || segment == ".." {
        return false;
    }
    if segment.ends_with('.') || segment.ends_with(' ') {
        return false;
    }
    !is_windows_reserved_device(segment)
}

fn is_windows_reserved_device(segment: &str) -> bool {
    let stem = segment.split('.').next().unwrap_or(segment);
    if ["CON", "PRN", "AUX", "NUL"]
        .iter()
        .any(|name| stem.eq_ignore_ascii_case(name))
    {
        return true;
    }
    let bytes = stem.as_bytes();
    bytes.len() == 4
        && (bytes[..3].eq_ignore_ascii_case(b"COM")
            || bytes[..3].eq_ignore_ascii_case(b"LPT"))
        && matches!(bytes[3], b'1'..=b'9')
}

fn decoded_len_preflight(encoded: &str) -> Option<usize> {
    let bytes = encoded.as_bytes();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut padding = 0;
    for &byte in bytes.iter().rev() {
        if byte == b'=' {
            padding += 1;
            if padding > 2 {
                return None;
            }
        } else {
            break;
        }
    }
    let groups = bytes.len() / 4;
    groups.checked_mul(3)?.checked_sub(padding)
}

fn digest_matches(declared: &str, content: &[u8]) -> bool {
    let declared = declared.as_bytes();
    if declared.len() != 64 {
        return false;
    }
    let mut expected = [0u8; 32];
    for (index, pair) in declared.chunks_exact(2).enumerate() {
        let Some(high) = lowercase_hex_nibble(pair[0]) else {
            return false;
        };
        let Some(low) = lowercase_hex_nibble(pair[1]) else {
            return false;
        };
        expected[index] = (high << 4) | low;
    }
    let digest = Sha256::digest(content);
    digest.as_slice() == expected.as_slice()
}

fn lowercase_hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}
