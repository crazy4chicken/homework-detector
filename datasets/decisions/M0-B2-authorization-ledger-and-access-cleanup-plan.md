# M0-B2 Technical Note — Authorization Scope and Offline Content Resolver

Technical note for the B-owned offline content resolver and repository data boundary, complementing the [M0-B1 technical note](M0-B1-authorized-data-custody-and-evaluation-protocol.md). Canonical requirements: [datasets.spec.md](../datasets.spec.md) and [architecture.spec.md](../../architecture.spec.md). Runtime authorization and scope controls remain owned by those specs; this note records technical resolver and repository facts only.

## 1. Runtime scope and repository data boundary

- `DatasetScope` is enforced at runtime: `assignment_id`, covered `cohort_ids`, and `cross_cohort_authorized` are checked; requests without matching scope or with uncovered cohorts are refused with typed reason codes and no raw content. Cross-cohort access requires `cross_cohort_authorized = true` and full cohort coverage. No approval actor, grant, retention-expiry, or revocation field is part of the scope.
- All datasets, samples, fixtures, splits, excerpts, and evidence are public data and may be committed to the repository and redistributed without approval, ledger, grant, custody, retention, or deletion gates. Credentials, tokens, and secrets are never committed.
- Packages and records use opaque submission IDs and optional author keys; credentials, tokens, and secrets are never included. Identifiers and author keys are never model features and may be used only for grouping, stratification, calibration scope, or audit.
- Errors carry stable typed reason codes and never expose secrets, tokens, credentials, stack traces, or internal diagnostics.
- No dataset encryption, retention, custody, grant, or approval gate applies; local working paths are not an access-control boundary.

## 2. Offline content resolver checks

The B-controlled `AuthorizedContentResolver` is distinct from A's standalone read-only Python M1 pilot resolver. Before returning bytes it verifies:

- active `DatasetScope` scope (assignment, cohort coverage, cross-cohort flag);
- the file-aware example/side/file reference and expected `content_sha256` against immutable raw bytes;
- UTF-8 validity of returned content;
- path safety: only package-relative canonical paths; absolute paths, `..` traversal, symlink escapes, unknown files, and out-of-scope files are rejected;
- requested zero-based half-open raw byte range is within the file length (`start_byte < end_byte`);
- the row and file belong to the requested package/example/side and match the content manifest hash and byte length.

On success it returns only the requested immutable bytes or excerpt with verified provenance; on any failure it returns a typed reason code with no raw content. It performs no network, third-party, or telemetry access.

## 3. Working artifacts

Working copies, extracted archives, normalized views, chunk maps, caches, indexes, logs, and derived artifacts are ordinary local artifacts; public dataset content, identifiers, hashes, and excerpts are not treated as private and may appear where an operation requires. Logs and diagnostics still never expose secrets, tokens, credentials, stack traces, or internal diagnostics, and operations do not log unnecessary content.

Prior authorization-ledger, retention-expiry, withdrawal, cleanup-procedure, and access-log sections are superseded and removed; this note records technical resolver and repository facts only.
