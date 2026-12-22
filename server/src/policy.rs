//! Service-independent rejection precedence, status/code mapping, and pinned
//! request/run limit accounting for the future scoped server operations.
//!
//! This module owns no database, HTTP, or authentication state. Its stage
//! order, error codes/statuses, and limits mirror the pre-promotion
//! protocol-delta rules in `server/server.spec.md` (REQ-063) without changing
//! the current scaffold or adding any wire schema.

use crate::dto::{Id, RegistryScope};

/// Maximum HTTP request body size: 64 MiB.
pub const MAX_REQUEST_BODY_BYTES: usize = 64 * 1024 * 1024;
/// Maximum declared submissions per run: 500.
pub const MAX_SUBMISSIONS: usize = 500;
/// Maximum decoded bytes for one file: 1 MiB.
pub const MAX_FILE_DECODED_BYTES: usize = 1024 * 1024;
/// Maximum aggregate decoded bytes for one run including shared sources: 32 MiB.
pub const MAX_TOTAL_DECODED_BYTES: usize = 32 * 1024 * 1024;
/// Redacted exclusion code for a file isolated by the per-file decoded limit.
pub const FILE_TOO_LARGE_CODE: &str = "file_too_large";
/// Redacted exclusion code for a file whose base64 content cannot be decoded.
pub const UNDECODABLE_CODE: &str = "undecodable";

/// Request-level rejection codes and their deterministic precedence.
///
/// Variants are declared in precedence order, but callers should compare via
/// [`Rejection::priority`] or resolve simultaneous failures with [`resolve`].
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum Rejection {
    RequestTooLarge,
    Unauthenticated,
    InsufficientRole,
    MalformedRequest,
    InvalidCursor,
    NotFound,
    ScopeDenied,
    RunNotReady,
    RunLimitsExceeded,
    ValidationFailed,
    DefinitionVersionMismatch,
    DuplicateRunId,
    QueueSaturated,
}

impl Rejection {
    /// Exact snake_case wire error code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::RequestTooLarge => "request_too_large",
            Self::Unauthenticated => "unauthenticated",
            Self::InsufficientRole => "insufficient_role",
            Self::MalformedRequest => "malformed_request",
            Self::InvalidCursor => "invalid_cursor",
            Self::NotFound => "not_found",
            Self::ScopeDenied => "scope_denied",
            Self::RunNotReady => "run_not_ready",
            Self::RunLimitsExceeded => "run_limits_exceeded",
            Self::ValidationFailed => "validation_failed",
            Self::DefinitionVersionMismatch => "definition_version_mismatch",
            Self::DuplicateRunId => "duplicate_run_id",
            Self::QueueSaturated => "queue_saturated",
        }
    }

    /// Exact HTTP status code paired with [`Rejection::code`].
    pub const fn status(self) -> u16 {
        match self {
            Self::MalformedRequest | Self::InvalidCursor => 400,
            Self::Unauthenticated => 401,
            Self::InsufficientRole | Self::ScopeDenied => 403,
            Self::NotFound => 404,
            Self::RunNotReady | Self::DuplicateRunId => 409,
            Self::RequestTooLarge => 413,
            Self::RunLimitsExceeded | Self::ValidationFailed | Self::DefinitionVersionMismatch => {
                422
            }
            Self::QueueSaturated => 429,
        }
    }

    /// Precedence rank; lower values win simultaneous failures.
    ///
    /// The gaps follow the spec stage order:
    /// 0 body cap; 10–11 authentication/role; 20–21 syntax/cursor;
    /// 30–31 concealed resource/scope; 40 readiness; 50–52 business
    /// validation (limits, then validation, then definition version);
    /// 60–61 duplicate then capacity.
    pub const fn priority(self) -> u8 {
        match self {
            Self::RequestTooLarge => 0,
            Self::Unauthenticated => 10,
            Self::InsufficientRole => 11,
            Self::MalformedRequest => 20,
            Self::InvalidCursor => 21,
            Self::NotFound => 30,
            Self::ScopeDenied => 31,
            Self::RunNotReady => 40,
            Self::RunLimitsExceeded => 50,
            Self::ValidationFailed => 51,
            Self::DefinitionVersionMismatch => 52,
            Self::DuplicateRunId => 60,
            Self::QueueSaturated => 61,
        }
    }
}

/// Resolve simultaneous failures by returning the earliest winning rejection.
///
/// Returns `None` when no failure was observed.
pub fn resolve(failures: impl IntoIterator<Item = Rejection>) -> Option<Rejection> {
    let mut winner: Option<Rejection> = None;
    for failure in failures {
        match winner {
            Some(current) if current.priority() <= failure.priority() => {}
            _ => winner = Some(failure),
        }
    }
    winner
}

/// Streaming request-body size accountant implementing the 64 MiB hard cap.
///
/// Bytes are counted as chunks arrive and never buffered, copied, or
/// truncated. The exact cap is allowed; one byte over returns
/// [`Rejection::RequestTooLarge`] without mutating the observed count.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct RequestBodyLimit {
    observed_bytes: usize,
}

impl RequestBodyLimit {
    pub const fn new() -> Self {
        Self { observed_bytes: 0 }
    }

    /// Count one streamed body chunk.
    pub fn accept(&mut self, chunk: &[u8]) -> Result<(), Rejection> {
        self.observe(chunk.len())
    }

    /// Count `bytes` additional body bytes with checked arithmetic.
    pub fn observe(&mut self, bytes: usize) -> Result<(), Rejection> {
        let next = self
            .observed_bytes
            .checked_add(bytes)
            .ok_or(Rejection::RequestTooLarge)?;
        if next > MAX_REQUEST_BODY_BYTES {
            return Err(Rejection::RequestTooLarge);
        }
        self.observed_bytes = next;
        Ok(())
    }

    pub const fn observed_bytes(&self) -> usize {
        self.observed_bytes
    }

    pub const fn remaining_bytes(&self) -> usize {
        MAX_REQUEST_BODY_BYTES - self.observed_bytes
    }
}

/// Per-file outcome from decoded-byte limit accounting.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum FileLimitOutcome {
    /// Decoded content is within the 1 MiB per-file bound.
    WithinLimit { decoded_bytes: usize },
    /// Decoded content exceeds 1 MiB; isolate only this file (`file_too_large`).
    IsolatedTooLarge { decoded_bytes: usize },
    /// Content is not canonical standard base64; it contributes zero aggregate
    /// bytes and is isolated per file as invalid content.
    Undecodable,
}

impl FileLimitOutcome {
    /// Decoded byte count contributed to the aggregate limit.
    pub const fn decoded_bytes(self) -> usize {
        match self {
            Self::WithinLimit { decoded_bytes } | Self::IsolatedTooLarge { decoded_bytes } => {
                decoded_bytes
            }
            Self::Undecodable => 0,
        }
    }

    /// True when the file must be isolated in the redacted exclusion ledger
    /// instead of failing the whole request.
    pub const fn is_isolated(self) -> bool {
        matches!(self, Self::IsolatedTooLarge { .. } | Self::Undecodable)
    }

    /// Redacted exclusion code for an isolated file, if any.
    pub const fn exclusion_code(self) -> Option<&'static str> {
        match self {
            Self::WithinLimit { .. } => None,
            Self::IsolatedTooLarge { .. } => Some(FILE_TOO_LARGE_CODE),
            Self::Undecodable => Some(UNDECODABLE_CODE),
        }
    }
}

/// Streaming per-run limit accountant for submission counts and decoded bytes.
///
/// Counters are checked with `checked_add` and remain unchanged on rejection.
/// Every validly decoded file — including one later isolated for exceeding the
/// per-file limit and shared-source files semantically outside the run's scope
/// — contributes its full decoded size to the 32 MiB aggregate, matching Core
/// preparation. Undecodable base64 contributes zero. Eligibility filtering is
/// separate from limit accounting.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct RunLimitAccount {
    submissions: usize,
    total_decoded_bytes: usize,
}

impl RunLimitAccount {
    pub const fn new() -> Self {
        Self {
            submissions: 0,
            total_decoded_bytes: 0,
        }
    }

    /// Count one declared submission; more than 500 fails the request.
    pub fn count_submission(&mut self) -> Result<(), Rejection> {
        let next = self
            .submissions
            .checked_add(1)
            .ok_or(Rejection::RunLimitsExceeded)?;
        if next > MAX_SUBMISSIONS {
            return Err(Rejection::RunLimitsExceeded);
        }
        self.submissions = next;
        Ok(())
    }

    /// Add decoded bytes to the 32 MiB aggregate with checked arithmetic.
    pub fn account_decoded_bytes(&mut self, decoded_bytes: usize) -> Result<(), Rejection> {
        let next = self
            .total_decoded_bytes
            .checked_add(decoded_bytes)
            .ok_or(Rejection::RunLimitsExceeded)?;
        if next > MAX_TOTAL_DECODED_BYTES {
            return Err(Rejection::RunLimitsExceeded);
        }
        self.total_decoded_bytes = next;
        Ok(())
    }

    /// Account one declared file's canonical standard-base64 content.
    ///
    /// Aggregate overflow is a request-level `run_limits_exceeded` error; a
    /// file merely over the per-file limit is isolated and the account stays
    /// usable for the rest of the run.
    pub fn account_file(&mut self, content_base64: &str) -> Result<FileLimitOutcome, Rejection> {
        let Some(decoded_bytes) = decoded_base64_len(content_base64) else {
            return Ok(FileLimitOutcome::Undecodable);
        };
        self.account_decoded_bytes(decoded_bytes)?;
        if decoded_bytes > MAX_FILE_DECODED_BYTES {
            Ok(FileLimitOutcome::IsolatedTooLarge { decoded_bytes })
        } else {
            Ok(FileLimitOutcome::WithinLimit { decoded_bytes })
        }
    }

    pub const fn submissions(&self) -> usize {
        self.submissions
    }

    pub const fn total_decoded_bytes(&self) -> usize {
        self.total_decoded_bytes
    }

    pub const fn remaining_submissions(&self) -> usize {
        MAX_SUBMISSIONS - self.submissions
    }

    pub const fn remaining_decoded_bytes(&self) -> usize {
        MAX_TOTAL_DECODED_BYTES - self.total_decoded_bytes
    }

    /// Account one shared-source entry's declared files before any semantic
    /// eligibility filtering. Every decodable shared-source file contributes
    /// to the aggregate and overflow limits, including entries outside the
    /// run's assignment/cohort scope; use [`shared_source_in_scope`] separately
    /// to decide eligibility. Files are streamed in declaration order with the
    /// same per-file isolation rules as submission files.
    pub fn account_shared_source<'a>(
        &mut self,
        files: impl IntoIterator<Item = &'a str>,
        mut visit: impl FnMut(FileLimitOutcome),
    ) -> Result<(), Rejection> {
        for content_base64 in files {
            visit(self.account_file(content_base64)?);
        }
        Ok(())
    }
}

/// True when a declared shared-source registry scope applies to the run.
///
/// The entry is scoped to the run when its assignment list includes the run
/// assignment and its cohort list intersects the run's authorized cohorts.
/// This is an eligibility predicate only: decoded-byte limit accounting counts
/// all decodable shared-source files before eligibility is applied.
pub fn shared_source_in_scope(
    scope: &RegistryScope,
    run_assignment_id: &Id,
    authorized_cohort_ids: &[Id],
) -> bool {
    scope.assignment_ids.contains(run_assignment_id)
        && scope
            .cohort_ids
            .iter()
            .any(|cohort_id| authorized_cohort_ids.contains(cohort_id))
}

/// Return the decoded byte length when canonical standard base64 is valid.
///
/// Allocation-free strict validation matching standard decoding: canonical
/// padding, standard alphabet, and zero trailing bits. `None` means decoding
/// fails and the file contributes zero aggregate bytes.
fn decoded_base64_len(encoded: &str) -> Option<usize> {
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

#[cfg(test)]
mod tests {
    use super::*;

    const ORDERED: [Rejection; 13] = [
        Rejection::RequestTooLarge,
        Rejection::Unauthenticated,
        Rejection::InsufficientRole,
        Rejection::MalformedRequest,
        Rejection::InvalidCursor,
        Rejection::NotFound,
        Rejection::ScopeDenied,
        Rejection::RunNotReady,
        Rejection::RunLimitsExceeded,
        Rejection::ValidationFailed,
        Rejection::DefinitionVersionMismatch,
        Rejection::DuplicateRunId,
        Rejection::QueueSaturated,
    ];

    fn id(value: &str) -> Id {
        Id(value.to_owned())
    }

    /// Canonical standard base64 for `decoded_len` zero bytes.
    fn zero_base64(decoded_len: usize) -> String {
        let mut encoded = "A".repeat((decoded_len / 3) * 4);
        match decoded_len % 3 {
            0 => {}
            1 => encoded.push_str("AA=="),
            2 => encoded.push_str("AAA="),
            _ => unreachable!(),
        }
        encoded
    }

    #[test]
    fn pinned_limits_match_spec_values() {
        assert_eq!(MAX_REQUEST_BODY_BYTES, 67_108_864);
        assert_eq!(MAX_SUBMISSIONS, 500);
        assert_eq!(MAX_FILE_DECODED_BYTES, 1_048_576);
        assert_eq!(MAX_TOTAL_DECODED_BYTES, 33_554_432);
        assert_eq!(FILE_TOO_LARGE_CODE, "file_too_large");
        assert_eq!(UNDECODABLE_CODE, "undecodable");
    }

    #[test]
    fn rejection_codes_and_statuses_match_spec_mapping() {
        let expected = [
            (Rejection::RequestTooLarge, "request_too_large", 413),
            (Rejection::Unauthenticated, "unauthenticated", 401),
            (Rejection::InsufficientRole, "insufficient_role", 403),
            (Rejection::MalformedRequest, "malformed_request", 400),
            (Rejection::InvalidCursor, "invalid_cursor", 400),
            (Rejection::NotFound, "not_found", 404),
            (Rejection::ScopeDenied, "scope_denied", 403),
            (Rejection::RunNotReady, "run_not_ready", 409),
            (Rejection::RunLimitsExceeded, "run_limits_exceeded", 422),
            (Rejection::ValidationFailed, "validation_failed", 422),
            (
                Rejection::DefinitionVersionMismatch,
                "definition_version_mismatch",
                422,
            ),
            (Rejection::DuplicateRunId, "duplicate_run_id", 409),
            (Rejection::QueueSaturated, "queue_saturated", 429),
        ];
        assert_eq!(expected.len(), ORDERED.len());

        let mut codes = std::collections::BTreeSet::new();
        for (rejection, code, status) in expected {
            assert_eq!(rejection.code(), code);
            assert_eq!(rejection.status(), status);
            assert!(codes.insert(code), "duplicate code {code}");
        }
        assert!(
            ORDERED
                .iter()
                .all(|rejection| codes.contains(rejection.code()))
        );
    }

    #[test]
    fn rejection_priority_orders_every_competing_pair() {
        for pair in ORDERED.windows(2) {
            assert!(
                pair[0].priority() < pair[1].priority(),
                "{:?} must precede {:?}",
                pair[0],
                pair[1]
            );
        }

        for (index, earlier) in ORDERED.iter().enumerate() {
            for later in &ORDERED[index + 1..] {
                assert_eq!(resolve([*later, *earlier]), Some(*earlier));
                assert_eq!(resolve([*earlier, *later]), Some(*earlier));
                assert_eq!(resolve([*earlier, *later, *earlier]), Some(*earlier));
            }
        }

        assert_eq!(resolve(Vec::<Rejection>::new()), None);
    }

    #[test]
    fn simultaneous_failures_resolve_by_documented_stages() {
        // Stage 1 body cap wins over every later stage.
        assert_eq!(
            resolve([
                Rejection::QueueSaturated,
                Rejection::ValidationFailed,
                Rejection::Unauthenticated,
                Rejection::RequestTooLarge,
            ]),
            Some(Rejection::RequestTooLarge)
        );
        // Stage 2 authentication, then role.
        assert_eq!(
            resolve([Rejection::InsufficientRole, Rejection::Unauthenticated]),
            Some(Rejection::Unauthenticated)
        );
        assert_eq!(
            resolve([Rejection::MalformedRequest, Rejection::InsufficientRole]),
            Some(Rejection::InsufficientRole)
        );
        // Stage 3 syntax, then cursor binding.
        assert_eq!(
            resolve([Rejection::InvalidCursor, Rejection::MalformedRequest]),
            Some(Rejection::MalformedRequest)
        );
        assert_eq!(
            resolve([Rejection::NotFound, Rejection::InvalidCursor]),
            Some(Rejection::InvalidCursor)
        );
        // Stage 4 concealed resource then scope denial.
        assert_eq!(
            resolve([Rejection::RunNotReady, Rejection::NotFound]),
            Some(Rejection::NotFound)
        );
        assert_eq!(
            resolve([Rejection::RunLimitsExceeded, Rejection::ScopeDenied]),
            Some(Rejection::ScopeDenied)
        );
        // Stage 5 readiness.
        assert_eq!(
            resolve([Rejection::RunLimitsExceeded, Rejection::RunNotReady]),
            Some(Rejection::RunNotReady)
        );
        // Stage 6 limits before semantic validation, validation before version.
        assert_eq!(
            resolve([Rejection::ValidationFailed, Rejection::RunLimitsExceeded]),
            Some(Rejection::RunLimitsExceeded)
        );
        assert_eq!(
            resolve([
                Rejection::DefinitionVersionMismatch,
                Rejection::ValidationFailed,
            ]),
            Some(Rejection::ValidationFailed)
        );
        // Stage 7 duplicate before capacity.
        assert_eq!(
            resolve([Rejection::QueueSaturated, Rejection::DuplicateRunId]),
            Some(Rejection::DuplicateRunId)
        );
    }

    #[test]
    fn request_body_limit_streams_to_exact_boundary() {
        let mut limit = RequestBodyLimit::new();
        assert_eq!(limit, RequestBodyLimit::default());
        assert_eq!(limit.observed_bytes(), 0);
        assert_eq!(limit.remaining_bytes(), MAX_REQUEST_BODY_BYTES);

        let chunk = [0u8; 4096];
        for _ in 0..(MAX_REQUEST_BODY_BYTES / chunk.len()) {
            limit.accept(&chunk).expect("chunk within body cap");
        }
        assert_eq!(limit.observed_bytes(), MAX_REQUEST_BODY_BYTES);
        assert_eq!(limit.remaining_bytes(), 0);

        assert_eq!(limit.accept(b""), Ok(()));
        assert_eq!(limit.accept(b"x"), Err(Rejection::RequestTooLarge));
        assert_eq!(limit.observed_bytes(), MAX_REQUEST_BODY_BYTES);
    }

    #[test]
    fn request_body_limit_rejects_over_cap_without_mutating_state() {
        let mut limit = RequestBodyLimit::new();
        assert_eq!(limit.observe(MAX_REQUEST_BODY_BYTES - 1), Ok(()));
        assert_eq!(limit.remaining_bytes(), 1);
        assert_eq!(limit.observe(2), Err(Rejection::RequestTooLarge));
        assert_eq!(limit.observed_bytes(), MAX_REQUEST_BODY_BYTES - 1);
        assert_eq!(limit.observe(1), Ok(()));
        assert_eq!(limit.observed_bytes(), MAX_REQUEST_BODY_BYTES);

        let mut single = RequestBodyLimit::new();
        assert_eq!(
            single.observe(MAX_REQUEST_BODY_BYTES + 1),
            Err(Rejection::RequestTooLarge)
        );
        assert_eq!(single.observed_bytes(), 0);

        let mut overflow = RequestBodyLimit::new();
        assert_eq!(overflow.observe(1), Ok(()));
        assert_eq!(
            overflow.observe(usize::MAX),
            Err(Rejection::RequestTooLarge)
        );
        assert_eq!(overflow.observed_bytes(), 1);
    }

    #[test]
    fn submission_count_allows_exact_limit_and_rejects_next() {
        let mut account = RunLimitAccount::new();
        assert_eq!(account, RunLimitAccount::default());
        for expected in 1..=MAX_SUBMISSIONS {
            assert_eq!(account.count_submission(), Ok(()));
            assert_eq!(account.submissions(), expected);
        }
        assert_eq!(account.remaining_submissions(), 0);
        assert_eq!(
            account.count_submission(),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(account.submissions(), MAX_SUBMISSIONS);
    }

    #[test]
    fn decoded_base64_length_matches_canonical_standard_rules() {
        assert_eq!(decoded_base64_len(""), Some(0));
        assert_eq!(decoded_base64_len("AA=="), Some(1));
        assert_eq!(decoded_base64_len("AAA="), Some(2));
        assert_eq!(decoded_base64_len("AAAA"), Some(3));
        assert_eq!(decoded_base64_len("AAAAAA=="), Some(4));
        assert_eq!(decoded_base64_len("++//"), Some(3));
        assert_eq!(decoded_base64_len("+/+/"), Some(3));

        for invalid in [
            "A", "AA", "AAA", "AAAAA", "AB==", "AAB=", "AA=A", "AA===", "====", "A===", "AA== ",
            "AA==\n", "A A=", "AA-_", "AA+/=", "éééé",
        ] {
            assert_eq!(decoded_base64_len(invalid), None, "input {invalid:?}");
        }
    }

    #[test]
    fn file_limit_allows_exact_per_file_bound_and_isolates_oversize() {
        let exact = zero_base64(MAX_FILE_DECODED_BYTES);
        let over = zero_base64(MAX_FILE_DECODED_BYTES + 1);
        assert_eq!(decoded_base64_len(&exact), Some(MAX_FILE_DECODED_BYTES));
        assert_eq!(decoded_base64_len(&over), Some(MAX_FILE_DECODED_BYTES + 1));

        let mut account = RunLimitAccount::new();
        let outcome = account
            .account_file(&exact)
            .expect("exact file bound accepted");
        assert_eq!(
            outcome,
            FileLimitOutcome::WithinLimit {
                decoded_bytes: MAX_FILE_DECODED_BYTES
            }
        );
        assert!(!outcome.is_isolated());
        assert_eq!(outcome.decoded_bytes(), MAX_FILE_DECODED_BYTES);
        assert_eq!(outcome.exclusion_code(), None);
        assert_eq!(account.total_decoded_bytes(), MAX_FILE_DECODED_BYTES);

        let mut isolated = RunLimitAccount::new();
        let outcome = isolated
            .account_file(&over)
            .expect("oversize file is isolated instead of failing the request");
        assert_eq!(
            outcome,
            FileLimitOutcome::IsolatedTooLarge {
                decoded_bytes: MAX_FILE_DECODED_BYTES + 1
            }
        );
        assert!(outcome.is_isolated());
        assert_eq!(outcome.decoded_bytes(), MAX_FILE_DECODED_BYTES + 1);
        assert_eq!(outcome.exclusion_code(), Some("file_too_large"));
        assert_eq!(isolated.total_decoded_bytes(), MAX_FILE_DECODED_BYTES + 1);
    }

    #[test]
    fn file_limit_isolates_invalid_base64_without_aggregate_contribution() {
        let mut account = RunLimitAccount::new();
        for invalid in [
            "not base64!",
            "AB==",
            "AAB=",
            "AAA",
            "AA===",
            "AA==\n",
            "AA-_",
            "A A=",
        ] {
            let outcome = account
                .account_file(invalid)
                .expect("invalid file is isolated per file");
            assert_eq!(outcome, FileLimitOutcome::Undecodable, "input {invalid:?}");
            assert!(outcome.is_isolated());
            assert_eq!(outcome.decoded_bytes(), 0);
            assert_eq!(outcome.exclusion_code(), Some("undecodable"));
        }
        assert_eq!(account.total_decoded_bytes(), 0);

        let tiny = account.account_file("AA==").expect("valid small file");
        assert_eq!(tiny, FileLimitOutcome::WithinLimit { decoded_bytes: 1 });
        assert_eq!(account.total_decoded_bytes(), 1);

        let empty = account
            .account_file("")
            .expect("empty base64 decodes to zero bytes");
        assert_eq!(empty, FileLimitOutcome::WithinLimit { decoded_bytes: 0 });
        assert_eq!(account.total_decoded_bytes(), 1);
    }

    #[test]
    fn aggregate_limit_exact_boundary_includes_submissions_and_shared_sources() {
        let one_mib = zero_base64(MAX_FILE_DECODED_BYTES);

        let mut account = RunLimitAccount::new();
        for index in 0..16 {
            account.count_submission().expect("within submission limit");
            let outcome = account
                .account_file(&one_mib)
                .expect("within aggregate limit");
            assert_eq!(
                outcome,
                FileLimitOutcome::WithinLimit {
                    decoded_bytes: MAX_FILE_DECODED_BYTES
                },
                "submission file {index}"
            );
        }
        for _ in 0..16 {
            account
                .account_shared_source([one_mib.as_str()], |outcome| {
                    assert_eq!(
                        outcome,
                        FileLimitOutcome::WithinLimit {
                            decoded_bytes: MAX_FILE_DECODED_BYTES
                        }
                    );
                })
                .expect("shared-source file within aggregate limit");
        }
        assert_eq!(account.submissions(), 16);
        assert_eq!(account.total_decoded_bytes(), MAX_TOTAL_DECODED_BYTES);
        assert_eq!(account.remaining_decoded_bytes(), 0);

        assert_eq!(
            account.account_file("AA=="),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(account.total_decoded_bytes(), MAX_TOTAL_DECODED_BYTES);
        assert_eq!(
            account.account_file(&zero_base64(MAX_FILE_DECODED_BYTES + 1)),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(account.total_decoded_bytes(), MAX_TOTAL_DECODED_BYTES);
    }

    #[test]
    fn aggregate_decoded_limit_exact_boundary_and_overflow() {
        let mut account = RunLimitAccount::new();
        assert_eq!(
            account.account_decoded_bytes(MAX_TOTAL_DECODED_BYTES - 1),
            Ok(())
        );
        assert_eq!(account.remaining_decoded_bytes(), 1);
        assert_eq!(
            account.account_decoded_bytes(2),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(account.total_decoded_bytes(), MAX_TOTAL_DECODED_BYTES - 1);
        assert_eq!(account.account_decoded_bytes(1), Ok(()));
        assert_eq!(account.total_decoded_bytes(), MAX_TOTAL_DECODED_BYTES);
        assert_eq!(account.account_decoded_bytes(0), Ok(()));
        assert_eq!(
            account.account_decoded_bytes(1),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(account.total_decoded_bytes(), MAX_TOTAL_DECODED_BYTES);

        let mut single = RunLimitAccount::new();
        assert_eq!(
            single.account_decoded_bytes(MAX_TOTAL_DECODED_BYTES + 1),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(single.total_decoded_bytes(), 0);

        let mut overflow = RunLimitAccount::new();
        assert_eq!(overflow.account_decoded_bytes(1), Ok(()));
        assert_eq!(
            overflow.account_decoded_bytes(usize::MAX),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(overflow.total_decoded_bytes(), 1);
    }

    #[test]
    fn isolated_oversize_file_still_consumes_aggregate_budget() {
        let over = zero_base64(MAX_FILE_DECODED_BYTES + 1);
        let mut account = RunLimitAccount::new();
        assert_eq!(
            account.account_decoded_bytes(MAX_TOTAL_DECODED_BYTES - MAX_FILE_DECODED_BYTES),
            Ok(())
        );
        assert_eq!(
            account.account_file(&over),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(
            account.total_decoded_bytes(),
            MAX_TOTAL_DECODED_BYTES - MAX_FILE_DECODED_BYTES
        );

        let exact = zero_base64(MAX_FILE_DECODED_BYTES);
        assert_eq!(
            account.account_file(&exact),
            Ok(FileLimitOutcome::WithinLimit {
                decoded_bytes: MAX_FILE_DECODED_BYTES
            })
        );
        assert_eq!(account.total_decoded_bytes(), MAX_TOTAL_DECODED_BYTES);
    }

    #[test]
    fn undecodable_file_never_exceeds_a_full_aggregate() {
        let mut account = RunLimitAccount::new();
        assert_eq!(
            account.account_decoded_bytes(MAX_TOTAL_DECODED_BYTES),
            Ok(())
        );
        assert_eq!(
            account.account_file("AB=="),
            Ok(FileLimitOutcome::Undecodable)
        );
        assert_eq!(account.total_decoded_bytes(), MAX_TOTAL_DECODED_BYTES);
    }

    #[test]
    fn shared_source_accounting_counts_out_of_scope_bytes_before_eligibility() {
        let run_assignment = id("hw1");
        let authorized_cohorts = [id("c1")];
        let out_of_assignment = RegistryScope {
            assignment_ids: vec![id("hw2")],
            cohort_ids: vec![id("c1")],
        };
        let out_of_cohort = RegistryScope {
            assignment_ids: vec![id("hw1")],
            cohort_ids: vec![id("c2")],
        };
        assert!(!shared_source_in_scope(
            &out_of_assignment,
            &run_assignment,
            &authorized_cohorts
        ));
        assert!(!shared_source_in_scope(
            &out_of_cohort,
            &run_assignment,
            &authorized_cohorts
        ));

        let over = zero_base64(MAX_FILE_DECODED_BYTES + 1);
        let mut account = RunLimitAccount::new();
        let mut outcomes = Vec::new();
        account
            .account_shared_source([over.as_str()], |outcome| outcomes.push(outcome))
            .expect("out-of-scope decodable bytes still count toward aggregate");
        assert_eq!(
            outcomes,
            vec![FileLimitOutcome::IsolatedTooLarge {
                decoded_bytes: MAX_FILE_DECODED_BYTES + 1
            }]
        );
        assert_eq!(account.total_decoded_bytes(), MAX_FILE_DECODED_BYTES + 1);

        account
            .account_shared_source(["AB=="], |_| {})
            .expect("undecodable shared-source file contributes zero");
        assert_eq!(account.total_decoded_bytes(), MAX_FILE_DECODED_BYTES + 1);
    }

    #[test]
    fn out_of_scope_shared_source_overflow_precedes_eligibility_and_isolation() {
        let run_assignment = id("hw1");
        let authorized_cohorts = [id("c1")];
        let out_of_scope = RegistryScope {
            assignment_ids: vec![id("hw2")],
            cohort_ids: vec![id("c2")],
        };
        assert!(!shared_source_in_scope(
            &out_of_scope,
            &run_assignment,
            &authorized_cohorts
        ));

        let mut account = RunLimitAccount::new();
        assert_eq!(
            account.account_decoded_bytes(MAX_TOTAL_DECODED_BYTES - MAX_FILE_DECODED_BYTES),
            Ok(())
        );
        let over = zero_base64(MAX_FILE_DECODED_BYTES + 1);
        let mut visited = 0;
        assert_eq!(
            account.account_shared_source([over.as_str()], |_| visited += 1),
            Err(Rejection::RunLimitsExceeded)
        );
        assert_eq!(visited, 0);
        assert_eq!(
            account.total_decoded_bytes(),
            MAX_TOTAL_DECODED_BYTES - MAX_FILE_DECODED_BYTES
        );
        assert_eq!(
            resolve([Rejection::ValidationFailed, Rejection::RunLimitsExceeded]),
            Some(Rejection::RunLimitsExceeded)
        );
    }

    #[test]
    fn shared_source_scope_requires_run_assignment_and_authorized_cohort() {
        let scope = RegistryScope {
            assignment_ids: vec![id("hw1"), id("hw2")],
            cohort_ids: vec![id("c1"), id("c2")],
        };
        let run_assignment = id("hw1");
        assert!(shared_source_in_scope(
            &scope,
            &run_assignment,
            &[id("c2"), id("c3")]
        ));
        assert!(!shared_source_in_scope(&scope, &id("hw3"), &[id("c2")]));
        assert!(!shared_source_in_scope(
            &scope,
            &run_assignment,
            &[id("c3")]
        ));
        assert!(!shared_source_in_scope(&scope, &run_assignment, &[]));
        assert!(!shared_source_in_scope(
            &RegistryScope {
                assignment_ids: vec![id("hw1")],
                cohort_ids: vec![id("c1")],
            },
            &run_assignment,
            &[id("c2")]
        ));
    }
}
