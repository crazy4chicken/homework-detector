use crate::{Id, Sha256};

/// Side label of a submission in a pair; swapping sides preserves identity and score.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Declared text encoding used to derive line and column positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEncoding {
    Utf8,
}

/// One-based line and column positions, or an explicit unavailable marker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LineColumn {
    Available {
        start_line: u32,
        start_column: u32,
        end_line: u32,
        end_column: u32,
    },
    Unavailable {
        reason: String,
    },
}

/// Versioned normalization view in which a chunk was matched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ViewRef {
    pub view_id: Id,
    pub view_version: String,
}

/// Raw-byte span in one immutable file. Offsets are zero-based and half-open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawSpan {
    pub side: Side,
    pub file_id: Id,
    pub content_sha256: Sha256,
    pub start_byte: u64,
    pub end_byte: u64,
    pub encoding: TextEncoding,
    pub line_column: LineColumn,
    pub view: ViewRef,
    pub chunk_id: Id,
    pub excerpt_sha256: Sha256,
    pub excerpt_byte_length: u64,
}

/// Required annotation for boilerplate or suspected alternative explanations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EvidenceAnnotation {
    Boilerplate,
    SharedSource { registry_id: Id },
    PermittedCollaboration { collaboration_id: Id },
    RepeatedAcrossCohort,
}

/// Aligned raw-span evidence pair on both sides of one evaluated submission pair.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceSpanPair {
    pub evidence_id: Id,
    pub left: RawSpan,
    pub right: RawSpan,
    pub annotations: Vec<EvidenceAnnotation>,
}

/// Emission-time raw-byte validation result for an evidence entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceValidation {
    pub evidence_id: Id,
    pub valid: bool,
    pub reason: Option<String>,
}
