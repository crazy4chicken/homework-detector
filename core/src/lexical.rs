//! Frozen v1 lexical matching and exact-run evidence aggregation.
//!
//! The lexical module prepares each submission's normalization views, fixed
//! chunks, nonspace scalar sequences, and distinct character 5-gram sets once
//! so later pair and pipeline work can reuse them. Pair comparison computes the
//! exact chunk-pair 5-gram Jaccard signal, maximal common nonspace runs of at
//! least five scalars, byte-identical full-file evidence, the separate
//! datasets-aligned near-duplicate signal over admitted-file pairs, and
//! canonical non-overlapping top evidence plus explicitly linked one-sided
//! overlap evidence. Raw evidence spans are created through the evidence
//! module's `SpanFactory` from normalized run coordinates.

use std::cmp::{Ordering, Reverse};
use std::collections::{BTreeMap, BTreeSet, BinaryHeap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use crate::chunks::{TextChunk, chunks};
use crate::evidence::{RawSpan, Side, SpanFactory, evidence_id, evidence_pair, verified_span};
use crate::input::ExclusionOwner;
use crate::views::NormalizedView;
use crate::{DetectionError, Id, SnapshotFile, SnapshotSubmission};

const NO_GRAM: u32 = u32::MAX;

/// A single chunk-pair lexical Jaccard observation using exact integer counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Char5Jaccard {
    pub intersection: u32,
    pub union: u32,
}

impl Char5Jaccard {
    /// Numeric value in `[0.0, 1.0]`, or `0.0` when the union is empty.
    pub fn value(self) -> f64 {
        if self.union == 0 {
            0.0
        } else {
            f64::from(self.intersection) / f64::from(self.union)
        }
    }

    /// Exact v1 strong-edge threshold: intersection / union >= 0.5.
    pub fn at_least_half(self) -> bool {
        self.union > 0 && u64::from(self.intersection) * 2 >= u64::from(self.union)
    }

    /// Exact v1 near-duplicate threshold: intersection / union >= 0.9.
    pub fn at_least_nine_tenths(self) -> bool {
        self.union > 0 && u64::from(self.intersection) * 10 >= u64::from(self.union) * 9
    }
}

/// Lexical evidence candidate kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LexicalEvidenceKind {
    /// Exact maximal common run of at least five normalized nonspace scalars.
    ExactRun,
    /// Full-file raw span pair for byte-identical nonempty admitted files.
    ByteIdenticalFile,
}

/// Verified evidence pair carrying lexical strength but no pair-scoped ID yet.
#[derive(Clone, Debug, PartialEq)]
pub struct LexicalEvidence {
    /// Run length in normalized nonspace scalars, or matched file byte length.
    pub strength: u64,
    pub kind: LexicalEvidenceKind,
    pub left: RawSpan,
    pub right: RawSpan,
}

/// Fuller-list evidence that overlapped retained top evidence on exactly one side.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkedLexicalEvidence {
    pub evidence: LexicalEvidence,
    /// Indices into [`LexicalMatch::evidence`] for the retained spans it overlaps.
    pub overlaps: Vec<usize>,
}

/// One emitted fuller-list evidence pair with resolved retained evidence IDs.
#[derive(Clone, Debug, PartialEq)]
pub struct LinkedEvidenceSpanPair {
    pub evidence: crate::evidence::EvidenceSpanPair,
    pub overlaps: Vec<Id>,
}

/// Result of canonical lexical comparison for one ordered pair of submissions.
#[derive(Clone, Debug, PartialEq)]
pub struct LexicalMatch {
    /// Maximum chunk-pair char 5-gram Jaccard, unavailable when either side
    /// has zero evaluated chunks.
    pub max_char5_jaccard: Option<f64>,
    /// Exact integer ratio behind `max_char5_jaccard`; `0/0` represents a
    /// computed zero maximum when both sides have chunks but no shared grams.
    pub max_char5_jaccard_ratio: Option<Char5Jaccard>,
    /// Separate full-file near-duplicate signal: maximum over admitted-file
    /// pairs (one file from each side) of the per-file normalized
    /// whitespace-stripped 5-scalar-gram Jaccard reaching the exact 0.9
    /// threshold under the datasets-aligned rule. It is never derived from
    /// the chunk-pair maximum or from cross-file concatenation.
    pub near_duplicate: bool,
    /// Maximum exact ratio over admitted-file pairs with a nonempty 5-gram
    /// union; `None` when every admitted-file pair had both sets empty.
    /// Both-empty equal sequences contribute to `near_duplicate` without a
    /// count ratio because their union is empty.
    pub near_duplicate_ratio: Option<Char5Jaccard>,
    /// Distinct canonical matched chunk pairs after collapsing chunk pairs
    /// that map to the same raw span pair key.
    pub matched_chunk_pairs: u64,
    /// True when any admitted file content hash is equal on both sides.
    pub exact_match: bool,
    /// Lexical-only localized match strength: 1.0 for byte-identical admitted
    /// content, otherwise the maximum chunk-pair Jaccard (or 0.0).
    pub localized_match_strength: f64,
    /// Deduplicated bilateral matched raw-byte coverage; unavailable when
    /// either side has zero eligible raw bytes.
    pub left_matched_coverage: Option<f64>,
    pub right_matched_coverage: Option<f64>,
    pub bilateral_min_coverage: Option<f64>,
    /// Minimum over sides of (max matched end - min matched start) / eligible
    /// bytes, or 0.0 when no raw bytes are matched.
    pub spatial_distribution: f64,
    /// Strongest non-overlapping verified aligned evidence in deterministic order.
    pub evidence: Vec<LexicalEvidence>,
    /// One-sided-overlap verified evidence linked to retained top evidence.
    pub linked_evidence: Vec<LinkedLexicalEvidence>,
}

impl LexicalMatch {
    /// Exact strong-edge check on the maximum chunk-pair Jaccard ratio.
    pub fn max_char5_at_least_half(&self) -> bool {
        self.max_char5_jaccard_ratio
            .is_some_and(Char5Jaccard::at_least_half)
    }

    /// Exact near-duplicate threshold check on the maximum chunk-pair ratio.
    pub fn max_char5_at_least_nine_tenths(&self) -> bool {
        self.max_char5_jaccard_ratio
            .is_some_and(Char5Jaccard::at_least_nine_tenths)
    }

    /// Dataset-aligned full-file near-duplicate signal, separate from the
    /// chunk-pair maximum.
    pub fn near_duplicate(&self) -> bool {
        self.near_duplicate
    }

    /// Attach pair-scoped evidence IDs to retained top non-overlapping evidence.
    pub fn evidence_span_pairs(&self, pair_id: &str) -> Vec<crate::evidence::EvidenceSpanPair> {
        self.evidence
            .iter()
            .map(|entry| {
                evidence_pair(pair_id, entry.left.clone(), entry.right.clone(), Vec::new())
            })
            .collect()
    }

    /// Attach pair-scoped evidence IDs to top and linked fuller-list evidence.
    pub fn linked_evidence_span_pairs(&self, pair_id: &str) -> Vec<LinkedEvidenceSpanPair> {
        let top_ids: Vec<Id> = self
            .evidence
            .iter()
            .map(|entry| evidence_id(pair_id, &entry.left, &entry.right))
            .collect();
        self.linked_evidence
            .iter()
            .map(|entry| {
                let evidence = evidence_pair(
                    pair_id,
                    entry.evidence.left.clone(),
                    entry.evidence.right.clone(),
                    Vec::new(),
                );
                let overlaps = entry
                    .overlaps
                    .iter()
                    .filter_map(|&index| top_ids.get(index).cloned())
                    .collect();
                LinkedEvidenceSpanPair { evidence, overlaps }
            })
            .collect()
    }
}

/// Per-chunk prepared lexical data retained for reuse across pair comparisons.
pub struct PreparedChunk {
    chunk: TextChunk,
    sequence_id: u32,
    /// Absolute normalized-view byte start of each nonspace scalar.
    byte_starts: Vec<u32>,
    flat_index: u32,
}

impl PreparedChunk {
    pub fn text_chunk(&self) -> &TextChunk {
        &self.chunk
    }

    pub fn nonspace_scalar_count(&self) -> usize {
        self.byte_starts.len()
    }
}

/// Per-file prepared view and chunks retained for reuse.
pub struct PreparedFile<'a> {
    file: &'a SnapshotFile,
    view: NormalizedView,
    chunks: Vec<PreparedChunk>,
    raw_contain_index: RawContainIndex,
    full_nonspace_len: usize,
    full_grams: Vec<u32>,
}

impl<'a> PreparedFile<'a> {
    pub fn file(&self) -> &SnapshotFile {
        self.file
    }

    pub fn file_id(&self) -> &str {
        self.file.file_id()
    }

    pub fn content_sha256(&self) -> &str {
        self.file.content_sha256()
    }

    pub fn decoded_byte_length(&self) -> usize {
        self.file.decoded_byte_length()
    }

    /// Reusable normalization view prepared once for this file.
    pub fn view(&self) -> &NormalizedView {
        &self.view
    }

    /// Reusable fixed chunks with their lexical scalar provenance.
    pub fn chunks(&self) -> &[PreparedChunk] {
        &self.chunks
    }
}

#[derive(Clone, Copy, Debug)]
struct ChunkOccurrence {
    file_index: u32,
    chunk_index: u32,
    flat_index: u32,
}

struct SequenceData {
    chars: Rc<[char]>,
    /// Sorted distinct gram indices into the submission's gram table.
    grams: Vec<u32>,
    /// Chunk occurrences in ascending flat (file ID, chunk ordinal) order.
    occurrences: Vec<ChunkOccurrence>,
}

/// Reusable per-submission lexical preparation: views, chunks, nonspace
/// sequences, and grams are built once and shared by all later comparisons.
pub struct PreparedSubmission<'a> {
    submission: &'a SnapshotSubmission,
    owner: ExclusionOwner,
    files: Vec<PreparedFile<'a>>,
    gram_table: Vec<[char; 5]>,
    sequences: Vec<SequenceData>,
    flattened_chunks: Vec<(u32, u32)>,
}

impl<'a> PreparedSubmission<'a> {
    /// Prepare views, chunks, sequences, and grams once for a submission.
    pub fn new(submission: &'a SnapshotSubmission) -> Self {
        let owner = ExclusionOwner::Submission(Arc::from(submission.submission_id()));
        let mut file_refs: Vec<&'a SnapshotFile> = submission.files().iter().collect();
        file_refs.sort_by(|left, right| left.file_id().cmp(right.file_id()));

        let mut sequence_map: HashMap<Rc<[char]>, u32> = HashMap::new();
        let mut sequence_chars: Vec<Rc<[char]>> = Vec::new();
        let mut sequence_occurrences: Vec<Vec<ChunkOccurrence>> = Vec::new();
        let mut gram_entries: Vec<[char; 5]> = Vec::new();
        let mut files = Vec::with_capacity(file_refs.len());
        let mut flattened_chunks: Vec<(u32, u32)> = Vec::new();

        for file in file_refs {
            let view = NormalizedView::new(file.text());
            let mut raw_chunks = chunks(&owner, file, &view);
            raw_chunks.sort_by_key(|chunk| chunk.ordinal);
            let mut prepared_chunks = Vec::with_capacity(raw_chunks.len());
            let file_index = files.len() as u32;

            // Per-file full nonspace 5-grams for the datasets-aligned
            // near-duplicate signal. Individual files are normalized and
            // stripped before gram construction; files are never concatenated.
            let mut full_chars = Vec::new();
            for scalar in view.text().chars() {
                if !scalar.is_whitespace() {
                    full_chars.push(scalar);
                }
            }
            let full_nonspace_len = full_chars.len();
            gram_entries.extend(char5_grams(&full_chars));
            drop(full_chars);

            for chunk in raw_chunks {
                let slice = view.text().get(chunk.view_range.clone()).unwrap_or("");
                let mut chars = Vec::new();
                let mut byte_starts = Vec::new();
                for (local_offset, scalar) in slice.char_indices() {
                    if !scalar.is_whitespace() {
                        chars.push(scalar);
                        byte_starts.push((chunk.view_range.start + local_offset) as u32);
                    }
                }

                let chars_rc: Rc<[char]> = Rc::from(chars);
                let sequence_id = match sequence_map.get(&*chars_rc).copied() {
                    Some(id) => id,
                    None => {
                        let id = sequence_chars.len() as u32;
                        gram_entries.extend(char5_grams(&chars_rc[..]));
                        sequence_map.insert(chars_rc.clone(), id);
                        sequence_chars.push(chars_rc);
                        sequence_occurrences.push(Vec::new());
                        id
                    }
                };
                let chunk_index = prepared_chunks.len() as u32;
                let flat_index = flattened_chunks.len() as u32;
                flattened_chunks.push((file_index, chunk_index));
                sequence_occurrences[sequence_id as usize].push(ChunkOccurrence {
                    file_index,
                    chunk_index,
                    flat_index,
                });
                prepared_chunks.push(PreparedChunk {
                    chunk,
                    sequence_id,
                    byte_starts,
                    flat_index,
                });
            }

            let raw_contain_index = build_raw_contain_index(&prepared_chunks);
            files.push(PreparedFile {
                file,
                view,
                chunks: prepared_chunks,
                raw_contain_index,
                full_nonspace_len,
                full_grams: Vec::new(),
            });
        }

        drop(sequence_map);
        gram_entries.sort_unstable();
        gram_entries.dedup();
        let gram_table = gram_entries;

        let sequences = sequence_chars
            .into_iter()
            .zip(sequence_occurrences)
            .map(|(chars, occurrences)| {
                let raw_grams = char5_grams(&chars[..]);
                let grams = map_sorted_grams(raw_grams, &gram_table);
                SequenceData {
                    chars,
                    grams,
                    occurrences,
                }
            })
            .collect();

        for file in &mut files {
            let mut chars = Vec::new();
            for scalar in file.view.text().chars() {
                if !scalar.is_whitespace() {
                    chars.push(scalar);
                }
            }
            let raw_grams = char5_grams(&chars);
            file.full_grams = map_sorted_grams(raw_grams, &gram_table);
        }

        PreparedSubmission {
            submission,
            owner,
            files,
            gram_table,
            sequences,
            flattened_chunks,
        }
    }

    pub fn submission_id(&self) -> &str {
        self.submission.submission_id()
    }

    pub fn files(&self) -> &[PreparedFile<'a>] {
        &self.files
    }

    /// Dataset-aligned full-file near-duplicate check against another prepared
    /// submission, separate from the chunk-pair lexical maximum.
    pub fn is_near_duplicate(&self, other: &PreparedSubmission<'_>) -> bool {
        let left_to_right = map_left_grams_to_right(self, other);
        near_duplicate_signal(self, other, &left_to_right).0
    }
}

/// Canonical convenience comparison: prepares both submissions once and
/// orients sides by ascending submission ID.
pub fn compare_submissions(
    left: &SnapshotSubmission,
    right: &SnapshotSubmission,
) -> Result<LexicalMatch, DetectionError> {
    let left_prepared = PreparedSubmission::new(left);
    let right_prepared = PreparedSubmission::new(right);
    compare_prepared(&left_prepared, &right_prepared)
}

/// Compare reusable prepared submissions with canonical ascending-ID sides.
pub fn compare_prepared(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
) -> Result<LexicalMatch, DetectionError> {
    if left.submission_id() <= right.submission_id() {
        compare_ordered(left, right)
    } else {
        compare_ordered(right, left)
    }
}

/// Dataset-aligned near-duplicate predicate between two prepared submissions.
pub fn is_near_duplicate(left: &PreparedSubmission<'_>, right: &PreparedSubmission<'_>) -> bool {
    left.is_near_duplicate(right)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct RawPairKey {
    left_file: u32,
    left_start: u32,
    left_end: u32,
    right_file: u32,
    right_start: u32,
    right_end: u32,
}

#[derive(Clone, Copy, Debug)]
struct SpanOccurrence {
    file_index: u32,
    raw_start: u32,
    raw_end: u32,
    view_start: u32,
    view_end: u32,
    chunk_index: u32,
}

#[derive(Clone, Debug)]
struct EvidenceCandidate {
    key: RawPairKey,
    strength: u64,
    kind: LexicalEvidenceKind,
    left_view_range: Option<Range<u32>>,
    right_view_range: Option<Range<u32>>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct AlignmentRun {
    left_start: u32,
    right_start: u32,
    length: u32,
}

struct MatchedSequencePair {
    left_seq: u32,
    right_seq: u32,
    intersection: u32,
    union: u32,
    runs: Rc<Vec<AlignmentRun>>,
}

#[derive(Clone, Copy)]
struct RawChunkRange {
    start: u32,
    end: u32,
    chunk_index: u32,
}

struct RawContainIndex {
    /// Chunk raw envelopes sorted by start.
    entries: Vec<RawChunkRange>,
    /// Prefix best and second-best raw end per entry position.
    prefix_top: Vec<(u32, u32)>,
    prefix_second: Vec<(u32, u32)>,
}

impl RawContainIndex {
    fn build(chunks: &[PreparedChunk]) -> Self {
        let mut entries: Vec<RawChunkRange> = chunks
            .iter()
            .enumerate()
            .filter_map(|(index, chunk)| {
                let start = chunk.chunk.raw_range.start as u32;
                let end = chunk.chunk.raw_range.end as u32;
                (start < end).then_some(RawChunkRange {
                    start,
                    end,
                    chunk_index: index as u32,
                })
            })
            .collect();
        entries.sort_unstable_by_key(|entry| (entry.start, entry.end, entry.chunk_index));

        let mut prefix_top = Vec::with_capacity(entries.len());
        let mut prefix_second = Vec::with_capacity(entries.len());
        let mut top = (0u32, u32::MAX);
        let mut second = (0u32, u32::MAX);
        for entry in &entries {
            if entry.end > top.0 {
                second = top;
                top = (entry.end, entry.chunk_index);
            } else if entry.end > second.0 {
                second = (entry.end, entry.chunk_index);
            }
            prefix_top.push(top);
            prefix_second.push(second);
        }
        Self {
            entries,
            prefix_top,
            prefix_second,
        }
    }

    fn other_contains(&self, start: u32, end: u32, excluded_chunk: u32) -> bool {
        let count = self.entries.partition_point(|entry| entry.start <= start);
        if count == 0 {
            return false;
        }
        let (top_end, top_chunk) = self.prefix_top[count - 1];
        if top_chunk != u32::MAX && top_chunk != excluded_chunk {
            return top_end >= end;
        }
        let (second_end, second_chunk) = self.prefix_second[count - 1];
        second_chunk != u32::MAX && second_chunk != excluded_chunk && second_end >= end
    }

    fn chunks_containing(&self, start: u32, end: u32) -> Vec<u32> {
        let count = self.entries.partition_point(|entry| entry.start <= start);
        let mut result = Vec::new();
        for entry in &self.entries[..count] {
            if entry.end >= end {
                result.push(entry.chunk_index);
            }
        }
        result
    }
}

fn build_raw_contain_index(chunks: &[PreparedChunk]) -> RawContainIndex {
    RawContainIndex::build(chunks)
}

#[derive(Clone, Copy)]
struct RetainedInterval {
    end: u32,
    slot: usize,
}

struct RetainedSet {
    per_file: Vec<BTreeMap<u32, RetainedInterval>>,
}

impl RetainedSet {
    fn new(file_count: usize) -> Self {
        Self {
            per_file: vec![BTreeMap::new(); file_count],
        }
    }

    fn overlaps(&self, file: u32, start: u32, end: u32) -> Vec<usize> {
        let mut slots = Vec::new();
        let map = &self.per_file[file as usize];
        for (_, interval) in map.range(..end).rev() {
            if interval.end <= start {
                break;
            }
            slots.push(interval.slot);
        }
        slots.sort_unstable();
        slots
    }

    fn any_overlap(&self, file: u32, start: u32, end: u32) -> bool {
        let map = &self.per_file[file as usize];
        for (_, interval) in map.range(..end).rev() {
            if interval.end <= start {
                break;
            }
            return true;
        }
        false
    }

    fn covers(&self, file: u32, start: u32, end: u32) -> bool {
        let map = &self.per_file[file as usize];
        map.range(..=start)
            .next_back()
            .is_some_and(|(_, interval)| interval.end >= end)
    }

    fn insert(&mut self, file: u32, start: u32, end: u32, slot: usize) {
        self.per_file[file as usize].insert(start, RetainedInterval { end, slot });
    }
}

fn candidate_less(left: &EvidenceCandidate, right: &EvidenceCandidate) -> Ordering {
    right
        .strength
        .cmp(&left.strength)
        .then_with(|| left.key.cmp(&right.key))
}

fn select_candidate(
    candidate: EvidenceCandidate,
    retained_left: &mut RetainedSet,
    retained_right: &mut RetainedSet,
    retained_candidates: &mut Vec<EvidenceCandidate>,
    linked_proto: &mut Vec<(EvidenceCandidate, Vec<usize>)>,
) {
    let key = candidate.key;
    let left_overlaps = retained_left.overlaps(key.left_file, key.left_start, key.left_end);
    let right_overlaps = retained_right.overlaps(key.right_file, key.right_start, key.right_end);
    let has_left = !left_overlaps.is_empty();
    let has_right = !right_overlaps.is_empty();
    if has_left && has_right {
        return;
    }
    if !has_left && !has_right {
        let slot = retained_candidates.len();
        retained_left.insert(key.left_file, key.left_start, key.left_end, slot);
        retained_right.insert(key.right_file, key.right_start, key.right_end, slot);
        retained_candidates.push(candidate);
    } else {
        let mut overlaps = if has_left {
            left_overlaps
        } else {
            right_overlaps
        };
        overlaps.sort_unstable();
        linked_proto.push((candidate, overlaps));
    }
}

fn map_left_grams_to_right(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
) -> Vec<u32> {
    let mut mapping = vec![NO_GRAM; left.gram_table.len()];
    let mut left_index = 0usize;
    let mut right_index = 0usize;
    while left_index < left.gram_table.len() && right_index < right.gram_table.len() {
        match left.gram_table[left_index].cmp(&right.gram_table[right_index]) {
            Ordering::Less => left_index += 1,
            Ordering::Greater => right_index += 1,
            Ordering::Equal => {
                mapping[left_index] = right_index as u32;
                left_index += 1;
                right_index += 1;
            }
        }
    }
    mapping
}

fn char5_grams(chars: &[char]) -> Vec<[char; 5]> {
    if chars.len() < 5 {
        return Vec::new();
    }
    let mut set: HashSet<[char; 5]> = HashSet::new();
    for window in chars.windows(5) {
        set.insert([window[0], window[1], window[2], window[3], window[4]]);
    }
    let mut grams: Vec<[char; 5]> = set.into_iter().collect();
    grams.sort_unstable();
    grams
}

fn map_sorted_grams(grams: Vec<[char; 5]>, table: &[[char; 5]]) -> Vec<u32> {
    let mut result = Vec::with_capacity(grams.len());
    let mut gram_index = 0usize;
    let mut table_index = 0usize;
    while gram_index < grams.len() && table_index < table.len() {
        match grams[gram_index].cmp(&table[table_index]) {
            Ordering::Less => gram_index += 1,
            Ordering::Greater => table_index += 1,
            Ordering::Equal => {
                result.push(table_index as u32);
                gram_index += 1;
                table_index += 1;
            }
        }
    }
    result
}

fn mapped_intersection(left_grams: &[u32], right_grams: &[u32], left_to_right: &[u32]) -> u32 {
    let mut right_index = 0usize;
    let mut intersection = 0u32;
    for &left_gram in left_grams {
        let mapped = left_to_right[left_gram as usize];
        if mapped == NO_GRAM {
            continue;
        }
        while right_index < right_grams.len() && right_grams[right_index] < mapped {
            right_index += 1;
        }
        if right_index < right_grams.len() && right_grams[right_index] == mapped {
            intersection += 1;
            right_index += 1;
        }
    }
    intersection
}

fn ratio_greater(candidate: Char5Jaccard, best: Char5Jaccard) -> bool {
    if candidate.intersection == 0 {
        return false;
    }
    if best.intersection == 0 {
        return true;
    }
    u64::from(candidate.intersection) * u64::from(best.union)
        > u64::from(best.intersection) * u64::from(candidate.union)
}

fn nonspace_views_equal(left: &NormalizedView, right: &NormalizedView) -> bool {
    let mut left_chars = left.text().chars().filter(|ch| !ch.is_whitespace());
    let mut right_chars = right.text().chars().filter(|ch| !ch.is_whitespace());
    loop {
        match (left_chars.next(), right_chars.next()) {
            (None, None) => return true,
            (Some(left), Some(right)) if left == right => {}
            _ => return false,
        }
    }
}

fn near_duplicate_signal(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    left_to_right: &[u32],
) -> (bool, Option<Char5Jaccard>) {
    let mut is_near = false;
    let mut best: Option<Char5Jaccard> = None;
    for left_file in &left.files {
        for right_file in &right.files {
            if left_file.full_grams.is_empty() && right_file.full_grams.is_empty() {
                if left_file.full_nonspace_len == right_file.full_nonspace_len
                    && nonspace_views_equal(&left_file.view, &right_file.view)
                {
                    is_near = true;
                }
                continue;
            }
            let intersection =
                mapped_intersection(&left_file.full_grams, &right_file.full_grams, left_to_right);
            let union = left_file.full_grams.len() as u32 + right_file.full_grams.len() as u32
                - intersection;
            if union == 0 {
                continue;
            }
            let ratio = Char5Jaccard {
                intersection,
                union,
            };
            let replace = match best {
                None => true,
                Some(current) => {
                    u64::from(ratio.intersection) * u64::from(current.union)
                        > u64::from(current.intersection) * u64::from(ratio.union)
                }
            };
            if replace {
                best = Some(ratio);
            }
            if u64::from(intersection) * 10 >= u64::from(union) * 9 {
                is_near = true;
            }
        }
    }
    (is_near, best)
}
fn build_right_sequence_index(right: &PreparedSubmission<'_>) -> (Vec<u32>, Vec<u32>) {
    let gram_count = right.gram_table.len();
    let mut counts = vec![0u32; gram_count];
    for sequence in &right.sequences {
        for &gram in &sequence.grams {
            counts[gram as usize] += 1;
        }
    }
    let mut offsets = vec![0u32; gram_count + 1];
    for index in 0..gram_count {
        offsets[index + 1] = offsets[index].saturating_add(counts[index]);
    }
    let total = offsets[gram_count] as usize;
    let mut entries = vec![0u32; total];
    let mut cursors = offsets[..gram_count].to_vec();
    for (sequence_index, sequence) in right.sequences.iter().enumerate() {
        for &gram in &sequence.grams {
            let cursor = &mut cursors[gram as usize];
            entries[*cursor as usize] = sequence_index as u32;
            *cursor += 1;
        }
    }
    (offsets, entries)
}

fn build_matched_pairs(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    left_to_right: &[u32],
) -> Vec<MatchedSequencePair> {
    if left.sequences.is_empty() || right.sequences.is_empty() {
        return Vec::new();
    }
    let (offsets, entries) = build_right_sequence_index(right);
    let mut seen = vec![0u32; right.sequences.len()];
    let mut generation = 0u32;
    let mut pairs = Vec::new();

    for (left_seq_id, left_sequence) in left.sequences.iter().enumerate() {
        if left_sequence.grams.is_empty() {
            continue;
        }
        generation = generation.wrapping_add(1);
        if generation == 0 {
            seen.fill(0);
            generation = 1;
        }
        let mut candidates: Vec<u32> = Vec::new();
        for &left_gram in &left_sequence.grams {
            let mapped = left_to_right[left_gram as usize];
            if mapped == NO_GRAM {
                continue;
            }
            let start = offsets[mapped as usize] as usize;
            let end = offsets[mapped as usize + 1] as usize;
            for &right_seq in &entries[start..end] {
                let index = right_seq as usize;
                if seen[index] != generation {
                    seen[index] = generation;
                    candidates.push(right_seq);
                }
            }
        }
        candidates.sort_unstable();
        for right_seq_id in candidates {
            let right_sequence = &right.sequences[right_seq_id as usize];
            let intersection =
                mapped_intersection(&left_sequence.grams, &right_sequence.grams, left_to_right);
            if intersection == 0 {
                continue;
            }
            let union =
                left_sequence.grams.len() as u32 + right_sequence.grams.len() as u32 - intersection;
            let runs = common_runs(&left_sequence.chars, &right_sequence.chars);
            pairs.push(MatchedSequencePair {
                left_seq: left_seq_id as u32,
                right_seq: right_seq_id,
                intersection,
                union,
                runs: Rc::new(runs),
            });
        }
    }

    pairs.sort_by_key(|pair| {
        (
            left.sequences[pair.left_seq as usize].occurrences[0].flat_index,
            right.sequences[pair.right_seq as usize].occurrences[0].flat_index,
        )
    });
    pairs
}

fn common_runs(left: &[char], right: &[char]) -> Vec<AlignmentRun> {
    let left_len = left.len();
    let right_len = right.len();
    if left_len < 5 || right_len < 5 {
        return Vec::new();
    }
    let mut runs = Vec::new();
    let min_diagonal = -(right_len as isize - 1);
    let max_diagonal = left_len as isize - 1;
    for diagonal in min_diagonal..=max_diagonal {
        let (mut left_index, mut right_index) = if diagonal < 0 {
            (0usize, (-diagonal) as usize)
        } else {
            (diagonal as usize, 0usize)
        };
        let mut run_start_left = 0usize;
        let mut run_start_right = 0usize;
        let mut run_length = 0usize;
        while left_index < left_len && right_index < right_len {
            if left[left_index] == right[right_index] {
                if run_length == 0 {
                    run_start_left = left_index;
                    run_start_right = right_index;
                }
                run_length += 1;
            } else {
                if run_length >= 5 {
                    runs.push(AlignmentRun {
                        left_start: run_start_left as u32,
                        right_start: run_start_right as u32,
                        length: run_length as u32,
                    });
                }
                run_length = 0;
            }
            left_index += 1;
            right_index += 1;
        }
        if run_length >= 5 {
            runs.push(AlignmentRun {
                left_start: run_start_left as u32,
                right_start: run_start_right as u32,
                length: run_length as u32,
            });
        }
    }
    runs.sort_unstable_by(|left, right| {
        right
            .length
            .cmp(&left.length)
            .then_with(|| left.left_start.cmp(&right.left_start))
            .then_with(|| left.right_start.cmp(&right.right_start))
    });
    runs
}

fn run_view_range(
    chunk: &PreparedChunk,
    chars: &[char],
    start: usize,
    length: usize,
) -> Option<Range<u32>> {
    let last = start.checked_add(length.checked_sub(1)?)?;
    let start_byte = *chunk.byte_starts.get(start)?;
    let last_byte = *chunk.byte_starts.get(last)?;
    let last_char = *chars.get(last)?;
    let end_byte = last_byte.checked_add(last_char.len_utf8() as u32)?;
    (start_byte < end_byte).then_some(start_byte..end_byte)
}

fn chunk_run_raw_span(
    file: &PreparedFile<'_>,
    chunk: &PreparedChunk,
    chars: &[char],
    start: u32,
    length: u32,
) -> Option<(u32, u32)> {
    let view_range = run_view_range(chunk, chars, start as usize, length as usize)?;
    let raw = file
        .view
        .raw_range(view_range.start as usize..view_range.end as usize)?;
    (raw.start < raw.end).then_some((raw.start as u32, raw.end as u32))
}

fn occurrence_run_unique(
    file: &PreparedFile<'_>,
    occurrence: &ChunkOccurrence,
    chars: &[char],
    start: u32,
    length: u32,
) -> bool {
    let chunk = &file.chunks[occurrence.chunk_index as usize];
    let Some((raw_start, raw_end)) = chunk_run_raw_span(file, chunk, chars, start, length) else {
        return false;
    };
    !file
        .raw_contain_index
        .other_contains(raw_start, raw_end, occurrence.chunk_index)
}

fn run_is_universal_witness(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    left_sequence: &SequenceData,
    right_sequence: &SequenceData,
    run: &AlignmentRun,
) -> bool {
    for occurrence in &left_sequence.occurrences {
        let file = &left.files[occurrence.file_index as usize];
        if !occurrence_run_unique(
            file,
            occurrence,
            &left_sequence.chars,
            run.left_start,
            run.length,
        ) {
            return false;
        }
    }
    for occurrence in &right_sequence.occurrences {
        let file = &right.files[occurrence.file_index as usize];
        if !occurrence_run_unique(
            file,
            occurrence,
            &right_sequence.chars,
            run.right_start,
            run.length,
        ) {
            return false;
        }
    }
    true
}

fn sequence_pair_fully_covered(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    pair: &MatchedSequencePair,
    retained_left: &RetainedSet,
    retained_right: &RetainedSet,
) -> bool {
    let left_sequence = &left.sequences[pair.left_seq as usize];
    let right_sequence = &right.sequences[pair.right_seq as usize];
    for occurrence in &left_sequence.occurrences {
        let chunk = &left.files[occurrence.file_index as usize].chunks
            [occurrence.chunk_index as usize]
            .chunk;
        if !retained_left.covers(
            occurrence.file_index,
            chunk.raw_range.start as u32,
            chunk.raw_range.end as u32,
        ) {
            return false;
        }
    }
    for occurrence in &right_sequence.occurrences {
        let chunk = &right.files[occurrence.file_index as usize].chunks
            [occurrence.chunk_index as usize]
            .chunk;
        if !retained_right.covers(
            occurrence.file_index,
            chunk.raw_range.start as u32,
            chunk.raw_range.end as u32,
        ) {
            return false;
        }
    }
    true
}

struct PatternStream {
    left: Vec<SpanOccurrence>,
    right: Vec<SpanOccurrence>,
    left_index: usize,
    right_index: usize,
}

impl PatternStream {
    fn current_key(&self) -> Option<RawPairKey> {
        if self.left_index >= self.left.len() || self.right_index >= self.right.len() {
            return None;
        }
        let left = self.left[self.left_index];
        let right = self.right[self.right_index];
        Some(RawPairKey {
            left_file: left.file_index,
            left_start: left.raw_start,
            left_end: left.raw_end,
            right_file: right.file_index,
            right_start: right.raw_start,
            right_end: right.raw_end,
        })
    }

    fn current_pair(&self) -> Option<(SpanOccurrence, SpanOccurrence)> {
        if self.left_index >= self.left.len() || self.right_index >= self.right.len() {
            return None;
        }
        Some((self.left[self.left_index], self.right[self.right_index]))
    }

    fn advance(&mut self) {
        if self.right.is_empty() {
            return;
        }
        self.right_index += 1;
        if self.right_index >= self.right.len() {
            self.right_index = 0;
            self.left_index += 1;
        }
    }
}

fn build_pattern_stream(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    pair: &MatchedSequencePair,
    run: &AlignmentRun,
    retained_left: &RetainedSet,
    retained_right: &RetainedSet,
) -> Option<PatternStream> {
    let left_sequence = &left.sequences[pair.left_seq as usize];
    let right_sequence = &right.sequences[pair.right_seq as usize];
    let mut left_spans = Vec::with_capacity(left_sequence.occurrences.len());
    for occurrence in &left_sequence.occurrences {
        let file = &left.files[occurrence.file_index as usize];
        let chunk = &file.chunks[occurrence.chunk_index as usize];
        let Some(view_range) = run_view_range(
            chunk,
            &left_sequence.chars,
            run.left_start as usize,
            run.length as usize,
        ) else {
            continue;
        };
        let Some(raw) = file
            .view
            .raw_range(view_range.start as usize..view_range.end as usize)
        else {
            continue;
        };
        left_spans.push(SpanOccurrence {
            file_index: occurrence.file_index,
            raw_start: raw.start as u32,
            raw_end: raw.end as u32,
            view_start: view_range.start,
            view_end: view_range.end,
            chunk_index: occurrence.chunk_index,
        });
    }
    let mut right_spans = Vec::with_capacity(right_sequence.occurrences.len());
    for occurrence in &right_sequence.occurrences {
        let file = &right.files[occurrence.file_index as usize];
        let chunk = &file.chunks[occurrence.chunk_index as usize];
        let Some(view_range) = run_view_range(
            chunk,
            &right_sequence.chars,
            run.right_start as usize,
            run.length as usize,
        ) else {
            continue;
        };
        let Some(raw) = file
            .view
            .raw_range(view_range.start as usize..view_range.end as usize)
        else {
            continue;
        };
        right_spans.push(SpanOccurrence {
            file_index: occurrence.file_index,
            raw_start: raw.start as u32,
            raw_end: raw.end as u32,
            view_start: view_range.start,
            view_end: view_range.end,
            chunk_index: occurrence.chunk_index,
        });
    }
    if left_spans.is_empty() || right_spans.is_empty() {
        return None;
    }

    let left_all_overlap = left_spans
        .iter()
        .all(|span| retained_left.any_overlap(span.file_index, span.raw_start, span.raw_end));
    let right_all_overlap = right_spans
        .iter()
        .all(|span| retained_right.any_overlap(span.file_index, span.raw_start, span.raw_end));
    if left_all_overlap && right_all_overlap {
        return None;
    }

    left_spans.sort_unstable_by_key(|span| {
        (
            span.file_index,
            span.raw_start,
            span.raw_end,
            span.view_start,
            span.view_end,
            span.chunk_index,
        )
    });
    right_spans.sort_unstable_by_key(|span| {
        (
            span.file_index,
            span.raw_start,
            span.raw_end,
            span.view_start,
            span.view_end,
            span.chunk_index,
        )
    });
    Some(PatternStream {
        left: left_spans,
        right: right_spans,
        left_index: 0,
        right_index: 0,
    })
}
fn chunk_id<'a>(submission: &'a PreparedSubmission<'_>, flat: u32) -> &'a str {
    let (file_index, chunk_index) = submission.flattened_chunks[flat as usize];
    &submission.files[file_index as usize].chunks[chunk_index as usize]
        .chunk
        .id
}

fn chunk_pair_ordering(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    candidate: (u32, u32),
    current: (u32, u32),
) -> Ordering {
    chunk_id(left, candidate.0)
        .cmp(chunk_id(left, current.0))
        .then_with(|| chunk_id(right, candidate.1).cmp(chunk_id(right, current.1)))
}

fn generate_run_keys_for_chunk_pair(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    matched_pairs: &[MatchedSequencePair],
    pair_lookup: &HashMap<(u32, u32), usize>,
    left_file_index: u32,
    left_chunk_index: u32,
    right_file_index: u32,
    right_chunk_index: u32,
) -> Vec<RawPairKey> {
    let left_file = &left.files[left_file_index as usize];
    let right_file = &right.files[right_file_index as usize];
    let left_chunk = &left_file.chunks[left_chunk_index as usize];
    let right_chunk = &right_file.chunks[right_chunk_index as usize];
    let Some(&pair_index) = pair_lookup.get(&(left_chunk.sequence_id, right_chunk.sequence_id))
    else {
        return Vec::new();
    };
    let pair = &matched_pairs[pair_index];
    let left_chars = &left.sequences[pair.left_seq as usize].chars;
    let right_chars = &right.sequences[pair.right_seq as usize].chars;
    let mut keys = Vec::new();
    for run in pair.runs.iter() {
        let Some((left_start, left_end)) = chunk_run_raw_span(
            left_file,
            left_chunk,
            left_chars,
            run.left_start,
            run.length,
        ) else {
            continue;
        };
        let Some((right_start, right_end)) = chunk_run_raw_span(
            right_file,
            right_chunk,
            right_chars,
            run.right_start,
            run.length,
        ) else {
            continue;
        };
        keys.push(RawPairKey {
            left_file: left_file_index,
            left_start,
            left_end,
            right_file: right_file_index,
            right_start,
            right_end,
        });
    }
    keys
}

fn find_min_generator_for_key(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    matched_pairs: &[MatchedSequencePair],
    pair_lookup: &HashMap<(u32, u32), usize>,
    key: RawPairKey,
) -> (u32, u32) {
    let left_file = &left.files[key.left_file as usize];
    let right_file = &right.files[key.right_file as usize];
    let left_candidates = left_file
        .raw_contain_index
        .chunks_containing(key.left_start, key.left_end);
    let right_candidates = right_file
        .raw_contain_index
        .chunks_containing(key.right_start, key.right_end);
    let mut best: Option<(u32, u32)> = None;
    for left_chunk_index in left_candidates {
        let left_flat = left_file.chunks[left_chunk_index as usize].flat_index;
        for &right_chunk_index in &right_candidates {
            let right_flat = right_file.chunks[right_chunk_index as usize].flat_index;
            let keys = generate_run_keys_for_chunk_pair(
                left,
                right,
                matched_pairs,
                pair_lookup,
                key.left_file,
                left_chunk_index,
                key.right_file,
                right_chunk_index,
            );
            if !keys.contains(&key) {
                continue;
            }
            let candidate = (left_flat, right_flat);
            best = Some(match best {
                None => candidate,
                Some(current) => {
                    if chunk_pair_ordering(left, right, candidate, current) == Ordering::Less {
                        candidate
                    } else {
                        current
                    }
                }
            });
        }
    }
    best.unwrap_or((u32::MAX, u32::MAX))
}

fn canonical_uncertified_pairs(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    matched_pairs: &[MatchedSequencePair],
    uncertified: &[(u32, u32)],
) -> u64 {
    let mut pair_lookup: HashMap<(u32, u32), usize> = HashMap::with_capacity(matched_pairs.len());
    for (index, pair) in matched_pairs.iter().enumerate() {
        pair_lookup.insert((pair.left_seq, pair.right_seq), index);
    }
    let uncertified_set: HashSet<(u32, u32)> = uncertified.iter().copied().collect();
    let mut key_min_cache: HashMap<RawPairKey, (u32, u32)> = HashMap::new();
    let mut canonical: HashSet<(u32, u32)> = HashSet::new();
    for &(left_flat, right_flat) in uncertified {
        let (left_file_index, left_chunk_index) = left.flattened_chunks[left_flat as usize];
        let (right_file_index, right_chunk_index) = right.flattened_chunks[right_flat as usize];
        let keys = generate_run_keys_for_chunk_pair(
            left,
            right,
            matched_pairs,
            &pair_lookup,
            left_file_index,
            left_chunk_index,
            right_file_index,
            right_chunk_index,
        );
        if keys.is_empty() {
            canonical.insert((left_flat, right_flat));
            continue;
        }
        let mut local_seen: HashSet<RawPairKey> = HashSet::new();
        for key in keys {
            if !local_seen.insert(key) {
                continue;
            }
            let min_pair = match key_min_cache.get(&key).copied() {
                Some(cached) => cached,
                None => {
                    let computed =
                        find_min_generator_for_key(left, right, matched_pairs, &pair_lookup, key);
                    key_min_cache.insert(key, computed);
                    computed
                }
            };
            if uncertified_set.contains(&min_pair) {
                canonical.insert(min_pair);
            }
        }
    }
    canonical.len() as u64
}

fn compute_matched_chunk_pairs(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    matched_pairs: &[MatchedSequencePair],
) -> u64 {
    let mut certified_total: u64 = 0;
    let mut uncertified: Vec<(u32, u32)> = Vec::new();
    for pair in matched_pairs {
        let left_sequence = &left.sequences[pair.left_seq as usize];
        let right_sequence = &right.sequences[pair.right_seq as usize];
        if pair.runs.is_empty() {
            certified_total +=
                left_sequence.occurrences.len() as u64 * right_sequence.occurrences.len() as u64;
            continue;
        }
        let mut universal = false;
        for run in pair.runs.iter() {
            if run_is_universal_witness(left, right, left_sequence, right_sequence, run) {
                universal = true;
                break;
            }
        }
        if universal {
            certified_total +=
                left_sequence.occurrences.len() as u64 * right_sequence.occurrences.len() as u64;
            continue;
        }
        let pattern_count = pair.runs.len();
        let words = (pattern_count + 63) / 64;
        let mut left_bits = vec![vec![0u64; words]; left_sequence.occurrences.len()];
        let mut right_bits = vec![vec![0u64; words]; right_sequence.occurrences.len()];
        for (pattern_index, run) in pair.runs.iter().enumerate() {
            let word = pattern_index / 64;
            let mask = 1u64 << (pattern_index % 64);
            for (index, occurrence) in left_sequence.occurrences.iter().enumerate() {
                let file = &left.files[occurrence.file_index as usize];
                if occurrence_run_unique(
                    file,
                    occurrence,
                    &left_sequence.chars,
                    run.left_start,
                    run.length,
                ) {
                    left_bits[index][word] |= mask;
                }
            }
            for (index, occurrence) in right_sequence.occurrences.iter().enumerate() {
                let file = &right.files[occurrence.file_index as usize];
                if occurrence_run_unique(
                    file,
                    occurrence,
                    &right_sequence.chars,
                    run.right_start,
                    run.length,
                ) {
                    right_bits[index][word] |= mask;
                }
            }
        }
        for (left_index, left_mask) in left_bits.iter().enumerate() {
            for (right_index, right_mask) in right_bits.iter().enumerate() {
                let certified = left_mask
                    .iter()
                    .zip(right_mask.iter())
                    .any(|(left_word, right_word)| (left_word & right_word) != 0);
                if certified {
                    certified_total += 1;
                } else {
                    uncertified.push((
                        left_sequence.occurrences[left_index].flat_index,
                        right_sequence.occurrences[right_index].flat_index,
                    ));
                }
            }
        }
    }
    if uncertified.is_empty() {
        return certified_total;
    }
    certified_total + canonical_uncertified_pairs(left, right, matched_pairs, &uncertified)
}
fn lexical_error(code: &'static str, message: &'static str) -> DetectionError {
    DetectionError {
        code: code.to_owned(),
        message: message.to_owned(),
    }
}

fn compare_ordered(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
) -> Result<LexicalMatch, DetectionError> {
    let left_to_right_grams = map_left_grams_to_right(left, right);
    let (near_duplicate, near_duplicate_ratio) =
        near_duplicate_signal(left, right, &left_to_right_grams);

    let has_chunk_pairs = !left.flattened_chunks.is_empty() && !right.flattened_chunks.is_empty();
    let mut max_ratio: Option<Char5Jaccard> = if has_chunk_pairs {
        Some(Char5Jaccard {
            intersection: 0,
            union: 0,
        })
    } else {
        None
    };

    // Score each interned sequence pair once. Sequence pairs are ordered by
    // their first chunk occurrence so the exact tie winner matches the
    // first-encountered chunk-pair ratio.
    let matched_pairs = build_matched_pairs(left, right, &left_to_right_grams);
    for pair in &matched_pairs {
        let ratio = Char5Jaccard {
            intersection: pair.intersection,
            union: pair.union,
        };
        if let Some(best) = max_ratio.as_mut() {
            if ratio_greater(ratio, *best) {
                *best = ratio;
            }
        }
    }
    let matched_chunk_pairs = if matched_pairs.is_empty() {
        0
    } else {
        compute_matched_chunk_pairs(left, right, &matched_pairs)
    };

    let mut retained_left = RetainedSet::new(left.files.len());
    let mut retained_right = RetainedSet::new(right.files.len());
    let mut retained_candidates: Vec<EvidenceCandidate> = Vec::new();
    let mut linked_proto: Vec<(EvidenceCandidate, Vec<usize>)> = Vec::new();
    let mut full_file_keys: HashSet<RawPairKey> = HashSet::new();
    let mut exact_match = false;

    // Byte-identical admitted files produce full-file raw spans (nonempty) and
    // always set the exact-match flag, including zero-byte and whitespace-only
    // files with no normalized chunks.
    let mut right_by_hash: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (index, file) in right.files.iter().enumerate() {
        right_by_hash
            .entry(file.content_sha256())
            .or_default()
            .push(index);
    }
    let mut full_candidates: Vec<EvidenceCandidate> = Vec::new();
    for (left_index, left_file) in left.files.iter().enumerate() {
        let Some(right_indices) = right_by_hash.get(left_file.content_sha256()) else {
            continue;
        };
        exact_match = true;
        let left_length = left_file.decoded_byte_length();
        if left_length == 0 {
            continue;
        }
        for &right_index in right_indices {
            let right_file = &right.files[right_index];
            let right_length = right_file.decoded_byte_length();
            let key = RawPairKey {
                left_file: left_index as u32,
                left_start: 0,
                left_end: left_length as u32,
                right_file: right_index as u32,
                right_start: 0,
                right_end: right_length as u32,
            };
            full_file_keys.insert(key);
            full_candidates.push(EvidenceCandidate {
                key,
                strength: left_length as u64,
                kind: LexicalEvidenceKind::ByteIdenticalFile,
                left_view_range: None,
                right_view_range: None,
            });
        }
    }
    full_candidates.sort_by(candidate_less);

    // Reserve canonical full-file spans before overlapping runs (REQ-009).
    for candidate in full_candidates {
        select_candidate(
            candidate,
            &mut retained_left,
            &mut retained_right,
            &mut retained_candidates,
            &mut linked_proto,
        );
    }

    // Run candidates are processed by strength descending and raw key
    // ascending. Patterns whose chunk envelopes are wholly covered by retained
    // spans on both sides are suppressed before run-key expansion.
    let mut strength_patterns: BTreeMap<u32, Vec<(usize, usize)>> = BTreeMap::new();
    for (pair_index, pair) in matched_pairs.iter().enumerate() {
        if sequence_pair_fully_covered(left, right, pair, &retained_left, &retained_right) {
            continue;
        }
        for (run_index, run) in pair.runs.iter().enumerate() {
            strength_patterns
                .entry(run.length)
                .or_default()
                .push((pair_index, run_index));
        }
    }

    let mut seen_run_keys: HashSet<RawPairKey> = HashSet::new();
    for (&strength, patterns) in strength_patterns.iter().rev() {
        let mut covered_cache: HashMap<usize, bool> = HashMap::new();
        let mut streams: Vec<PatternStream> = Vec::new();
        for &(pair_index, run_index) in patterns {
            let pair = &matched_pairs[pair_index];
            let covered = *covered_cache.entry(pair_index).or_insert_with(|| {
                sequence_pair_fully_covered(left, right, pair, &retained_left, &retained_right)
            });
            if covered {
                continue;
            }
            let run = &pair.runs[run_index];
            if let Some(stream) =
                build_pattern_stream(left, right, pair, run, &retained_left, &retained_right)
            {
                streams.push(stream);
            }
        }

        let mut heap: BinaryHeap<Reverse<(RawPairKey, usize)>> = BinaryHeap::new();
        for (index, stream) in streams.iter().enumerate() {
            if let Some(key) = stream.current_key() {
                heap.push(Reverse((key, index)));
            }
        }
        while let Some(Reverse((key, stream_index))) = heap.pop() {
            let Some((left_occurrence, right_occurrence)) = streams[stream_index].current_pair()
            else {
                continue;
            };
            streams[stream_index].advance();
            if let Some(next_key) = streams[stream_index].current_key() {
                heap.push(Reverse((next_key, stream_index)));
            }
            if full_file_keys.contains(&key) || !seen_run_keys.insert(key) {
                continue;
            }
            let candidate = EvidenceCandidate {
                key,
                strength: u64::from(strength),
                kind: LexicalEvidenceKind::ExactRun,
                left_view_range: Some(left_occurrence.view_start..left_occurrence.view_end),
                right_view_range: Some(right_occurrence.view_start..right_occurrence.view_end),
            };
            select_candidate(
                candidate,
                &mut retained_left,
                &mut retained_right,
                &mut retained_candidates,
                &mut linked_proto,
            );
        }
    }

    let mut final_order: Vec<usize> = (0..retained_candidates.len()).collect();
    final_order.sort_by(|&a, &b| candidate_less(&retained_candidates[a], &retained_candidates[b]));
    let mut slot_to_final = vec![0usize; retained_candidates.len()];
    for (final_index, &slot) in final_order.iter().enumerate() {
        slot_to_final[slot] = final_index;
    }
    linked_proto.sort_by(|left_entry, right_entry| candidate_less(&left_entry.0, &right_entry.0));

    let mut left_needed: BTreeSet<usize> = BTreeSet::new();
    let mut right_needed: BTreeSet<usize> = BTreeSet::new();
    for candidate in retained_candidates
        .iter()
        .chain(linked_proto.iter().map(|(candidate, _)| candidate))
    {
        if candidate.kind == LexicalEvidenceKind::ExactRun {
            left_needed.insert(candidate.key.left_file as usize);
            right_needed.insert(candidate.key.right_file as usize);
        }
    }

    // One shared span factory per referenced file per comparison.
    let left_chunk_arenas: Vec<Vec<TextChunk>> = left
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            if left_needed.contains(&index) {
                file.chunks
                    .iter()
                    .map(|prepared| prepared.chunk.clone())
                    .collect()
            } else {
                Vec::new()
            }
        })
        .collect();
    let left_factories: Vec<_> = left
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            if left_needed.contains(&index) {
                Some(SpanFactory::new(
                    &left.owner,
                    file.file,
                    &file.view,
                    &left_chunk_arenas[index],
                ))
            } else {
                None
            }
        })
        .collect();
    let right_chunk_arenas: Vec<Vec<TextChunk>> = right
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            if right_needed.contains(&index) {
                file.chunks
                    .iter()
                    .map(|prepared| prepared.chunk.clone())
                    .collect()
            } else {
                Vec::new()
            }
        })
        .collect();
    let right_factories: Vec<_> = right
        .files
        .iter()
        .enumerate()
        .map(|(index, file)| {
            if right_needed.contains(&index) {
                Some(SpanFactory::new(
                    &right.owner,
                    file.file,
                    &file.view,
                    &right_chunk_arenas[index],
                ))
            } else {
                None
            }
        })
        .collect();

    let mut evidence = Vec::with_capacity(final_order.len());
    for &slot in &final_order {
        let candidate = &retained_candidates[slot];
        evidence.push(build_verified_evidence(
            left,
            right,
            &left_factories,
            &right_factories,
            candidate,
        )?);
    }

    let mut linked_evidence = Vec::with_capacity(linked_proto.len());
    for (candidate, overlaps) in &linked_proto {
        let mut mapped: Vec<usize> = overlaps.iter().map(|&slot| slot_to_final[slot]).collect();
        mapped.sort_unstable();
        linked_evidence.push(LinkedLexicalEvidence {
            evidence: build_verified_evidence(
                left,
                right,
                &left_factories,
                &right_factories,
                candidate,
            )?,
            overlaps: mapped,
        });
    }

    let mut left_matched: u64 = 0;
    let mut right_matched: u64 = 0;
    let mut left_min_start: Option<u64> = None;
    let mut left_max_end: Option<u64> = None;
    let mut right_min_start: Option<u64> = None;
    let mut right_max_end: Option<u64> = None;
    for candidate in &retained_candidates {
        let left_start = u64::from(candidate.key.left_start);
        let left_end = u64::from(candidate.key.left_end);
        let right_start = u64::from(candidate.key.right_start);
        let right_end = u64::from(candidate.key.right_end);
        left_matched += left_end - left_start;
        right_matched += right_end - right_start;
        left_min_start = Some(left_min_start.map_or(left_start, |value| value.min(left_start)));
        left_max_end = Some(left_max_end.map_or(left_end, |value| value.max(left_end)));
        right_min_start = Some(right_min_start.map_or(right_start, |value| value.min(right_start)));
        right_max_end = Some(right_max_end.map_or(right_end, |value| value.max(right_end)));
    }

    let left_eligible: u64 = left
        .files
        .iter()
        .map(|file| file.decoded_byte_length() as u64)
        .sum();
    let right_eligible: u64 = right
        .files
        .iter()
        .map(|file| file.decoded_byte_length() as u64)
        .sum();

    let (left_matched_coverage, right_matched_coverage, bilateral_min_coverage) =
        if left_eligible == 0 || right_eligible == 0 {
            (None, None, None)
        } else {
            let left_coverage = left_matched as f64 / left_eligible as f64;
            let right_coverage = right_matched as f64 / right_eligible as f64;
            (
                Some(left_coverage),
                Some(right_coverage),
                Some(left_coverage.min(right_coverage)),
            )
        };

    let left_spatial = spatial_side(left_eligible, left_matched, left_min_start, left_max_end);
    let right_spatial = spatial_side(
        right_eligible,
        right_matched,
        right_min_start,
        right_max_end,
    );
    let spatial_distribution = left_spatial.min(right_spatial);

    let max_char5_jaccard = max_ratio.map(|ratio| ratio.value());
    let localized_match_strength = if exact_match {
        1.0
    } else {
        max_char5_jaccard.unwrap_or(0.0)
    };

    Ok(LexicalMatch {
        max_char5_jaccard,
        max_char5_jaccard_ratio: max_ratio,
        near_duplicate,
        near_duplicate_ratio,
        matched_chunk_pairs,
        exact_match,
        localized_match_strength,
        left_matched_coverage,
        right_matched_coverage,
        bilateral_min_coverage,
        spatial_distribution,
        evidence,
        linked_evidence,
    })
}

fn spatial_side(eligible: u64, matched: u64, min_start: Option<u64>, max_end: Option<u64>) -> f64 {
    if eligible == 0 || matched == 0 {
        return 0.0;
    }
    let (Some(min_start), Some(max_end)) = (min_start, max_end) else {
        return 0.0;
    };
    let span = max_end.saturating_sub(min_start) as f64;
    (span / eligible as f64).clamp(0.0, 1.0)
}

fn build_verified_evidence<'left, 'right>(
    left: &PreparedSubmission<'_>,
    right: &PreparedSubmission<'_>,
    left_factories: &[Option<SpanFactory<'left>>],
    right_factories: &[Option<SpanFactory<'right>>],
    candidate: &EvidenceCandidate,
) -> Result<LexicalEvidence, DetectionError> {
    let left_file_index = candidate.key.left_file as usize;
    let right_file_index = candidate.key.right_file as usize;
    let left_file = &left.files[left_file_index];
    let right_file = &right.files[right_file_index];
    let left_span = match candidate.kind {
        LexicalEvidenceKind::ByteIdenticalFile => verified_span(
            Side::Left,
            left_file.file,
            &left_file.view,
            None,
            0..left_file.decoded_byte_length(),
        )?,
        LexicalEvidenceKind::ExactRun => {
            let range = candidate.left_view_range.as_ref().ok_or_else(|| {
                lexical_error(
                    "lexical_candidate_missing_view_range",
                    "normalized run candidate is missing its left view range",
                )
            })?;
            let factory = left_factories[left_file_index].as_ref().ok_or_else(|| {
                lexical_error(
                    "lexical_missing_span_factory",
                    "left span factory was not prepared for a referenced file",
                )
            })?;
            factory.for_run(Side::Left, range.start as usize..range.end as usize)?
        }
    };
    let right_span = match candidate.kind {
        LexicalEvidenceKind::ByteIdenticalFile => verified_span(
            Side::Right,
            right_file.file,
            &right_file.view,
            None,
            0..right_file.decoded_byte_length(),
        )?,
        LexicalEvidenceKind::ExactRun => {
            let range = candidate.right_view_range.as_ref().ok_or_else(|| {
                lexical_error(
                    "lexical_candidate_missing_view_range",
                    "normalized run candidate is missing its right view range",
                )
            })?;
            let factory = right_factories[right_file_index].as_ref().ok_or_else(|| {
                lexical_error(
                    "lexical_missing_span_factory",
                    "right span factory was not prepared for a referenced file",
                )
            })?;
            factory.for_run(Side::Right, range.start as usize..range.end as usize)?
        }
    };
    Ok(LexicalEvidence {
        strength: candidate.strength,
        kind: candidate.kind,
        left: left_span,
        right: right_span,
    })
}
