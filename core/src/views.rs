//! Deterministic versioned matching views with raw-envelope provenance.
//!
//! View `nfkc-casefold-whitespace` version `v1` applies Unicode NFKC, then
//! full default Unicode case folding, then collapses every maximal run of
//! Unicode White_Space scalars to one ASCII space and trims leading and
//! trailing whitespace. Raw content is never modified; every normalized
//! scalar retains the raw byte envelope of all original scalars that
//! contributed to it. The mapping is not assumed to be monotone because NFKC
//! can reorder combining marks.

use std::fmt;
use std::ops::Range;

use icu_casemap::CaseMapper;
use unicode_normalization::char::{canonical_combining_class, compose, decompose_compatible};

/// Identifier of the frozen v1 matching view.
pub const VIEW_ID: &str = "nfkc-casefold-whitespace";
/// Version of the frozen v1 matching view.
pub const VIEW_VERSION: &str = "v1";

/// Number of normalized scalars between compact byte-offset index entries.
const BLOCK_SCALARS: usize = 64;

/// Owned normalized UTF-8 matching view and its raw-envelope mapping.
///
/// The `Debug` implementation reports only sizes; it never discloses raw or
/// normalized text.
pub struct NormalizedView {
    text: String,
    raw_bounds: Vec<RawBounds>,
    split_entries: Vec<SplitEntry>,
    split_ranges: Vec<RawBounds>,
    block_byte_offsets: Vec<u32>,
}

impl NormalizedView {
    /// Derive the fixed v1 matching view from immutable UTF-8 raw text.
    ///
    /// # Panics
    ///
    /// Panics if raw input or normalized output exceeds 4 GiB, which is far
    /// outside the pinned per-file decoded-byte limit.
    pub fn new(text: &str) -> Self {
        let mut normalizer = Normalizer {
            mapper: CaseMapper::new(),
            builder: NormalizedBuilder::new(),
        };
        let mut composer = NfkcComposer::new();
        let mut pending: Vec<MappedScalar> = Vec::new();

        for (offset, ch) in text.char_indices() {
            let raw_start = u32::try_from(offset).expect("raw text exceeds 4 GiB");
            let raw_end = u32::try_from(offset + ch.len_utf8()).expect("raw text exceeds 4 GiB");
            decompose_compatible(ch, |decomposed| {
                let scalar = MappedScalar::new(decomposed, raw_start, raw_end);
                if canonical_combining_class(decomposed) == 0 {
                    flush_pending(&mut pending, &mut composer, &mut normalizer);
                    composer.push(scalar, &mut normalizer);
                } else {
                    pending.push(scalar);
                }
            });
        }
        flush_pending(&mut pending, &mut composer, &mut normalizer);
        composer.finish(&mut normalizer);

        let builder = normalizer.builder;
        assert!(
            builder.text.len() <= u32::MAX as usize,
            "normalized view exceeds 4 GiB"
        );
        Self {
            text: builder.text,
            raw_bounds: builder.raw_bounds,
            split_entries: builder.split_entries,
            split_ranges: builder.split_ranges,
            block_byte_offsets: builder.block_byte_offsets,
        }
    }

    /// Normalized view text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Map a non-empty normalized UTF-8 byte span to its raw byte envelope.
    ///
    /// The returned range is the minimal contiguous raw byte interval covering
    /// every original scalar that contributed to any normalized scalar in the
    /// span. Returns `None` when the range is empty, reversed, out of bounds,
    /// or not aligned to UTF-8 scalar boundaries.
    pub fn raw_range(&self, normalized: Range<usize>) -> Option<Range<usize>> {
        if normalized.start >= normalized.end || normalized.end > self.text.len() {
            return None;
        }
        let start = self.scalar_index_at(normalized.start)?;
        let end = self.scalar_index_at(normalized.end)?;
        if start >= end || end > self.raw_bounds.len() {
            return None;
        }

        let mut raw_start = u32::MAX;
        let mut raw_end = 0u32;
        for bound in &self.raw_bounds[start..end] {
            raw_start = raw_start.min(bound.start);
            raw_end = raw_end.max(bound.end);
        }
        if raw_start >= raw_end {
            return None;
        }
        Some(raw_start as usize..raw_end as usize)
    }

    /// Map a non-empty normalized UTF-8 byte span to the exact raw byte
    /// intervals of all contributing original scalars.
    ///
    /// Unlike [`Self::raw_range`], which returns the minimal contiguous raw
    /// envelope, this preserves disjoint contributors (for example the base
    /// and combining mark of a composed scalar separated by a reordered mark)
    /// and omits intervening non-contributing raw bytes. The returned ranges
    /// are sorted, non-overlapping, and coalesce adjacent or shared
    /// contributions. Returns `None` under the same conditions as
    /// [`Self::raw_range`].
    pub fn contributing_ranges(&self, normalized: Range<usize>) -> Option<Vec<Range<usize>>> {
        if normalized.start >= normalized.end || normalized.end > self.text.len() {
            return None;
        }
        let start = self.scalar_index_at(normalized.start)?;
        let end = self.scalar_index_at(normalized.end)?;
        if start >= end || end > self.raw_bounds.len() {
            return None;
        }

        let mut ranges = Vec::new();
        let mut entry_index = self
            .split_entries
            .partition_point(|entry| entry.scalar < start);
        for scalar in start..end {
            let entry = self.split_entries.get(entry_index);
            if let Some(entry) = entry.filter(|entry| entry.scalar == scalar) {
                let range_end = entry.range_start + entry.range_len;
                ranges.extend_from_slice(&self.split_ranges[entry.range_start..range_end]);
                entry_index += 1;
            } else {
                ranges.push(self.raw_bounds[scalar]);
            }
        }

        Some(
            coalesce_bounds(ranges)
                .into_iter()
                .map(|bounds| bounds.start as usize..bounds.end as usize)
                .collect(),
        )
    }

    /// Resolve a normalized byte offset to its scalar index.
    fn scalar_index_at(&self, byte: usize) -> Option<usize> {
        if byte > self.text.len() || !self.text.is_char_boundary(byte) {
            return None;
        }
        if byte == self.text.len() {
            return Some(self.raw_bounds.len());
        }
        if self.block_byte_offsets.is_empty() {
            return None;
        }

        let after = self
            .block_byte_offsets
            .partition_point(|&start| start as usize <= byte);
        let block_index = after.checked_sub(1)?;
        let mut scalar = block_index * BLOCK_SCALARS;
        let mut offset = self.block_byte_offsets[block_index] as usize;
        while offset < byte {
            let ch = self.text.get(offset..)?.chars().next()?;
            offset += ch.len_utf8();
            scalar += 1;
            if scalar > self.raw_bounds.len() {
                return None;
            }
        }
        if offset == byte && scalar <= self.raw_bounds.len() {
            Some(scalar)
        } else {
            None
        }
    }
}

impl fmt::Debug for NormalizedView {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NormalizedView")
            .field("text_bytes", &self.text.len())
            .field("scalar_count", &self.raw_bounds.len())
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy)]
struct RawBounds {
    start: u32,
    end: u32,
}

impl RawBounds {
    fn merge(self, other: Self) -> Self {
        Self {
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    fn touches(self, other: Self) -> bool {
        self.start <= other.end && other.start <= self.end
    }
}

fn coalesce_bounds(mut ranges: Vec<RawBounds>) -> Vec<RawBounds> {
    if ranges.len() <= 1 {
        return ranges;
    }
    ranges.sort_unstable_by_key(|bounds| (bounds.start, bounds.end));
    let mut merged: Vec<RawBounds> = Vec::with_capacity(ranges.len());
    for bounds in ranges {
        if let Some(last) = merged.last_mut() {
            if bounds.start <= last.end {
                last.end = last.end.max(bounds.end);
                continue;
            }
        }
        merged.push(bounds);
    }
    merged
}

/// Raw provenance of one normalized scalar.
///
/// Ordinary scalars have a single contiguous contributor held inline in
/// `bounds`. Composition across reordered combining marks can leave multiple
/// disjoint contributors; only then is `bounds` their envelope and `split`
/// holds the exact sorted disjoint intervals.
#[derive(Clone)]
struct Contributors {
    bounds: RawBounds,
    split: Option<Box<[RawBounds]>>,
}

impl Contributors {
    fn single(bounds: RawBounds) -> Self {
        Self {
            bounds,
            split: None,
        }
    }

    fn merge(self, other: Self) -> Self {
        let Contributors {
            bounds: first_bounds,
            split: first_split,
        } = self;
        let Contributors {
            bounds: second_bounds,
            split: second_split,
        } = other;
        let bounds = first_bounds.merge(second_bounds);

        match (first_split, second_split) {
            (None, None) => {
                if first_bounds.touches(second_bounds) {
                    Self {
                        bounds,
                        split: None,
                    }
                } else {
                    let mut ranges = [first_bounds, second_bounds];
                    ranges.sort_unstable_by_key(|bounds| (bounds.start, bounds.end));
                    let split: Box<[RawBounds]> = Box::new(ranges);
                    Self {
                        bounds,
                        split: Some(split),
                    }
                }
            }
            (first_split, second_split) => {
                let mut ranges = Vec::new();
                match first_split {
                    Some(split) => ranges.extend_from_slice(&split),
                    None => ranges.push(first_bounds),
                }
                match second_split {
                    Some(split) => ranges.extend_from_slice(&split),
                    None => ranges.push(second_bounds),
                }
                let merged = coalesce_bounds(ranges);
                if merged.len() == 1 {
                    Self {
                        bounds: merged[0],
                        split: None,
                    }
                } else {
                    Self {
                        bounds,
                        split: Some(merged.into_boxed_slice()),
                    }
                }
            }
        }
    }
}

struct SplitEntry {
    scalar: usize,
    range_start: usize,
    range_len: usize,
}

struct MappedScalar {
    ch: char,
    contributors: Contributors,
}

impl MappedScalar {
    fn new(ch: char, raw_start: u32, raw_end: u32) -> Self {
        Self {
            ch,
            contributors: Contributors::single(RawBounds {
                start: raw_start,
                end: raw_end,
            }),
        }
    }
}

struct NormalizedBuilder {
    text: String,
    raw_bounds: Vec<RawBounds>,
    split_entries: Vec<SplitEntry>,
    split_ranges: Vec<RawBounds>,
    block_byte_offsets: Vec<u32>,
    pending_space: Option<Contributors>,
    has_content: bool,
}

impl NormalizedBuilder {
    fn new() -> Self {
        Self {
            text: String::new(),
            raw_bounds: Vec::new(),
            split_entries: Vec::new(),
            split_ranges: Vec::new(),
            block_byte_offsets: Vec::new(),
            pending_space: None,
            has_content: false,
        }
    }

    fn push_scalar(&mut self, ch: char, contributors: Contributors) {
        let scalar_index = self.raw_bounds.len();
        if scalar_index % BLOCK_SCALARS == 0 {
            let offset = u32::try_from(self.text.len()).expect("normalized view exceeds 4 GiB");
            self.block_byte_offsets.push(offset);
        }
        let Contributors { bounds, split } = contributors;
        self.text.push(ch);
        self.raw_bounds.push(bounds);
        if let Some(ranges) = split {
            let range_start = self.split_ranges.len();
            let range_len = ranges.len();
            self.split_ranges.extend_from_slice(&ranges);
            self.split_entries.push(SplitEntry {
                scalar: scalar_index,
                range_start,
                range_len,
            });
        }
    }

    fn push_folded(&mut self, ch: char, contributors: Contributors) {
        if ch.is_whitespace() {
            self.pending_space = Some(match self.pending_space.take() {
                Some(pending) => pending.merge(contributors),
                None => contributors,
            });
            return;
        }

        if let Some(space) = self.pending_space.take() {
            if self.has_content {
                self.push_scalar(' ', space);
            }
        }
        self.push_scalar(ch, contributors);
        self.has_content = true;
    }
}

struct Normalizer {
    mapper: CaseMapper,
    builder: NormalizedBuilder,
}

impl Normalizer {
    fn push_nfkc(&mut self, scalar: MappedScalar) {
        let MappedScalar { ch, contributors } = scalar;
        if ch.is_ascii() {
            let folded = if ch.is_ascii_uppercase() {
                ch.to_ascii_lowercase()
            } else {
                ch
            };
            self.builder.push_folded(folded, contributors);
            return;
        }

        let mut bytes = [0u8; 4];
        let source = ch.encode_utf8(&mut bytes);
        let folded = self.mapper.fold_string(source);
        let mut pending = Some(contributors);
        let mut chars = folded.chars().peekable();
        while let Some(folded_ch) = chars.next() {
            let current = if chars.peek().is_some() {
                pending.as_ref().expect("contributors remain").clone()
            } else {
                pending.take().expect("contributors remain")
            };
            self.builder.push_folded(folded_ch, current);
        }
    }
}

struct NfkcComposer {
    composee: Option<MappedScalar>,
    buffer: Vec<MappedScalar>,
    last_ccc: Option<u8>,
}

impl NfkcComposer {
    fn new() -> Self {
        Self {
            composee: None,
            buffer: Vec::new(),
            last_ccc: None,
        }
    }

    fn push(&mut self, item: MappedScalar, normalizer: &mut Normalizer) {
        let ch_class = canonical_combining_class(item.ch);
        let Some(current) = self.composee.take() else {
            if ch_class == 0 {
                self.composee = Some(item);
            } else {
                normalizer.push_nfkc(item);
            }
            return;
        };

        match self.last_ccc {
            None => {
                if let Some(composed) = compose(current.ch, item.ch) {
                    self.composee = Some(merge_scalar(current, item, composed));
                } else if ch_class == 0 {
                    normalizer.push_nfkc(current);
                    self.composee = Some(item);
                } else {
                    self.buffer.push(item);
                    self.composee = Some(current);
                    self.last_ccc = Some(ch_class);
                }
            }
            Some(last_class) => {
                if last_class >= ch_class {
                    if ch_class == 0 {
                        normalizer.push_nfkc(current);
                        for buffered in self.buffer.drain(..) {
                            normalizer.push_nfkc(buffered);
                        }
                        self.composee = Some(item);
                        self.last_ccc = None;
                    } else {
                        self.buffer.push(item);
                        self.composee = Some(current);
                        self.last_ccc = Some(ch_class);
                    }
                } else if let Some(composed) = compose(current.ch, item.ch) {
                    self.composee = Some(merge_scalar(current, item, composed));
                } else {
                    self.buffer.push(item);
                    self.composee = Some(current);
                    self.last_ccc = Some(ch_class);
                }
            }
        }
    }

    fn finish(&mut self, normalizer: &mut Normalizer) {
        if let Some(current) = self.composee.take() {
            normalizer.push_nfkc(current);
        }
        for buffered in self.buffer.drain(..) {
            normalizer.push_nfkc(buffered);
        }
        self.last_ccc = None;
    }
}

fn flush_pending(
    pending: &mut Vec<MappedScalar>,
    composer: &mut NfkcComposer,
    normalizer: &mut Normalizer,
) {
    if pending.len() > 1 {
        // Stable sort by canonical combining class; never quadratic for long
        // combining sequences.
        pending.sort_by_key(|scalar| canonical_combining_class(scalar.ch));
    }
    for mark in pending.drain(..) {
        composer.push(mark, normalizer);
    }
}

fn merge_scalar(first: MappedScalar, second: MappedScalar, ch: char) -> MappedScalar {
    MappedScalar {
        ch,
        contributors: first.contributors.merge(second.contributors),
    }
}
