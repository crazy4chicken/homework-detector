//! Deterministic Unicode-scalar chunking with raw-span provenance.
//!
//! Chunks are fixed 256-scalar windows over normalized view text with a
//! 64-scalar overlap (step 192), starting at scalar 0 and stopping once a
//! window reaches the end without padding. Empty normalized content yields no
//! chunks. Every chunk keeps its typed owner, file identity and content hash,
//! media type, view reference, normalized byte and scalar span, raw byte
//! envelope, ordinal, and owner-aware deterministic chunk ID.
//!
//! The v1 filtering policy `no-filter-v1` retains every non-empty chunk and
//! records an empty excluded-span list. Chunk IDs use their own versioned
//! SHA-256 domain with framed text fields and an 8-byte big-endian ordinal.

use std::ops::Range;

use sha2::{Digest, Sha256 as Hasher};

use crate::input::ExclusionOwner;
use crate::views::NormalizedView;
pub use crate::views::{VIEW_ID, VIEW_VERSION};
use crate::{Id, MediaType, Sha256, SnapshotFile};

/// Frozen v1 chunking version.
pub const CHUNKING_VERSION: &str = "unicode-scalar-fixed-256-64-v1";
/// Frozen v1 filtering version.
pub const FILTERING_VERSION: &str = "no-filter-v1";
/// Fixed window size in Unicode scalars.
pub const WINDOW_SCALARS: usize = 256;
/// Fixed overlap between adjacent windows in Unicode scalars.
pub const OVERLAP_SCALARS: usize = 64;
/// Scalar distance between adjacent window starts.
pub const STEP_SCALARS: usize = WINDOW_SCALARS - OVERLAP_SCALARS;

/// Fixed, versioned domain-separation label for chunk identity.
const CHUNK_ID_DOMAIN: &[u8] = b"homework-detector/chunk-id/v1";

/// One deterministic normalized-view chunk with complete raw provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextChunk {
    /// Deterministic lowercase 64-hex chunk ID.
    pub id: Id,
    /// Typed parent owner (submission or shared source).
    pub owner: ExclusionOwner,
    /// Parent file identifier.
    pub file_id: Id,
    /// Verified lowercase SHA-256 of the immutable raw file bytes.
    pub content_sha256: Sha256,
    /// Declared media type of the parent file.
    pub media_type: MediaType,
    /// Normalized view identifier.
    pub view_id: &'static str,
    /// Normalized view version.
    pub view_version: &'static str,
    /// Half-open normalized UTF-8 byte range of the window.
    pub view_range: Range<usize>,
    /// Zero-based normalized scalar start of the window.
    pub view_scalar_start: usize,
    /// Number of normalized Unicode scalars in the window.
    pub scalar_count: usize,
    /// Half-open raw byte envelope of all contributing original scalars.
    pub raw_range: Range<usize>,
    /// Zero-based chunk ordinal within this file.
    pub ordinal: u64,
}

impl TextChunk {
    /// Owner kind label used in the chunk-ID domain: `submission` or `shared_source`.
    pub fn owner_kind(&self) -> &'static str {
        owner_parts(&self.owner).0
    }

    /// Stable owner identifier.
    pub fn owner_id(&self) -> &str {
        owner_parts(&self.owner).1
    }

    /// Half-open normalized scalar range covered by this chunk.
    pub fn view_scalar_range(&self) -> Range<usize> {
        self.view_scalar_start..self.view_scalar_start + self.scalar_count
    }
}

/// Versioned filtering record for a normalized span excluded by a filtering
/// policy. The v1 `no-filter-v1` policy never produces exclusions, so the list
/// is always empty; future filtering versions populate it with full provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExcludedSpan {
    /// Typed parent owner of the excluded span.
    pub owner: ExclusionOwner,
    /// Parent file identifier.
    pub file_id: Id,
    /// Verified lowercase SHA-256 of the parent file bytes.
    pub content_sha256: Sha256,
    /// Normalized view identifier.
    pub view_id: &'static str,
    /// Normalized view version.
    pub view_version: &'static str,
    /// Half-open normalized UTF-8 byte range excluded.
    pub view_range: Range<usize>,
    /// Half-open raw byte envelope of the excluded span.
    pub raw_range: Range<usize>,
    /// Filtering policy version that excluded the span.
    pub filtering_version: String,
    /// Versioned exclusion reason.
    pub reason: String,
}

/// Chunking result for one file, including filtering provenance.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunking {
    /// Retained chunks in ordinal order.
    pub chunks: Vec<TextChunk>,
    /// Spans excluded by the filtering policy; empty for `no-filter-v1`.
    pub excluded_spans: Vec<ExcludedSpan>,
    /// Chunking version used to produce the windows.
    pub chunking_version: &'static str,
    /// Filtering policy version applied to the windows.
    pub filtering_version: &'static str,
}

/// Chunk one immutable file through its normalized view.
///
/// Windows are fixed 256-scalar spans at starts `0, 192, 384, ...`, each
/// ending at `min(start + 256, total)`, stopping as soon as a window reaches
/// the end. Empty normalized content yields no chunks and an empty exclusion
/// list. Raw ranges are the view's raw envelope for each normalized window.
pub fn chunks(
    owner: &ExclusionOwner,
    file: &SnapshotFile,
    view: &NormalizedView,
) -> Vec<TextChunk> {
    chunk_file(owner, file, view).chunks
}

/// Chunk one file and return windows plus versioned filtering records.
pub fn chunk_file(owner: &ExclusionOwner, file: &SnapshotFile, view: &NormalizedView) -> Chunking {
    let text = view.text();
    let mut result = Chunking {
        chunks: Vec::new(),
        excluded_spans: Vec::new(),
        chunking_version: CHUNKING_VERSION,
        filtering_version: FILTERING_VERSION,
    };
    if text.is_empty() {
        return result;
    }

    let (owner_kind, owner_id) = owner_parts(owner);
    let mut base = Hasher::new();
    update_framed(&mut base, CHUNK_ID_DOMAIN);
    update_framed(&mut base, owner_kind.as_bytes());
    update_framed(&mut base, owner_id.as_bytes());
    update_framed(&mut base, file.file_id().as_bytes());
    update_framed(&mut base, file.content_sha256().as_bytes());
    update_framed(&mut base, VIEW_ID.as_bytes());
    update_framed(&mut base, VIEW_VERSION.as_bytes());
    update_framed(&mut base, CHUNKING_VERSION.as_bytes());

    let mut ordinal: u64 = 0;
    let mut current_start_scalar = 0usize;
    let mut current_start_byte = 0usize;
    let mut current_end_scalar = WINDOW_SCALARS;
    let mut next_start_scalar = STEP_SCALARS;
    let mut pending_start_byte: Option<usize> = None;
    let mut boundary_scalar = 0usize;

    let push_window = |start_scalar: usize,
                       end_scalar: usize,
                       start_byte: usize,
                       end_byte: usize,
                       ordinal: u64,
                       result: &mut Chunking| {
        let view_range = start_byte..end_byte;
        let Some(raw_range) = view.raw_range(view_range.clone()) else {
            panic!("normalized chunk window must map to raw bytes");
        };
        let mut id_state = base.clone();
        id_state.update(ordinal.to_be_bytes());
        result.chunks.push(TextChunk {
            id: render_lowercase_hex(id_state.finalize().as_slice()),
            owner: owner.clone(),
            file_id: file.file_id().to_owned(),
            content_sha256: file.content_sha256().to_owned(),
            media_type: *file.media_type(),
            view_id: VIEW_ID,
            view_version: VIEW_VERSION,
            view_range,
            view_scalar_start: start_scalar,
            scalar_count: end_scalar - start_scalar,
            raw_range,
            ordinal,
        });
    };

    for (byte, _ch) in text.char_indices() {
        if boundary_scalar == next_start_scalar {
            pending_start_byte = Some(byte);
        }
        if boundary_scalar == current_end_scalar {
            push_window(
                current_start_scalar,
                boundary_scalar,
                current_start_byte,
                byte,
                ordinal,
                &mut result,
            );
            ordinal += 1;
            current_start_scalar = next_start_scalar;
            current_start_byte = pending_start_byte
                .take()
                .expect("overlapping window start precedes previous window end");
            next_start_scalar += STEP_SCALARS;
            current_end_scalar = current_start_scalar + WINDOW_SCALARS;
        }
        boundary_scalar += 1;
    }

    if boundary_scalar > current_start_scalar {
        push_window(
            current_start_scalar,
            boundary_scalar,
            current_start_byte,
            text.len(),
            ordinal,
            &mut result,
        );
    }

    result
}

fn owner_parts(owner: &ExclusionOwner) -> (&'static str, &str) {
    match owner {
        ExclusionOwner::Submission(owner_id) => ("submission", &**owner_id),
        ExclusionOwner::SharedSource(owner_id) => ("shared_source", &**owner_id),
    }
}

fn update_framed(state: &mut Hasher, bytes: &[u8]) {
    let len = u64::try_from(bytes.len()).expect("framed field length fits u64");
    state.update(len.to_be_bytes());
    state.update(bytes);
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
