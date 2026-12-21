//! Lazy exhaustive unordered pair enumeration with stable, scope-aware pair
//! identity.
//!
//! [`PreparedRun::exhaustive_pairs`] derives every eligible unordered pair on
//! demand from the prepared submissions without materializing the quadratic
//! pair set. Each eligible pair is yielded exactly once with no self-pairs,
//! including pairs whose submissions have no valid files.
//!
//! # Pair identifier byte framing
//!
//! A pair identifier is the lowercase hexadecimal SHA-256 digest of the
//! following canonical byte sequence:
//!
//! ```text
//! frame(DOMAIN_LABEL)
//!     || frame(assignment_id)
//!     || u64_be(cohort_count)
//!     || frame(sorted_unique_included_cohort_ids[0])
//!     || ...
//!     || frame(sorted_unique_included_cohort_ids[cohort_count - 1])
//!     || frame(min(left_submission_id, right_submission_id))
//!     || frame(max(left_submission_id, right_submission_id))
//! ```
//!
//! where `frame(bytes)` is an 8-byte big-endian byte length followed by the
//! bytes themselves, `u64_be` is an 8-byte big-endian integer, and
//! `DOMAIN_LABEL` is the fixed versioned constant
//! `homework-detector/unordered-pair-id/v1`. The canonical scope prefix
//! (domain label, assignment identifier, and sorted unique cohort
//! identifiers) is hashed once per enumeration; each pair clones that hash
//! state and frames only its two lexicographically sorted submission
//! identifiers. The derivation does not depend on comparison mode, input
//! order, metadata, or pair outcome.

use sha2::{Digest, Sha256};

use crate::{ComparisonMode, DetectionError, DetectionScope, Id, PreparedRun, SnapshotSubmission};

/// Fixed, versioned domain-separation label for unordered pair identity.
const PAIR_ID_DOMAIN_LABEL: &[u8] = b"homework-detector/unordered-pair-id/v1";

/// One eligible unordered pair of prepared submissions.
pub struct ExhaustivePair<'a> {
    pub pair_id: Id,
    pub left: &'a SnapshotSubmission,
    pub right: &'a SnapshotSubmission,
}

impl PreparedRun {
    /// Lazily enumerate every eligible unordered pair in exhaustive mode.
    ///
    /// Pairs are yielded in prepared submission order (lexicographic by
    /// submission identifier) with the earlier submission as `left` and the
    /// later one as `right`. Submissions without valid files remain eligible
    /// for downstream coverage accounting, and no risk or status is assigned
    /// here.
    ///
    /// Returns an error when the prepared run is not in exhaustive mode.
    pub fn exhaustive_pairs(
        &self,
    ) -> Result<impl Iterator<Item = ExhaustivePair<'_>>, DetectionError> {
        if *self.mode() != ComparisonMode::Exhaustive {
            return Err(DetectionError {
                code: "unsupported_mode".to_owned(),
                message: "exhaustive pair enumeration requires exhaustive mode".to_owned(),
            });
        }

        Ok(ExhaustivePairs {
            scope_hasher: scope_hash_state(self.scope()),
            submissions: self.submissions(),
            left: 0,
            right: 1,
        })
    }
}

struct ExhaustivePairs<'a> {
    scope_hasher: Sha256,
    submissions: &'a [SnapshotSubmission],
    left: usize,
    right: usize,
}

impl<'a> Iterator for ExhaustivePairs<'a> {
    type Item = ExhaustivePair<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        let submission_count = self.submissions.len();
        if submission_count < 2 || self.left >= submission_count - 1 {
            return None;
        }

        let left = &self.submissions[self.left];
        let right = &self.submissions[self.right];
        let pair_id = pair_id(
            &self.scope_hasher,
            left.submission_id(),
            right.submission_id(),
        );

        self.right += 1;
        if self.right == submission_count {
            self.left += 1;
            self.right = self.left + 1;
        }

        Some(ExhaustivePair {
            pair_id,
            left,
            right,
        })
    }
}

/// Hash the canonical scope prefix once before any pair is derived.
pub(crate) fn scope_hash_state(scope: &DetectionScope) -> Sha256 {
    let mut state = Sha256::new();
    update_framed(&mut state, PAIR_ID_DOMAIN_LABEL);
    update_framed(&mut state, scope.assignment_id.as_bytes());

    let mut cohort_ids: Vec<&str> = scope
        .included_cohort_ids
        .iter()
        .map(String::as_str)
        .collect();
    cohort_ids.sort_unstable();
    cohort_ids.dedup();

    state.update((cohort_ids.len() as u64).to_be_bytes());
    for cohort_id in cohort_ids {
        update_framed(&mut state, cohort_id.as_bytes());
    }

    state
}

/// Derive the unordered pair identifier by cloning the scope hash state.
pub(crate) fn pair_id(
    scope_hasher: &Sha256,
    left_submission_id: &str,
    right_submission_id: &str,
) -> Id {
    let (first, second) = if left_submission_id <= right_submission_id {
        (left_submission_id, right_submission_id)
    } else {
        (right_submission_id, left_submission_id)
    };

    let mut state = scope_hasher.clone();
    update_framed(&mut state, first.as_bytes());
    update_framed(&mut state, second.as_bytes());

    let digest = state.finalize();
    lowercase_hex(digest.as_slice())
}

fn update_framed(state: &mut Sha256, bytes: &[u8]) {
    state.update((bytes.len() as u64).to_be_bytes());
    state.update(bytes);
}

fn lowercase_hex(bytes: &[u8]) -> String {
    const HEX_DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        hex.push(HEX_DIGITS[(byte >> 4) as usize] as char);
        hex.push(HEX_DIGITS[(byte & 0x0f) as usize] as char);
    }
    hex
}
