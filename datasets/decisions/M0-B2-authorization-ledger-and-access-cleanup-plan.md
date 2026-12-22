# M0-B2 Technical Note — Package Grouping Keys and Offline Content Resolver

Technical note for the B-owned offline content resolver and repository data boundary, complementing the [M0-B1 technical note](M0-B1-authorized-data-custody-and-evaluation-protocol.md). Canonical requirements: [datasets.spec.md](../datasets.spec.md) and [architecture.spec.md](../../architecture.spec.md). Package grouping-key rules and resolver checks remain owned by those specs; this note records technical resolver and repository facts only.

## 1. Grouping keys and repository data boundary

- `DatasetScope` declares exact assignment and cohort grouping keys (`assignment_id`, covered `cohort_ids`) and is not an authorization mechanism. There is no `cross_cohort_authorized` flag and no standalone redundant `scope_id`. Requests whose example, row, or file assignment/cohort keys are not covered by the declared grouping keys are refused with typed reason codes and no raw content. No approval actor, grant, retention-expiry, or revocation field is part of the scope.
- All datasets, samples, fixtures, splits, excerpts, and evidence are public data and may be committed to the repository and redistributed without approval, ledger, grant, custody, retention, or deletion gates. Credentials, tokens, and secrets are never committed.
- Packages and records use opaque submission IDs and optional author keys; credentials, tokens, and secrets are never included. Identifiers and author keys are never model features and may be used only for grouping, stratification, calibration scope, or audit.
- Errors carry stable typed reason codes and never expose secrets, tokens, credentials, stack traces, or internal diagnostics.
- No dataset encryption, retention, custody, grant, or approval gate applies; local working paths are not an access-control boundary.

## 2. Offline content resolver checks

The B-owned offline content resolver is distinct from A's standalone read-only Python M1 pilot resolver. Before returning bytes it verifies:

- active declared assignment/cohort grouping keys cover the requested package row and file (cohorts and assignment are exact grouping keys, not authorization; there is no cross-cohort authorization flag);
- the lean package schema and versions defined in [datasets.spec.md](../datasets.spec.md), rejecting unknown or old keys and versions (including null) with no fallback;
- the file-aware example/side/file reference and expected `content_sha256` against immutable raw bytes;
- UTF-8 validity of returned content;
- path safety: only package-relative canonical paths; absolute paths, `..` traversal, symlink escapes, unknown files, and out-of-scope files are rejected;
- requested zero-based half-open raw byte range is within the file length (`start_byte < end_byte`);
- the row and file belong to the requested package/example/side and match the content manifest hash and byte length.

On success it returns only the requested immutable bytes or excerpt with verified provenance; on any failure it returns a typed reason code with no raw content. It performs no network, third-party, or telemetry access.

## 3. Working artifacts

Working copies, extracted archives, normalized views, chunk maps, caches, indexes, logs, and derived artifacts are ordinary local artifacts; public dataset content, identifiers, hashes, and excerpts are not treated as private and may appear where an operation requires. Logs and diagnostics still never expose secrets, tokens, credentials, stack traces, or internal diagnostics, and operations do not log unnecessary content.

Prior authorization-ledger, retention-expiry, withdrawal, cleanup-procedure, and access-log sections are superseded and removed; this note records technical resolver and repository facts only.
