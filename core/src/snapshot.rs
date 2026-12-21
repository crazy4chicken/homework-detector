use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use sha2::{Digest, Sha256};

use crate::MediaType;
use crate::detection::DetectionError;
use crate::input::{Exclusion, ExclusionOwner, ExclusionReason, RawFile, RunInput};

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

    /// Decoded raw byte length of the immutable content.
    pub fn decoded_byte_length(&self) -> usize {
        self.text.len()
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

/// Enforce the pinned aggregate decoded-byte limit before acceptance.
///
/// Every declared submission and shared-source file whose standard base64
/// content decodes successfully contributes its full decoded byte length,
/// including files that are later isolated for any reason. Files whose
/// standard base64 content fails to decode contribute zero.
pub(crate) fn validate_decoded_size_limits(input: &RunInput) -> Result<(), DetectionError> {
    let mut total: usize = 0;
    for submission in &input.submissions {
        account_files(&submission.files, &mut total)?;
    }
    for source in &input.manifest.shared_sources {
        account_files(&source.files, &mut total)?;
    }
    Ok(())
}

fn account_files(files: &[RawFile], total: &mut usize) -> Result<(), DetectionError> {
    for file in files {
        let Some(decoded_len) = decoded_len_if_valid_base64(&file.content_base64) else {
            continue;
        };
        let Some(next_total) = total.checked_add(decoded_len) else {
            return Err(aggregate_limit_error());
        };
        if next_total > crate::MAX_TOTAL_DECODED_BYTES {
            return Err(aggregate_limit_error());
        }
        *total = next_total;
    }
    Ok(())
}

fn aggregate_limit_error() -> DetectionError {
    DetectionError {
        code: "aggregate_size_limit_exceeded".to_owned(),
        message: "total decoded input exceeds the pinned per-run byte limit".to_owned(),
    }
}

/// Validate and snapshot the raw files of one owner (a submission or shared source).
///
/// Defective files are recorded as redacted exclusions and omitted. Duplicate
/// `file_id` values within the owner are all excluded as ambiguous.
pub(crate) fn snapshot_files(
    files: &[RawFile],
    owner: &ExclusionOwner,
    exclusions: &mut Vec<Exclusion>,
) -> Vec<SnapshotFile> {
    let mut id_counts: BTreeMap<&str, usize> = BTreeMap::new();
    for file in files {
        *id_counts.entry(file.file_id.as_str()).or_default() += 1;
    }
    let duplicate_ids: BTreeSet<&str> = id_counts
        .into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(file_id, _)| file_id)
        .collect();

    let mut snapshots = Vec::new();
    for file in files {
        let decoded_len = decoded_len_if_valid_base64(&file.content_base64);

        if let Some(decoded_len) = decoded_len {
            if decoded_len > crate::MAX_FILE_DECODED_BYTES {
                push_exclusion(
                    exclusions,
                    owner,
                    file.file_id.clone(),
                    ExclusionReason::Oversized,
                    "decoded content exceeds size limit",
                );
                continue;
            }
        }

        if duplicate_ids.contains(&file.file_id.as_str()) {
            push_exclusion(
                exclusions,
                owner,
                file.file_id.clone(),
                ExclusionReason::DuplicateFileId,
                "duplicate file identifier",
            );
            continue;
        }

        if !is_safe_filename(&file.filename) {
            push_exclusion(
                exclusions,
                owner,
                file.file_id.clone(),
                ExclusionReason::UnsafePath,
                "unsafe file path",
            );
            continue;
        }

        if decoded_len.is_none() {
            push_exclusion(
                exclusions,
                owner,
                file.file_id.clone(),
                ExclusionReason::Undecodable,
                "invalid base64 content",
            );
            continue;
        }

        let Ok(decoded) = STANDARD.decode(file.content_base64.as_bytes()) else {
            push_exclusion(
                exclusions,
                owner,
                file.file_id.clone(),
                ExclusionReason::Undecodable,
                "invalid base64 content",
            );
            continue;
        };

        let Ok(text) = String::from_utf8(decoded) else {
            push_exclusion(
                exclusions,
                owner,
                file.file_id.clone(),
                ExclusionReason::Undecodable,
                "content is not valid UTF-8",
            );
            continue;
        };

        if !digest_matches(&file.content_sha256, text.as_bytes()) {
            push_exclusion(
                exclusions,
                owner,
                file.file_id.clone(),
                ExclusionReason::HashMismatch,
                "content hash is malformed or does not match",
            );
            continue;
        }

        snapshots.push(SnapshotFile {
            file_id: file.file_id.clone(),
            filename: file.filename.clone(),
            media_type: file.media_type,
            text,
            content_sha256: file.content_sha256.clone(),
        });
    }

    snapshots
}

fn push_exclusion(
    exclusions: &mut Vec<Exclusion>,
    owner: &ExclusionOwner,
    file_id: String,
    reason: ExclusionReason,
    message: &'static str,
) {
    exclusions.push(Exclusion {
        owner: owner.clone(),
        file_id: Some(file_id),
        reason,
        message: message.to_owned(),
    });
}

fn is_safe_filename(filename: &str) -> bool {
    if filename.is_empty() {
        return false;
    }
    if filename
        .chars()
        .any(|c| c.is_control() || matches!(c, ':' | '<' | '>' | '"' | '|' | '?' | '*'))
    {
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
        && (bytes[..3].eq_ignore_ascii_case(b"COM") || bytes[..3].eq_ignore_ascii_case(b"LPT"))
        && matches!(bytes[3], b'1'..=b'9')
}

/// Return the decoded byte length when standard base64 syntax is valid.
///
/// Validation is strict and allocation-free: canonical padding, standard
/// alphabet, and zero trailing bits match `STANDARD.decode`. A `None` result
/// means standard base64 decoding fails.
fn decoded_len_if_valid_base64(encoded: &str) -> Option<usize> {
    let bytes = encoded.as_bytes();
    let len = bytes.len();
    if len % 4 != 0 {
        return None;
    }

    let mut padding = 0usize;
    while padding < len && bytes[len - 1 - padding] == b'=' {
        padding += 1;
        if padding > 2 {
            return None;
        }
    }

    let data_len = len - padding;
    for &byte in &bytes[..data_len] {
        base64_sextet(byte)?;
    }

    match padding {
        1 => {
            let last = base64_sextet(bytes[data_len - 1])?;
            if last & 0b11 != 0 {
                return None;
            }
        }
        2 => {
            let last = base64_sextet(bytes[data_len - 1])?;
            if last & 0b1111 != 0 {
                return None;
            }
        }
        _ => {}
    }

    Some((len / 4) * 3 - padding)
}

fn base64_sextet(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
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
