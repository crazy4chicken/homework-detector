//! Typed evidence spans, provenance, and source-bound emission validation.
//!
//! Every span is bound to one immutable snapshot file through its pair side,
//! file identifier, and verified content hash. Spans carry either chunk
//! provenance or raw-file provenance for byte-identical full-file evidence;
//! exact-file provenance never fabricates a chunk. Emission validation resolves
//! each side against its owning submission, verifies raw bounds, excerpt hash
//! and length, Unicode scalar line/column positions, the matching view, and
//! provenance containment, rejecting an entire pair when either side fails.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use sha2::{Digest, Sha256 as Hasher};

use crate::chunks::{self, TextChunk};
use crate::detection::DetectionError;
use crate::input::ExclusionOwner;
use crate::views::{NormalizedView, VIEW_ID, VIEW_VERSION};
use crate::{Id, Sha256, SnapshotFile, SnapshotSubmission};

/// Fixed, versioned domain-separation label for evidence identity.
const EVIDENCE_ID_DOMAIN: &[u8] = b"homework-detector/evidence-id/v1";

/// Redacted reason recorded when raw offsets split a UTF-8 scalar.
const NOT_SCALAR_BOUNDARY_REASON: &str = "offsets are not valid UTF-8 scalar boundaries";

/// Side label of a submission in a pair; swapping sides preserves identity and score.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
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

/// Provenance of a normalized-run span: the chunk whose normalized scalar
/// window contains the span's first normalized scalar, together with the
/// matched run's half-open normalized UTF-8 byte range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkProvenance {
    pub chunk_id: Id,
    pub view_range: Range<usize>,
}

/// Provenance of byte-identical full-file evidence: file identity and verified
/// content hash, with no chunk identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawFileProvenance {
    pub file_id: Id,
    pub content_sha256: Sha256,
}

/// Typed span provenance: chunk-based or exact full-file evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpanProvenance {
    Chunk(ChunkProvenance),
    RawFile(RawFileProvenance),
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
    pub provenance: SpanProvenance,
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

/// Redacted rejection record for an evidence pair blocked at emission.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceRejection {
    pub evidence_id: Id,
    pub reason: String,
}

/// Result of source-bound batch validation: accepted pairs, per-candidate
/// validation records, and redacted rejection records for audit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EvidenceBatch {
    pub accepted: Vec<EvidenceSpanPair>,
    pub validations: Vec<EvidenceValidation>,
    pub rejected: Vec<EvidenceRejection>,
}

/// Create a source-verified raw-file span for one file on one pair side.
///
/// With `chunk: None` the span uses raw-file provenance and must cover the
/// complete non-empty file `[0, file_byte_length)`. Chunk-provenance spans
/// carry the matched run's normalized view range and are constructed only
/// through [`SpanFactory`], never from a raw range alone.
///
/// Invalid bounds or provenance return a static redacted error. Offsets that
/// split a UTF-8 scalar produce `LineColumn::Unavailable` with a redacted reason.
pub fn verified_span(
    side: Side,
    file: &SnapshotFile,
    _view: &NormalizedView,
    chunk: Option<&TextChunk>,
    raw: Range<usize>,
) -> Result<RawSpan, DetectionError> {
    if chunk.is_some() {
        return Err(evidence_error(
            "evidence_chunk_view_range_required",
            "chunk provenance spans require a normalized view range",
        ));
    }
    let text = file.text();
    let file_bytes = text.as_bytes();
    if raw.start >= raw.end || raw.end > file_bytes.len() {
        return Err(evidence_error(
            "evidence_span_bounds",
            "evidence span bounds are invalid",
        ));
    }

    if raw.start != 0 || raw.end != file_bytes.len() {
        return Err(evidence_error(
            "evidence_raw_file_bounds",
            "raw-file evidence must cover the full nonempty file",
        ));
    }
    let provenance = SpanProvenance::RawFile(RawFileProvenance {
        file_id: file.file_id().to_owned(),
        content_sha256: file.content_sha256().to_owned(),
    });

    let excerpt = &file_bytes[raw.start..raw.end];
    let line_index = LineIndex::new(text);
    Ok(RawSpan {
        side,
        file_id: file.file_id().to_owned(),
        content_sha256: file.content_sha256().to_owned(),
        start_byte: raw.start as u64,
        end_byte: raw.end as u64,
        encoding: TextEncoding::Utf8,
        line_column: line_column_at(&line_index, text, raw.start, raw.end),
        view: current_view_ref(),
        provenance,
        excerpt_sha256: sha256_hex(excerpt),
        excerpt_byte_length: (raw.end - raw.start) as u64,
    })
}

/// Reusable per-file constructor for source-verified normalized-run spans.
///
/// Construct once per file and reuse across runs so the file's line starts and
/// UTF-8 scalar checkpoints are built once. [`SpanFactory::for_run`] selects
/// the earliest chunk whose normalized scalar window contains the run's first
/// normalized scalar and derives the span's full raw envelope from the view.
pub struct SpanFactory<'a> {
    owner: &'a ExclusionOwner,
    file: &'a SnapshotFile,
    view: &'a NormalizedView,
    chunks: &'a [TextChunk],
    line_index: LineIndex,
}

impl<'a> SpanFactory<'a> {
    /// Bind a chunk span factory to one owner, immutable file, view, and its
    /// ordinal-ordered chunks.
    pub fn new(
        owner: &'a ExclusionOwner,
        file: &'a SnapshotFile,
        view: &'a NormalizedView,
        chunks: &'a [TextChunk],
    ) -> Self {
        Self {
            owner,
            file,
            view,
            chunks,
            line_index: LineIndex::new(file.text()),
        }
    }

    /// Create a verified span for a matched run over `view_range`, a non-empty
    /// half-open normalized UTF-8 byte range.
    pub fn for_run(&self, side: Side, view_range: Range<usize>) -> Result<RawSpan, DetectionError> {
        let view_len = self.view.text().len();
        if view_range.start >= view_range.end || view_range.end > view_len {
            return Err(evidence_error(
                "evidence_span_bounds",
                "evidence span bounds are invalid",
            ));
        }
        let Some(raw) = self.view.raw_range(view_range.clone()) else {
            return Err(evidence_error(
                "evidence_view_range",
                "normalized run range is invalid",
            ));
        };
        if raw.start >= raw.end || raw.end > self.file.decoded_byte_length() {
            return Err(evidence_error(
                "evidence_span_bounds",
                "evidence span bounds are invalid",
            ));
        }

        let first_normalized_byte = view_range.start;
        let mut selected: Option<(u64, usize)> = None;
        for (index, chunk) in self.chunks.iter().enumerate() {
            if chunk.view_range.start <= first_normalized_byte
                && first_normalized_byte < chunk.view_range.end
            {
                match selected {
                    Some((ordinal, _)) if ordinal <= chunk.ordinal => {}
                    _ => selected = Some((chunk.ordinal, index)),
                }
            }
        }
        let Some((_, chunk_index)) = selected else {
            return Err(evidence_error(
                "evidence_chunk_containment",
                "normalized run start is outside any chunk",
            ));
        };
        let chunk = &self.chunks[chunk_index];
        validate_chunk_against_file(chunk, self.owner, self.file, self.view)?;

        let text = self.file.text();
        let bytes = text.as_bytes();
        let excerpt = &bytes[raw.clone()];
        Ok(RawSpan {
            side,
            file_id: self.file.file_id().to_owned(),
            content_sha256: self.file.content_sha256().to_owned(),
            start_byte: raw.start as u64,
            end_byte: raw.end as u64,
            encoding: TextEncoding::Utf8,
            line_column: line_column_at(&self.line_index, text, raw.start, raw.end),
            view: current_view_ref(),
            provenance: SpanProvenance::Chunk(ChunkProvenance {
                chunk_id: chunk.id.clone(),
                view_range,
            }),
            excerpt_sha256: sha256_hex(excerpt),
            excerpt_byte_length: (raw.end - raw.start) as u64,
        })
    }
}

/// Derive the deterministic evidence identifier from the pair identifier and
/// both span sides' file-aware fields under the frozen v1 domain.
pub fn evidence_id(pair_id: &str, left: &RawSpan, right: &RawSpan) -> Id {
    let mut state = Hasher::new();
    update_framed(&mut state, EVIDENCE_ID_DOMAIN);
    update_framed(&mut state, pair_id.as_bytes());
    update_framed(&mut state, left.file_id.as_bytes());
    update_framed(&mut state, left.content_sha256.as_bytes());
    state.update(left.start_byte.to_be_bytes());
    state.update(left.end_byte.to_be_bytes());
    update_framed(&mut state, right.file_id.as_bytes());
    update_framed(&mut state, right.content_sha256.as_bytes());
    state.update(right.start_byte.to_be_bytes());
    state.update(right.end_byte.to_be_bytes());
    update_framed(&mut state, left.view.view_id.as_bytes());
    update_framed(&mut state, left.view.view_version.as_bytes());
    render_lowercase_hex(state.finalize().as_slice())
}

/// Build an evidence pair with its deterministic identifier.
pub fn evidence_pair(
    pair_id: &str,
    left: RawSpan,
    right: RawSpan,
    annotations: Vec<EvidenceAnnotation>,
) -> EvidenceSpanPair {
    let evidence_id = evidence_id(pair_id, &left, &right);
    EvidenceSpanPair {
        evidence_id,
        left,
        right,
        annotations,
    }
}

/// Validate every candidate evidence pair against the immutable source files
/// before emission.
///
/// File resolution uses the pair side's owning submission plus `file_id` and
/// checks the content hash, so a file identifier is never resolved alone.
/// Normalized views, chunks, and line indexes are built at most once per
/// referenced file for the whole batch, avoiding per-span full-file scans.
///
/// A failing side rejects the entire pair. Rejected pairs never appear in
/// `accepted`; each gets an `EvidenceValidation` with `valid: false` and a
/// static redacted reason, plus a redacted `EvidenceRejection` for audit.
pub fn validate_evidence_batch(
    pair_id: &str,
    left: &SnapshotSubmission,
    right: &SnapshotSubmission,
    candidates: Vec<EvidenceSpanPair>,
) -> EvidenceBatch {
    let mut left_cache = SideCache::new(
        ExclusionOwner::Submission(left.submission_id().into()),
        left.files(),
    );
    let mut right_cache = SideCache::new(
        ExclusionOwner::Submission(right.submission_id().into()),
        right.files(),
    );

    let mut batch = EvidenceBatch {
        accepted: Vec::new(),
        validations: Vec::with_capacity(candidates.len()),
        rejected: Vec::new(),
    };

    for candidate in candidates {
        match validate_candidate(pair_id, &mut left_cache, &mut right_cache, &candidate) {
            Ok(()) => {
                batch.validations.push(EvidenceValidation {
                    evidence_id: candidate.evidence_id.clone(),
                    valid: true,
                    reason: None,
                });
                batch.accepted.push(candidate);
            }
            Err(reason) => {
                let reason = reason.to_owned();
                batch.rejected.push(EvidenceRejection {
                    evidence_id: candidate.evidence_id.clone(),
                    reason: reason.clone(),
                });
                batch.validations.push(EvidenceValidation {
                    evidence_id: candidate.evidence_id.clone(),
                    valid: false,
                    reason: Some(reason),
                });
            }
        }
    }

    batch
}

fn validate_candidate(
    pair_id: &str,
    left_cache: &mut SideCache<'_>,
    right_cache: &mut SideCache<'_>,
    candidate: &EvidenceSpanPair,
) -> Result<(), &'static str> {
    if candidate.left.side != Side::Left || candidate.right.side != Side::Right {
        return Err("evidence_side_mismatch");
    }
    if candidate.left.view != candidate.right.view
        || candidate.left.view.view_id != VIEW_ID
        || candidate.left.view.view_version != VIEW_VERSION
    {
        return Err("evidence_view_mismatch");
    }
    validate_span(left_cache, Side::Left, &candidate.left)?;
    validate_span(right_cache, Side::Right, &candidate.right)?;
    match (&candidate.left.provenance, &candidate.right.provenance) {
        (SpanProvenance::Chunk(_), SpanProvenance::Chunk(_)) => {}
        (SpanProvenance::RawFile(_), SpanProvenance::RawFile(_)) => {
            if candidate.left.content_sha256 != candidate.right.content_sha256 {
                return Err("evidence_full_file_hash_mismatch");
            }
        }
        _ => return Err("evidence_provenance_mismatch"),
    }
    if candidate.evidence_id != evidence_id(pair_id, &candidate.left, &candidate.right) {
        return Err("evidence_id_mismatch");
    }
    Ok(())
}

fn validate_span(
    cache: &mut SideCache<'_>,
    expected_side: Side,
    span: &RawSpan,
) -> Result<(), &'static str> {
    if span.side != expected_side {
        return Err("evidence_side_mismatch");
    }
    if span.view.view_id != VIEW_ID || span.view.view_version != VIEW_VERSION {
        return Err("evidence_view_mismatch");
    }

    let file = cache.file(&span.file_id).ok_or("evidence_file_not_found")?;
    if span.content_sha256 != file.content_sha256() {
        return Err("evidence_file_hash_mismatch");
    }

    let text = file.text();
    let text_len = text.len();
    let start = usize::try_from(span.start_byte).map_err(|_| "evidence_span_bounds")?;
    let end = usize::try_from(span.end_byte).map_err(|_| "evidence_span_bounds")?;
    if start >= end || end > text_len {
        return Err("evidence_span_bounds");
    }
    if span.excerpt_byte_length != span.end_byte - span.start_byte {
        return Err("evidence_excerpt_length_mismatch");
    }

    let raw_bytes = &text.as_bytes()[start..end];
    if span.excerpt_sha256 != sha256_hex(raw_bytes) {
        return Err("evidence_excerpt_hash_mismatch");
    }

    let boundaries_valid = text.is_char_boundary(start) && text.is_char_boundary(end);
    match &span.line_column {
        LineColumn::Available {
            start_line,
            start_column,
            end_line,
            end_column,
        } => {
            if !boundaries_valid {
                return Err("evidence_scalar_boundary");
            }
            let index = cache.line_index(file);
            let LineColumn::Available {
                start_line: expected_start_line,
                start_column: expected_start_column,
                end_line: expected_end_line,
                end_column: expected_end_column,
            } = index.line_column(text, start, end)
            else {
                return Err("evidence_line_column_mismatch");
            };
            if *start_line != expected_start_line
                || *start_column != expected_start_column
                || *end_line != expected_end_line
                || *end_column != expected_end_column
            {
                return Err("evidence_line_column_mismatch");
            }
        }
        LineColumn::Unavailable { reason } => {
            // A split-scalar boundary has one derived static reason; reject
            // available positions and any caller-supplied diagnostic.
            if boundaries_valid || reason != NOT_SCALAR_BOUNDARY_REASON {
                return Err("evidence_line_column_unavailable");
            }
        }
    }

    match &span.provenance {
        SpanProvenance::RawFile(provenance) => {
            if provenance.file_id != span.file_id
                || provenance.content_sha256 != span.content_sha256
            {
                return Err("evidence_provenance_mismatch");
            }
            if start != 0 || end != text_len {
                return Err("evidence_provenance_bounds");
            }
        }
        SpanProvenance::Chunk(provenance) => {
            cache.ensure_chunks(file);
            let file_id = file.file_id();
            let view = cache.view(file_id).ok_or("evidence_view_mismatch")?;
            let lookup = cache
                .chunk_lookup(file_id)
                .ok_or("evidence_chunk_not_found")?;
            lookup.verify(
                &provenance.chunk_id,
                &provenance.view_range,
                start..end,
                view,
            )?;
        }
    }

    Ok(())
}

fn validate_chunk_against_file(
    chunk: &TextChunk,
    owner: &ExclusionOwner,
    file: &SnapshotFile,
    view: &NormalizedView,
) -> Result<(), DetectionError> {
    if !is_lowercase_sha256_hex(&chunk.id) {
        return Err(evidence_error(
            "evidence_chunk_id",
            "chunk provenance identifier is malformed",
        ));
    }
    if &chunk.owner != owner
        || chunk.file_id != file.file_id()
        || chunk.content_sha256 != file.content_sha256()
        || chunk.view_id != VIEW_ID
        || chunk.view_version != VIEW_VERSION
    {
        return Err(evidence_error(
            "evidence_chunk_provenance",
            "chunk provenance does not match the source owner, file, and view",
        ));
    }

    let view_text = view.text();
    let Some(view_slice) = view_text.get(chunk.view_range.clone()) else {
        return Err(evidence_error(
            "evidence_chunk_provenance",
            "chunk view range is invalid",
        ));
    };
    if chunk.scalar_count == 0
        || chunk.scalar_count > chunks::WINDOW_SCALARS
        || view_slice.chars().count() != chunk.scalar_count
    {
        return Err(evidence_error(
            "evidence_chunk_provenance",
            "chunk scalar count does not match its view range",
        ));
    }
    let expected_scalar_start = usize::try_from(chunk.ordinal)
        .ok()
        .and_then(|ordinal| ordinal.checked_mul(chunks::STEP_SCALARS));
    if expected_scalar_start != Some(chunk.view_scalar_start) {
        return Err(evidence_error(
            "evidence_chunk_provenance",
            "chunk ordinal does not match its normalized scalar window",
        ));
    }

    let file_len = file.decoded_byte_length();
    if chunk.raw_range.start >= chunk.raw_range.end || chunk.raw_range.end > file_len {
        return Err(evidence_error(
            "evidence_chunk_provenance",
            "chunk raw range is invalid",
        ));
    }
    if view.raw_range(chunk.view_range.clone()) != Some(chunk.raw_range.clone()) {
        return Err(evidence_error(
            "evidence_chunk_provenance",
            "chunk raw envelope does not match its normalized window",
        ));
    }
    Ok(())
}

struct SideCache<'a> {
    owner: ExclusionOwner,
    files: BTreeMap<&'a str, &'a SnapshotFile>,
    views: BTreeMap<&'a str, NormalizedView>,
    chunks: BTreeMap<&'a str, ChunkLookup>,
    line_indexes: BTreeMap<&'a str, LineIndex>,
}

impl<'a> SideCache<'a> {
    fn new(owner: ExclusionOwner, files: &'a [SnapshotFile]) -> Self {
        let mut file_map = BTreeMap::new();
        for file in files {
            file_map.insert(file.file_id(), file);
        }
        Self {
            owner,
            files: file_map,
            views: BTreeMap::new(),
            chunks: BTreeMap::new(),
            line_indexes: BTreeMap::new(),
        }
    }

    fn file(&self, file_id: &str) -> Option<&'a SnapshotFile> {
        self.files.get(file_id).copied()
    }

    fn view(&self, file_id: &str) -> Option<&NormalizedView> {
        self.views.get(file_id)
    }

    fn chunk_lookup(&self, file_id: &str) -> Option<&ChunkLookup> {
        self.chunks.get(file_id)
    }

    fn ensure_chunks(&mut self, file: &'a SnapshotFile) {
        let file_id = file.file_id();
        if !self.views.contains_key(file_id) {
            self.views.insert(file_id, NormalizedView::new(file.text()));
        }
        if !self.chunks.contains_key(file_id) {
            let chunks = {
                let view = self.views.get(file_id).expect("view inserted above");
                chunks::chunks(&self.owner, file, view)
            };
            self.chunks.insert(file_id, ChunkLookup::new(chunks));
        }
    }

    fn line_index(&mut self, file: &'a SnapshotFile) -> &LineIndex {
        let file_id = file.file_id();
        if !self.line_indexes.contains_key(file_id) {
            self.line_indexes
                .insert(file_id, LineIndex::new(file.text()));
        }
        self.line_indexes
            .get(file_id)
            .expect("line index inserted above")
    }
}

struct ChunkLookup {
    chunks: Vec<TextChunk>,
    by_id: BTreeMap<Id, usize>,
    /// Disjoint normalized-byte segments paired with the smallest ordinal
    /// covering them.
    min_ordinal_segments: Vec<(usize, usize, u64, usize)>,
}

impl ChunkLookup {
    fn new(chunks: Vec<TextChunk>) -> Self {
        let mut by_id = BTreeMap::new();
        for (index, chunk) in chunks.iter().enumerate() {
            by_id.insert(chunk.id.clone(), index);
        }
        let min_ordinal_segments = build_min_ordinal_segments(&chunks);
        Self {
            chunks,
            by_id,
            min_ordinal_segments,
        }
    }

    fn verify(
        &self,
        chunk_id: &str,
        view_range: &Range<usize>,
        raw: Range<usize>,
        view: &NormalizedView,
    ) -> Result<(), &'static str> {
        let Some(&index) = self.by_id.get(chunk_id) else {
            return Err("evidence_chunk_not_found");
        };
        let chunk = &self.chunks[index];
        let Some(envelope) = view.raw_range(view_range.clone()) else {
            return Err("evidence_view_range");
        };
        if envelope != raw {
            return Err("evidence_raw_envelope_mismatch");
        }
        let first_normalized_byte = view_range.start;
        if first_normalized_byte < chunk.view_range.start
            || first_normalized_byte >= chunk.view_range.end
        {
            return Err("evidence_chunk_containment");
        }
        let min_ordinal = self
            .min_ordinal_at(first_normalized_byte)
            .ok_or("evidence_chunk_containment")?;
        if min_ordinal != chunk.ordinal {
            return Err("evidence_chunk_provenance");
        }
        Ok(())
    }

    fn min_ordinal_at(&self, normalized_start: usize) -> Option<u64> {
        let index = self
            .min_ordinal_segments
            .partition_point(|segment| segment.0 <= normalized_start);
        if index == 0 {
            return None;
        }
        let (start, end, ordinal, _) = self.min_ordinal_segments[index - 1];
        if normalized_start >= start && normalized_start < end {
            Some(ordinal)
        } else {
            None
        }
    }
}

fn build_min_ordinal_segments(chunks: &[TextChunk]) -> Vec<(usize, usize, u64, usize)> {
    // Event kind 0 adds an interval, 1 removes it; both are applied at the same
    // position before the interval to the next event is recorded.
    let mut events: Vec<(usize, u8, u64, usize)> = Vec::with_capacity(chunks.len() * 2);
    for (index, chunk) in chunks.iter().enumerate() {
        if chunk.view_range.start < chunk.view_range.end {
            events.push((chunk.view_range.start, 0, chunk.ordinal, index));
            events.push((chunk.view_range.end, 1, chunk.ordinal, index));
        }
    }
    events.sort_unstable();

    let mut active: BTreeSet<(u64, usize)> = BTreeSet::new();
    let mut segments: Vec<(usize, usize, u64, usize)> = Vec::new();
    let mut index = 0usize;
    while index < events.len() {
        let position = events[index].0;
        while index < events.len() && events[index].0 == position {
            let (_, kind, ordinal, chunk_index) = events[index];
            if kind == 0 {
                active.insert((ordinal, chunk_index));
            } else {
                active.remove(&(ordinal, chunk_index));
            }
            index += 1;
        }
        if index >= events.len() {
            break;
        }
        let next_position = events[index].0;
        if next_position <= position {
            continue;
        }
        if let Some(&(min_ordinal, chunk_index)) = active.iter().next() {
            if let Some(last) = segments.last_mut() {
                if last.1 == position && last.2 == min_ordinal && last.3 == chunk_index {
                    last.1 = next_position;
                    continue;
                }
            }
            segments.push((position, next_position, min_ordinal, chunk_index));
        }
    }
    segments
}

/// Number of UTF-8 scalars between compact scalar checkpoints.
const SCALAR_CHECKPOINT_STRIDE: usize = 64;

struct LineIndex {
    line_starts: Vec<usize>,
    scalar_checkpoints: Vec<(usize, usize)>,
}

impl LineIndex {
    fn new(text: &str) -> Self {
        let bytes = text.as_bytes();
        let mut line_starts = vec![0usize];
        let mut scalar_checkpoints = Vec::with_capacity(text.len() / SCALAR_CHECKPOINT_STRIDE + 1);
        scalar_checkpoints.push((0, 0));
        let mut scalar = 0usize;
        for (byte, ch) in text.char_indices() {
            if scalar != 0 && scalar % SCALAR_CHECKPOINT_STRIDE == 0 {
                scalar_checkpoints.push((byte, scalar));
            }
            match ch {
                '\n' => line_starts.push(byte + 1),
                '\r' => {
                    if bytes.get(byte + 1) != Some(&b'\n') {
                        line_starts.push(byte + 1);
                    }
                }
                _ => {}
            }
            scalar += 1;
        }
        Self {
            line_starts,
            scalar_checkpoints,
        }
    }

    fn scalar_index_at(&self, text: &str, byte_offset: usize) -> usize {
        let index = self
            .scalar_checkpoints
            .partition_point(|&(start, _)| start <= byte_offset)
            .saturating_sub(1);
        let (mut offset, mut scalar) = self.scalar_checkpoints[index];
        while offset < byte_offset {
            let Some(ch) = text[offset..].chars().next() else {
                break;
            };
            offset += ch.len_utf8();
            scalar += 1;
        }
        scalar
    }

    fn position(&self, text: &str, byte_offset: usize) -> (u32, u32) {
        let line_index = self
            .line_starts
            .partition_point(|&start| start <= byte_offset)
            .saturating_sub(1);
        let line_start = self.line_starts[line_index];
        let line = u32::try_from(line_index + 1).unwrap_or(u32::MAX);
        let column = self
            .scalar_index_at(text, byte_offset)
            .saturating_sub(self.scalar_index_at(text, line_start))
            + 1;
        let column = u32::try_from(column).unwrap_or(u32::MAX);
        (line, column)
    }

    fn line_column(&self, text: &str, start: usize, end: usize) -> LineColumn {
        let (start_line, start_column) = self.position(text, start);
        let (end_line, end_column) = self.position(text, end);
        LineColumn::Available {
            start_line,
            start_column,
            end_line,
            end_column,
        }
    }
}

fn line_column_at(line_index: &LineIndex, text: &str, start: usize, end: usize) -> LineColumn {
    if !text.is_char_boundary(start) || !text.is_char_boundary(end) {
        return LineColumn::Unavailable {
            reason: NOT_SCALAR_BOUNDARY_REASON.to_owned(),
        };
    }
    line_index.line_column(text, start, end)
}

fn current_view_ref() -> ViewRef {
    ViewRef {
        view_id: VIEW_ID.to_owned(),
        view_version: VIEW_VERSION.to_owned(),
    }
}

fn is_lowercase_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn evidence_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn update_framed(state: &mut Hasher, field: &[u8]) {
    state.update((field.len() as u64).to_be_bytes());
    state.update(field);
}

fn sha256_hex(bytes: &[u8]) -> String {
    render_lowercase_hex(Hasher::digest(bytes).as_slice())
}

fn render_lowercase_hex(bytes: &[u8]) -> String {
    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        hex.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        hex.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);
    }
    hex
}
