# Server Specification

Canonical design: [architecture.spec.md](../architecture.spec.md). Global tracker: [architecture.task.md](../architecture.task.md). Server tracker: [server.task.md](server.task.md).

Owners of related boundaries: [core](../core/core.spec.md) (detection engine, cohort analysis, evidence), [model](../model/model.spec.md) (encoder/model boundaries), [datasets](../datasets/datasets.spec.md) (dataset split exchange), [web](../web/web.spec.md) (WebUI and generated client), [docs](../docs/docs.spec.md) (documentation site).

## Scope and responsibilities

- `server/` is the Rust backend (REQ-055). It implements the HTTP contract, live-versus-declared operation separation, scoped access enforcement, redacted error handling, and review-workflow backend boundary for this project.
- This document is the normative REST standard for the server: routes, availability, methods, parameters, request and response payload shapes, status codes, security, and errors. Payload schemas are defined once in [Data model (typed DTO schemas)](#data-model-typed-dto-schemas) and referenced by name everywhere else; do not duplicate them in other docs, web code, or a hand-maintained contract file.
- The server's typed DTOs and handler declarations are annotated through `utoipa` to generate the OpenAPI 3.1 document automatically for all eight operations. In the current scaffold phase, exactly two operations are live (`getHealth`, `getOpenApiDocument`) and the other six operations exist as typed Rust declarations only: they are not mounted in the Axum router and are not served live in the scaffold. OpenAPI JSON is generated from typed Rust declarations, never hand-maintained. Controlled promotion of the six scoped operations to live is defined by REQ-063 and MUST NOT occur before its M4 gate; the availability-only promotion changes availability and contract version metadata only, never the DTO schemas, while the earlier pre-promotion protocol-delta version adds the optional `ErrorResponse.error.diagnostic` (`ErrorDiagnostic`) together with the versioned future DTO delta defined under [Future pre-promotion DTO delta (protocol-delta contract version)](#future-pre-promotion-dto-delta-protocol-delta-contract-version), and keeps current scaffold behavior and schema unchanged until implemented.
- OpenAPI generation is fresh on every HTTP request to `GET /api/v1/openapi.json` and on every `cargo run --quiet --bin export-openapi` invocation, produced in memory or on standard output only. No OpenAPI document is cached on disk or committed; no versioned JSON or YAML OpenAPI file exists.
- OpenAPI export: `cargo run --quiet --bin export-openapi` writes the freshly generated OpenAPI 3.1 JSON document to standard output, with no other standard output, including per-operation `x-availability` metadata with value `live` or `contract-only` for all eight operations, and exits without starting the server.
- `GET /api/v1/openapi.json` returns a freshly generated canonical OpenAPI 3.1 document unchanged, identical to the export output for the same build. Web contract types are generated from the JSON emitted by the export binary, as owned by the [web owner](../web/web.spec.md); the server does not own hand-written web types.
- Runtime CLI: the server binary requires a `--bind` flag whose value names a loopback address and port, and accepts an optional `--web-dir` flag naming a directory of built static WebUI assets for same-origin hosting. See [Server CLI](#server-cli) and [Optional same-origin WebUI static serving](#optional-same-origin-webui-static-serving).
- The server owns neither detection, risk, or evidence computation nor model inference; those boundaries remain with [core](../core/core.spec.md) and [model](../model/model.spec.md).
- An optional convenience deployment mode may serve built static WebUI assets from the `--web-dir` path, for example `web/dist`, same-origin; see [Optional same-origin WebUI static serving](#optional-same-origin-webui-static-serving).

## Requirements (extracted)

**REQ-040 — Review workflow and feedback.** Reviewers MUST receive a queue ordered by calibrated priority within capacity, with coverage caveats, alternative explanations, and evidence context. Reviewers MUST record dispositions from the label ontology with rationale. Feedback MUST be authorized, versioned, and adjudicated before use; single cases MUST NOT trigger immediate online model updates. Review actions and access MUST be audited.
*Acceptance:* dispositions are recorded with rationale and reviewer identity in the audit trail; no automatic consequence follows a score; model artifacts do not change from one unreviewed or single case.

**REQ-058 — Server-first HTTP contract and live versus declared operations.** The backend HTTP contract MUST be normative in `server/server.spec.md` and defined by the single OpenAPI 3.1 document generated automatically from typed Rust Axum DTO and handler declarations via `utoipa`; together they are the sole authority for HTTP paths, methods, parameters, request and response schemas, status codes, and API versioning, and no other document, client type, or implementation may define or extend the HTTP surface independently. Contract payloads MUST use UTF-8 JSON with snake_case field names, opaque string identifiers, SHA-256 content hashes, and base64-encoded raw file bytes; run modes MUST use `exhaustive` and `candidate`, and labels MUST use the REQ-027 ontology exactly. The OpenAPI document MUST be generated fresh per HTTP request and per CLI invocation in memory and standard output only, with no cached, on-disk, committed, or versioned JSON or YAML document, and MUST explicitly distinguish live operations from declared contract-only operations. In the current scaffold phase, only `GET /api/v1/health`, returning a JSON object whose only field is `status` with value `ok`, and `GET /api/v1/openapi.json`, returning the freshly generated canonical OpenAPI 3.1 document, are live. Run submission, run status and results, evidence retrieval, and review disposition MUST be declared as contract-only asynchronous operations with their request, response, and async status semantics specified through typed Rust declarations only (not mounted in the Axum router), and MUST NOT be served or presented as available unless and until they are promoted to live under REQ-063 through explicit M4 promotion approval and an availability-only contract version update at the M4 gate; no promotion is currently in effect. An operation not declared in the contract MUST NOT be served.
*Acceptance:* in the current scaffold phase, the server serves exactly the two live operations with their documented bodies; `GET /api/v1/openapi.json` returns the freshly generated canonical OpenAPI 3.1 document unchanged and equal to the JSON emitted by `cargo run --quiet --bin export-openapi`; every operation that remains contract-only is marked non-live with `x-availability` value `contract-only` and specifies async request, response, and status schemas without being mounted or served; payloads follow snake_case, opaque identifiers, base64 raw files, SHA-256 hashes, exact mode values, and exact label values; no undeclared route responds successfully. After promotion under REQ-063, the two existing live operations remain unchanged and live, and the six scoped operations are served with `x-availability` value `live` and the same declared schemas and behavior.

**REQ-063 — Controlled promotion of the six scoped operations to live.** The six scoped operations (`createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview`) MUST be promoted from contract-only to live only through the controlled availability-only contract version update at the M4 gate after M3-J1 freeze, explicit promotion approval, satisfaction of the server-side prerequisites in this requirement, and conformance. Before availability changes, a separate pre-promotion protocol-delta contract version defined by this specification MUST be implemented while availability remains two live and six contract-only, adding limits, error statuses and codes, redacted internal-error diagnostics (`ErrorDiagnostic`), the trusted role/scope auth matrix, local persistence, queue recovery, audit, evidence mapping, and review-correctness rules without changing paths, methods, parameters, or live operation bodies; the pre-promotion protocol-delta contract version includes diagnostics and the typed future DTO delta enumerated under Future pre-promotion DTO delta, while current scaffold behavior and generated schema remain unchanged until implemented. The availability-only promotion MUST retain `GET /api/v1/health` and `GET /api/v1/openapi.json` unchanged and live, and MUST change only operation availability and contract version metadata; no path, method, parameter, DTO schema, enum, status code, error envelope, or security scheme may change at that step. Promotion is not currently in effect and the current scaffold MUST remain two live operations and six contract-only declarations. Once promoted, the six operations MUST execute with durable local server-side persistence, bounded one-worker asynchronous execution and failure semantics, trusted server-side access and scope enforcement, audit trail and human-review behavior, and contract evidence defined in this specification. The server calls the project's native Rust core library boundary and may use in-process PyO3 model calls only after A delivers them; it MUST NOT introduce or depend on a separate Python model HTTP, RPC, file, pipe, IPC, JSONL, or SDK service.
*Acceptance:* before promotion, the pre-delta scaffold evidence of exactly two live and six contract-only operations remains valid and separately retained with unchanged `ErrorResponse` fields and generated schema and no emitted diagnostic; the later pre-promotion protocol-delta change set defined by this specification is implemented and verified while the future DTO delta enumerated under Future pre-promotion DTO delta—diagnostics plus optional risk/bands, typed exclusion owners, exact-file evidence provenance without chunk IDs, positive-integer strengths, and replay artifact/context provenance—is added without altering the retained current scaffold schema, with the six routes still unmounted and live operation bodies unchanged; availability promotion is backed by recorded explicit M4 promotion approval, completed M3-J1 prerequisites, verified protocol delta, and recorded server choices with no unresolved default; after promotion all eight operations are live with the two existing GET operations unchanged, the generated OpenAPI export and live endpoint match, schemas and behavior are identical to the pre-promotion delta except availability and contract version metadata, all six operations satisfy their declared success and error behavior including limits, `409` duplicate/pending, `413`, `422`, `429`, scoped access, local persistence/restart, failure, diagnostic allowlists/correlation, audit, evidence mapping, and review correctness, and no undeclared route responds successfully; scaffold evidence remains separately retained, M4 promotion approval, M5 UI approval, and numerical outcomes remain pending until evidenced, and M6 two-run demo evidence is not substituted for the full release gate.

## REST standard

- API base path is `/api/v1`; all paths are same-origin relative paths. No hardcoded cross-origin base URL, alternate transport, or IPC is part of the HTTP contract.
- Request and response bodies are UTF-8 JSON with `Content-Type` value `application/json`. Field names are `snake_case`.
- Identifiers are opaque strings as defined by `Id`, and must be non-empty. Content and excerpt hashes use the `Sha256` domain. Raw uploaded file bytes are base64-encoded in `content_base64` in requests; response bodies never echo submission or shared-source raw bytes except verified, authorized `excerpt_base64` in `PairDetail` evidence spans.
- All enum values are closed and exact: modes are `exhaustive` and `candidate`; pair statuses are `evaluated`, `partial`, and `not_evaluated`; dispositions use the REQ-027 ontology exactly: `copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, `uncertain`; run states are `accepted`, `running`, `completed`, `failed`.
- Domain objects are closed: unknown extra properties are rejected. Only `OpenApiDocument` and `ScalarMap` are intentionally open maps as defined below.
- Error responses use the single `ErrorResponse` envelope defined below and never include raw tokens, SQL, exception text, or file paths. Internal failures expose only allowlisted typed diagnostics as defined under [Internal error diagnostics, correlation, and error/status mapping](#internal-error-diagnostics-correlation-and-errorstatus-mapping), which belong to the future pre-promotion protocol-delta contract version together with the other future DTO delta changes and leave the current scaffold responses and DTO fields unchanged until implemented.
- OpenAPI human text (REQ-061): all human-readable OpenAPI metadata and API reference text produced by the server, including `info.title`, `info.description`, operation `summary` and `description`, and parameter, tag, response, and schema descriptions, MUST be written in Simplified Chinese in the utoipa annotations and generated OpenAPI 3.1 document, and in any server-served API reference text derived from them. Internal project documentation, specs, task trackers, and code comments remain English. The wire contract is unchanged: paths, methods, operationIds, parameter names, JSON field names, enum values, status codes, and schema structure stay as specified; only human-readable title, summary, description, and reference text is localized.
- No operation, parameter, response schema, or status code may be defined or extended outside this specification and the typed Rust DTO and handler declarations that generate the OpenAPI 3.1 document.

## Live versus declared operations

The OpenAPI 3.1 artifact marks every operation with `x-availability` metadata whose value is either `live` or `contract-only`.

- In the current scaffold phase, live operations are exactly `GET /api/v1/health` and `GET /api/v1/openapi.json`. They are unauthenticated and are the only operations the server dispatches as live. After an approved REQ-063 promotion at the M4 gate, these two operations MUST remain live and unauthenticated, and the six scoped operations become live; no other operation may become live.
- In the current scaffold phase, all other six operations are declared contract-only asynchronous operations using typed Rust declarations only (not mounted in the Axum router). They MUST NOT be served, simulated, invoked as live, or presented as available unless and until the REQ-063 prerequisites and M4 gate are satisfied and the specification and contract version are explicitly updated. No promotion is currently in effect.
- A request for an operation that remains contract-only in the current build or for any undeclared route MUST NOT return a successful response. Locally, such requests return `404 Not Found`; wrong-method requests on a live path return `405 Method Not Allowed`; when a body is returned it uses the redacted `ErrorResponse` envelope. These refusal statuses do not create or imply additional API operations.

| Operation ID | Purpose | Method and path | Availability | Security | Inputs | Success response | Other declared statuses |
|---|---|---|---|---|---|---|---|
| `getHealth` | Report service health. | `GET /api/v1/health` | live | none | none | `200` `HealthResponse` | none |
| `getOpenApiDocument` | Return the freshly generated canonical OpenAPI 3.1 document. | `GET /api/v1/openapi.json` | live | none | none | `200` `OpenApiDocument` freshly generated in memory | none |
| `createRun` | Accept a comparison run for asynchronous validation and processing. | `POST /api/v1/runs` | contract-only, async | `bearerAuth` | request body `RunCreateRequest` | `202` `RunAccepted` with `Location` header | `400`, `401`, `403`, `409`, `413`, `422`, `429`, `500` |
| `getRun` | Get asynchronous run state and artifact metadata. | `GET /api/v1/runs/{run_id}` | contract-only | `bearerAuth` | path `run_id` | `200` `RunDetail` | `401`, `403`, `404`, `500` |
| `getRunCoverage` | Get the run coverage ledger. | `GET /api/v1/runs/{run_id}/coverage` | contract-only | `bearerAuth` | path `run_id` | `200` `CoverageLedger` | `401`, `403`, `404`, `409`, `500` |
| `listRunPairs` | List pairs and the reviewer queue for a run. | `GET /api/v1/runs/{run_id}/pairs` | contract-only | `bearerAuth` | path `run_id`; query `view`, `status`, `submission_id`, `cursor`, `limit` | `200` `PairPage` | `400`, `401`, `403`, `404`, `409`, `500` |
| `getRunPair` | Get pair detail with verified, authorized evidence. | `GET /api/v1/runs/{run_id}/pairs/{pair_id}` | contract-only | `bearerAuth` | path `run_id`, `pair_id` | `200` `PairDetail` | `401`, `403`, `404`, `409`, `500` |
| `createPairReview` | Record a human pair review disposition. | `POST /api/v1/runs/{run_id}/pairs/{pair_id}/reviews` | contract-only | `bearerAuth` | path `run_id`, `pair_id`; request body `PairReviewRequest` | `201` `PairReview` | `400`, `401`, `403`, `404`, `409`, `422`, `500` |

The `Availability` column and every `x-availability` value above state the current scaffold phase. Status codes `409` on pending reads/reviews, `413`, and `429` on `createRun`, the role/limit/error details in [Pre-promotion protocol delta](#pre-promotion-protocol-delta), and the optional `ErrorDiagnostic` object with its allowlists, correlation, and error/status mapping, together with the future DTO delta defined under Future pre-promotion DTO delta, belong to the next pre-promotion contract version and are declared here without mounting or changing current runtime behavior or the current scaffold schema. Before availability promotion, that protocol-delta contract version is implemented and verified while availability remains two live and six contract-only. Under an approved REQ-063 availability-only promotion at the M4 gate, the six scoped operations then change from `contract-only` to `live` with identical methods, paths, inputs, outputs, success statuses, error statuses, and security requirements; the two existing live operations remain live and unchanged. No other route, schema, or component is added or altered by promotion beyond operation availability and contract version metadata.

### Shared route parameters

| Name | Location and presence | Value domain | Rules |
|---|---|---|---|
| `run_id` | path, required | `Id` | Opaque run identifier. |
| `pair_id` | path, required | `Id` | Opaque deterministic identifier derived from comparison scope and unordered submission IDs. |
| `view` | query, optional | `View` | Default value `all`. Value `review_queue` lists evaluated and partial pairs ordered by calibrated review priority with `pair_id` tie-break, excludes `not_evaluated` and fully explained pairs, and carries coverage caveats. |
| `status` | query, optional | `PairStatus` | Filter by pair status. A `status` value of `not_evaluated` is the authorized enumeration path for missing coverage. |
| `submission_id` | query, optional | `Id` | Filter to pairs containing this submission on either side; does not change pair identity, ordering, or left and right labels. |
| `cursor` | query, optional | `Id` | Opaque cursor returned as `next_cursor` by the previous page for the same `run_id`, `view`, `status`, `submission_id`, and ordering policy. Malformed, unknown, tampered, or mismatched cursors return `400` `invalid_cursor`; cursors never encode content and never grant access. |
| `limit` | query, optional | integer from 1 through 200 inclusive | Default value `50`. In the review queue view this is the reviewer capacity. |

Parameter alias names map to wire fields as follows: `RunId` is the alias for path field `run_id`, `PairId` is the alias for path field `pair_id`, `View` is the alias for query field `view`, `PairStatus` is the alias for query field `status`, `SubmissionIdFilter` is the alias for query field `submission_id`, `Cursor` is the alias for query field `cursor`, and `Limit` is the alias for query field `limit`.

Cursor binding and paging: `next_cursor` is non-null only when another page exists in the same ordered result set and null on the final page. A cursor binds to `run_id`, the effective `view`, `status`, `submission_id`, ordering policy, and contract version; changing any bound query value or using a cursor from another run returns `400` `invalid_cursor`. `limit` may vary between pages without changing ordering, pair identity, or left/right labels. Authorization is re-evaluated on every page request; a cursor is not a credential and contains no content, excerpt, hash, offset, or token.

### Async semantics for declared run operations

- `createRun` accepts a manifest and submissions and returns `202 Accepted` with `RunAccepted` whose `status` is `accepted` and a canonical `Location` header. Validation occurs before scoring; request-level failures use `400` `malformed_request` or `422` `validation_failed`/`run_limits_exceeded`; manifest declarations of cohort scope, cross-cohort comparison, permitted collaboration, and shared-source registry entries are checked against trusted server-side membership and approval records; per-file defects are isolated in the redacted run exclusion ledger rather than failing the request.
- `getRun` reports asynchronous lifecycle state via `state`, whose value is one of `accepted`, `running`, `completed`, or `failed`. Pending runs in `accepted` or `running` state report `coverage` as null rather than fabricated counts; `completed` reports a `CoverageLedger`; `failed` may report null or partial coverage and may carry `failure` using the redacted `ErrorResponse`. `RunDetail.manifest` is a response-only `ManifestSummary` containing no shared-source files or content bytes, and `exclusions` is the redacted `ExclusionLedger` containing only identifiers, safe paths, reasons, and redacted codes; no content, excerpts, hashes, offsets, or raw bytes.
- Coverage, pair, and review operations are accessed only within the run's authorized scope after the run exists in the backend. They are contract-only declarations in the current scaffold and are not served live until promoted under REQ-063 after its prerequisites and M4 gate.

## Status codes and error model

| Status | Meaning | Where declared |
|---|---|---|
| `200` | Successful live response or successful scoped read | All GET operations |
| `201` | Review recorded in the audit trail | `createPairReview` |
| `202` | Run accepted for asynchronous processing, with `Location` header | `createRun` |
| `400` | Malformed JSON or invalid request syntax (`malformed_request`), or a malformed, unknown, tampered, or mismatched `cursor` (`invalid_cursor`) | `createRun`, `listRunPairs`, `createPairReview` |
| `401` | Missing, unrecognized, revoked, or invalid Bearer token (`unauthenticated`); includes `WWW-Authenticate` header | All six scoped operations |
| `403` | Token role lacks the operation permission (`insufficient_role`), or on `createRun` the token's authorized scope does not cover the manifest's declared cohort, assignment, or comparison scope, including cross-cohort comparison lacking trusted cross-cohort approval (`scope_denied`); denial is audited. Path-resource lookups outside the caller's authorized scope use concealed `404` instead | `createRun` for `scope_denied`; role denial applies to all six scoped operations |
| `404` | Run, pair, or evidence absent or outside the caller's authorized cohort/comparison scope, using the same `not_found` response in both cases to conceal existence; audited when a denial is recognized; also transport-level refusal for unserved routes | Run, coverage, pair, and review operations |
| `409` | A run with the manifest `run_id` already exists (`duplicate_run_id`), or coverage, pair list, pair detail, or review is requested while the run is still `accepted` or `running` (`run_not_ready`) | `createRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview` |
| `413` | HTTP request body exceeds the 64 MiB server request limit (`request_too_large`); rejected before parsing or acceptance, with no truncation | `createRun` |
| `422` | Request-level validation failure within the token's authorized scope: missing or inconsistent scope, duplicate submission IDs, reference to a submission, membership, collaboration, or shared-source registry entry not backed by trusted records, missing required version, invalid disposition or evidence reference (`validation_failed`), or exceeding 500 submissions or 32 MiB total decoded bytes including shared sources (`run_limits_exceeded`); `createPairReview` uses `definition_version_mismatch` when the version is not active; refused before scoring and audited when authorization-related; per-file defects belong in the redacted exclusion ledger instead | `createRun`, `createPairReview` |
| `429` | Run queue has one worker and eight waiting jobs at capacity (`queue_saturated`); rejected before acceptance and audited | `createRun` |
| `500` | Unexpected server failure or failed core-output invariant validation (`internal_error` or `core_output_invalid`); the message is redacted and, in the future pre-promotion protocol-delta version, the error carries the required allowlisted `diagnostic` object; the current scaffold emits no `diagnostic` | All six scoped operations |

In the current scaffold phase, the statuses declared for the six scoped operations are contract-only metadata because those operations are not dispatched; they become enforced live responses only after the pre-promotion protocol-delta version is implemented while availability remains two live and six contract-only and an explicit REQ-063 availability promotion occurs at the M4 gate. The typed `ErrorDiagnostic` object and its allowlists, correlation, and error/status mapping, together with the future DTO delta defined under Future pre-promotion DTO delta, are defined for that pre-promotion protocol-delta version and are not part of the current scaffold runtime or generated schema until implemented. The `401`, `403`, `500`, and `404` refusal behavior for unserved scaffold routes remains as stated in [Live versus declared operations](#live-versus-declared-operations). The exact `409`, `413`, `422`, `429`, and `500` cases and their ordering are fixed in [Pre-promotion protocol delta](#pre-promotion-protocol-delta).

`ErrorResponse` is the sole error envelope defined below. Its `error.code` and each field-error `code` are `Code` values: snake_case identifiers that begin with a lowercase letter and continue with lowercase letters, digits, or underscores. `error.message` is redacted and at most 512 characters. `request_id` is a non-empty opaque server-assigned correlation identifier: it equals the `error.request_id` of that request's error response, the `request_id` recorded in the request's audit records when the request is audited, and, for a persisted run failure, the stored failure's `error.request_id`; it is generated for every request including `401`, `403`, `404`, and `500`, never derived from submitted content or credentials, and never contains a raw token. Optional `field_errors` entries contain `field`, `code`, and optional redacted `message` of at most 256 characters. Error messages, field errors, and `diagnostic` fields MUST NOT contain raw tokens, SQL, exception text, or file paths. Only `createRun` returns audited `403` `scope_denied` for a declared scope not covered by the token's trusted scope; path-resource lookups that are absent or outside the caller's authorized cohort/comparison scope return the identical concealed `404` `not_found` response (audited when a denial is recognized). Response bodies other than `PairDetail`, including errors, coverage, pair lists, run detail, and manifests, never include `excerpt_base64` or raw content bytes.

## Scoped access and audit

- The two public operations (`getHealth`, `getOpenApiDocument`) require no token in the current scaffold and remain unauthenticated after any REQ-063 promotion. All six scoped run, coverage, pair, evidence, and review operations require a scoped opaque Bearer token (`bearerAuth`, HTTP bearer), whether contract-only in the scaffold or live after promotion.
- Every request on one of the six scoped operations is authorized against the run's authorized cohort and comparison scope once the operation is live, and its declared authorization behavior applies before promotion. The server enforces the scoped access, audit, redaction, and no-external-leakage obligations of [architecture.spec.md](../architecture.spec.md) (REQ-040, REQ-046, REQ-047, REQ-048, REQ-049) at the HTTP boundary: denial and cross-cohort refusal are audited; access to evidence and review actions is audited; API payloads expose only opaque identifiers; reviewer identity comes from the authenticated Bearer token, not from a client-supplied field; content is never written to logs, telemetry, or error messages by default and is not sent to third-party services without explicit authorization.
- **Trusted authorization, membership, and approval lookup.** Scope authorization is resolved server-side from trusted records, never from request data. Token principal, cohort membership, comparison-scope approval including cross-cohort approval, permitted-collaboration membership, shared-source registry approval, and reviewer role and permissions are looked up from trusted server-side stores. Request fields such as `ComparisonScope.cross_cohort_authorized`, manifest `shared_sources`, `permitted_collaboration`, query parameters, or review bodies are declarations only and never authority; setting a flag does not grant access. On `createRun`, a declared cohort, assignment, or comparison scope (including cross-cohort comparison without trusted cross-cohort approval) outside the token's trusted scope returns audited `403` `scope_denied`; declarations not backed by trusted membership, collaboration, or shared-source records within the authorized scope return audited `422` `validation_failed` before scoring. On scoped read and review operations, wrong role returns audited `403` `insufficient_role`, while a run, pair, or evidence absent or outside the caller's trusted cohort/comparison scope returns the identical concealed `404` `not_found` without revealing existence; a recognized out-of-scope denial is audited with the same response.
- **Evidence excerpt authorization and verification.** `excerpt_base64` appears only in `getRunPair` `PairDetail` evidence spans (`VerifiedEvidenceSpan`). Before returning it, the server authorizes access to that run, pair, and evidence and verifies that the decoded excerpt bytes match the immutable raw bytes in the half-open byte range beginning at `start_byte` and ending at `end_byte` for `content_sha256`, that their byte length equals `excerpt_length`, and that their SHA-256 equals `excerpt_sha256`; mismatched or unauthorized excerpts are never emitted. `excerpt_base64` is absent from pair list items, run, coverage, manifest, and exclusion responses, errors, logs, and telemetry.
- Reviewer actions are advisory. No API operation attaches an automatic sanction, grade change, or disciplinary record to a score, and a single review does not trigger an immediate online model update.

## Review workflow contract (REQ-040)

- Review queue: `listRunPairs` with query `view` set to `review_queue` returns evaluated and partial pairs ordered by calibrated review priority with deterministic `pair_id` tie-break; `limit` acts as reviewer capacity; `PairPage.coverage_caveats` is present on every page; fully explained and `not_evaluated` pairs are excluded from the queue. Pair list items omit evidence, reviews, and `excerpt_base64`; `getRunPair` returns `PairDetail` with verified, authorized evidence spans carrying `excerpt_base64` only there, alternative explanations, and recorded review history. Fully explained pairs carry no copying-positive risk or band; the current scaffold DTO represents them with the `fully_explained` `RiskAssessment` variant and band `explained`, while the future pre-promotion DTO delta permits `calibrated_risk` null and an optional/null band as defined below.
- Review disposition: `createPairReview` accepts `PairReviewRequest` containing `disposition` from the REQ-027 ontology, non-empty `rationale` up to 4000 characters, unique `supporting_evidence_ids`, and `definition_version`. The server validates that the disposition is from the ontology, that `definition_version` equals the active label-definition version in the trusted store, and that referenced evidence belongs to the pair and run; invalid disposition or evidence references yield `422` `validation_failed`, and an inactive `definition_version` yields `422` `definition_version_mismatch`. The response `PairReview` has `reviewer_id` derived from the Bearer token, `reviewed_at`, and `advisory_only` value `true`, and is recorded in the audit trail; success is `201`. Feedback is authorized and versioned, requires adjudication before use, and no single unreviewed or single review changes model artifacts.
- Both review operations remain contract-only in the current scaffold and become live only through approved REQ-063 promotion at the M4 gate; their live behavior must satisfy this contract with the pre-promotion DTO delta schema in effect and no schema change at promotion.

## Controlled six-operation promotion (REQ-063)

Promotion is not currently in effect. This section defines the gated obligations for promoting `createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview` from contract-only to live. In the current scaffold, the server MUST continue to serve only `GET /api/v1/health` and `GET /api/v1/openapi.json`, MUST NOT mount or dispatch the six operations, and MUST keep its DTO definitions and generated schema unchanged.

Early isolated infrastructure is permitted subject to the M0 recorded design choices that apply to it, consistent with early independent Rust unit work in [architecture.spec.md](../architecture.spec.md) (REQ-062). Model-independent Rust units under `server/` MAY be developed and verified in isolation before the M0–M3 readiness tasks and M3-J1 freeze, limited to trusted local auth/token-digest infrastructure (with `sha2`), the offline local `server token provision` and `server token revoke` CLI subcommands with no HTTP or server startup, limits and error-precedence validation helpers, bounded queue state and recovery logic under the external caller precondition of exclusive single-instance scheduler ownership (no additional coordination file), and real local SQLite transactions and append-only audit units (via bundled `rusqlite`). This permission is strictly isolated: it MUST NOT mount any route, start or change the HTTP service runtime or runtime configuration, change the existing `--bind`/`--web-dir` server CLI behavior or add any other CLI change beyond the offline token subcommands, run an experiment or integrated run, invoke model code, emit or fabricate model output, change any existing handler behavior, or alter public DTOs or the generated OpenAPI schema (including adding `ErrorDiagnostic` or future DTO delta fields to the current scaffold schema). Early isolated work is NOT completion of the pre-promotion protocol-delta change set, NOT protocol-delta conformance, and NOT premature M4 evidence; the two-live/six-contract-only scaffold, its retained scaffold evidence, the six unmounted routes, and all protocol-delta, conformance, freeze, and M4 gate preconditions below remain unchanged and required.

In a separate future pre-promotion protocol-delta change set defined by this specification, the service, repository, diagnostics, and contract are implemented while availability remains two live and six contract-only and the six routes remain unmounted; its schema change is the future DTO delta defined under Future pre-promotion DTO delta (diagnostics plus optional risk/bands, typed exclusion owners, exact-file evidence provenance without chunk IDs, positive-integer strengths, and replay artifact/context provenance), applied only in that version while the current scaffold schema remains unchanged. Until the M4 gate and explicit promotion approval occur, no scoped operation may be served live.

### Version sequencing and approval timing

- Two ordered contract steps are required, with no overlapping availability change. First, a **pre-promotion protocol-delta contract version** is defined in this specification and implemented while availability remains two live and six contract-only: it records the limits, error statuses and codes, redacted internal-error diagnostics, authentication role matrix, trusted local provisioning, local persistence, queue recovery, audit, evidence mapping, and review-correctness rules below without changing paths, methods, parameters, live operation bodies, or the retained current scaffold schema; its schema changes are the optional `ErrorDiagnostic` object referenced by `ErrorResponse.error.diagnostic` plus the future DTO delta defined under Future pre-promotion DTO delta; none of these delta fields are emitted or present in the current scaffold build. Second, an **availability-only promotion contract version** at the M4 gate changes the six scoped operations from `contract-only` to `live` and updates contract version metadata, retaining both existing live operations and the pre-promotion delta behavior unchanged. A build MUST NOT combine the protocol delta and availability promotion into one unverified step or present a mixed state where some scoped operations are live and others remain contract-only.
- The current scaffold evidence remains valid and separately retained; the protocol delta is specified now but is not implemented in the running scaffold, changes no current runtime behavior or generated schema, and MUST NOT be mounted before its own implementation and conformance checks pass.
- M0 records scope and protocol decisions; this specification is authoritative and no multi-party or owner confirmation gate is required. No mock model, substitute evaluator, or fabricated scores are permitted. M1 is independent same-assignment/cohort smoke only, not an integrated pilot; M2 integrated pilot uses PyO3 in process only after A delivers the corresponding actual Python function through the same typed API, with no SDK, IO/IPC, or JSONL bridge; M2 locks the grouped formal split before fitting; M3-J1 freezes pipeline and protocol, independent of completed evaluation. Only after that freeze may B run the independent test evaluation; the evaluation report is drafted at M4 and final at M5, and MUST NOT tune on test data. M4 promotion requires M3-J1 completion, the implemented and verified pre-promotion protocol delta, explicit promotion approval, and conformance. M5 UI entry requires the M4 promotion gate and explicit UI approval only; exit from M5 requires the final evaluation report and rehearsal, with the draft guide before rehearsal and publication after. M6 is a repeatable two-run local demo and not a production deployment. M4 promotion approval, M5 UI approval, and numerical outcomes remain pending until evidenced.
- The promoted server calls the project's native Rust core library boundary for computation and replay. It MUST NOT depend on or introduce a separate Python model HTTP, RPC, file, pipe, IPC, JSONL, or SDK transport; Python model code may be invoked only through the defined in-process PyO3 boundary after A delivers it.
- This specification fixes the server choices below; any remaining unstated choice remains unresolved and MUST NOT be silently defaulted into implementation.

### Input limits, error precedence, and authentication role matrix

- Hard per-run limits: at most 500 submissions; at most 1 MiB decoded bytes per file; at most 32 MiB total decoded bytes including shared-source files; at most 64 MiB for the HTTP request body. Limits are exact bounds, never silently truncated, and are enforced before acceptance or per file as stated.
- Precedence and failure cases: the following deterministic stage order resolves simultaneous failures on the six future scoped operations (`createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview`) once they are implemented under the pre-promotion protocol-delta version and promoted. It changes nothing in the current two-live/six-contract-only scaffold, which dispatches none of the six and emits no `diagnostic`. Stages are evaluated in order; a matched failure at an earlier stage wins, and only stages applicable to the operation and request are evaluated:
  1. **Hard request-body cap:** an HTTP body over 64 MiB returns `413` `request_too_large` before JSON parsing, authentication, role, syntax, scope, validation, or acceptance, with no truncation. `413` keeps its existing declared status mapping; no scaffold behavior changes.
  2. **Authentication and role:** missing, unrecognized, revoked, or invalid Bearer tokens return `401` `unauthenticated` with `WWW-Authenticate`, and the authentication failure is audited with `request_id` and `principal_id` null or the resolved principal; otherwise a valid token whose role lacks the operation permission returns audited `403` `insufficient_role`. This stage precedes syntax, cursor, resource, readiness, and validation checks.
  3. **Syntax and cursor binding:** malformed JSON or request syntax returns `400` `malformed_request`; a malformed, unknown, tampered, or mismatched `listRunPairs` cursor returns `400` `invalid_cursor`. Cursor validation is a local syntax/binding check against path/query values, effective filters, ordering policy, and contract version only; it never resolves another run, never grants access, and never precedes authentication and role. A cursor that passes this stage does not skip the later run existence and scope check, which is re-evaluated on every page request and returns concealed `404` when the run is absent or out of scope.
  4. **Concealed resource and scope:** on `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview`, a run absent or outside the caller's authorized cohort/comparison scope returns the identical concealed `404` `not_found` (audited when a denial is recognized). On `createRun`, a declared cohort, assignment, or comparison scope outside the token's trusted scope, including cross-cohort comparison lacking trusted cross-cohort approval, returns audited `403` `scope_denied`; this is the only `403` `scope_denied` case and it precedes validation (`422`), duplicate (`409`), and capacity (`429`) checks. Pair or evidence path resources are checked here only when committed pair results exist; an unready run passes the run-level check into the readiness stage, so pending pair and review requests return `409` rather than performing a pair lookup that does not exist.
  5. **Readiness:** while a run is `accepted` or `running`, or `failed` with no committed pair/coverage result snapshot, `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview` return `409` `run_not_ready`; `getRun` has no readiness failure and returns `200` `RunDetail` with null coverage while pending. Once a run has ready committed results, an absent or out-of-scope pair or evidence yields concealed `404` `not_found` before business validation. `createPairReview` never records a review without ready pair results.
  6. **Business validation:** within an authorized scope, before scoring or persistence: `createRun` returns `422` `run_limits_exceeded` when more than 500 submissions or more than 32 MiB total decoded bytes including shared sources are exceeded (checked before semantic validation when both apply), otherwise `422` `validation_failed` for missing or inconsistent scope, duplicate submission IDs, references or declarations not backed by trusted membership, collaboration, or shared-source records, missing required version, or another request-level validation failure; a file over 1 MiB decoded or with invalid or unsupported content remains isolated per file in the redacted `ExclusionLedger` and is not a request-level failure. `createPairReview` returns `422` `validation_failed` for a disposition outside the active ontology, rationale outside 1 through 4000 characters, or non-unique or unknown in-pair `supporting_evidence_ids`, and `422` `definition_version_mismatch` when `definition_version` is not the active version; field and evidence validation precedes the `definition_version` check when both fail. `422` responses omit `diagnostic` and may carry optional `field_errors`; authorization-related `422` validation is audited.
  7. **Duplicate, then capacity:** after validation passes on `createRun`, a duplicate manifest `run_id` returns `409` `duplicate_run_id` before queue acceptance; only when the `run_id` is not a duplicate does a full one-worker/eight-waiting-job queue return audited `429` `queue_saturated` without creating a run record. A duplicate `run_id` therefore wins over a full queue.
- Audit and internal-failure reconciliation: audited outcomes are exactly those in the error/status mapping (authentication failures, `403` denials, concealed `404` when a denial is recognized, authorization-related `422`, `429`, and `500` failures); `400`, `409`, `413`, and non-authorization-related `422` omit `diagnostic` and are not audited as denials, and no `4xx` carries `diagnostic`. Internal failures are not competing user errors: if an internal failure occurs before a matched failure is determined, or prevents completing or recording a stage (for example storage unavailability during authentication or token lookup, audit transaction failure for a denial, or acceptance/queue transaction failure), the server returns the mapped `500` `internal_error` with its required allowlisted `diagnostic` and leaves state unchanged rather than fabricating a `4xx` or a `202`; an earlier matched failure already determined is returned as is. No rejected request is partially accepted or truncated, and `202` is returned only after the acceptance transaction commits. Asynchronous failures after acceptance (including `core_output_invalid`, native execution failure, and interrupted-running recovery) do not compete with request precedence: the `202` already stands and the run transitions to `failed` with the persisted redacted `ErrorResponse` and diagnostic mapping.
- A file over 1 MiB decoded, invalid content, or unsupported media is isolated per file in the redacted `ExclusionLedger` (for example `reason` `other` with redacted code `file_too_large`), not returned as a request-level failure; pairs affected solely by excluded content remain honestly `not_evaluated` or `partial` with no fabricated evidence, and the run continues. Exceeding the aggregate decoded limit or submission count rejects the entire request before acceptance.
- Pending and failed results: while a run is `accepted` or `running`, `getRun` returns `200` `RunDetail` with `coverage` null, while `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview` return `409` with `run_not_ready`; a `failed` run with no committed pair/coverage artifacts returns the same `409` for those result operations, and if a valid earlier atomic result snapshot exists it may be read as stored. `createPairReview` never records a review for a run without ready pair results.
- Authentication role matrix, resolved from the trusted local token store. Tokens are opaque, externally generated, high-entropy locally provisioned Bearer tokens: a token is 32 externally generated random bytes represented as exactly 64 lowercase hexadecimal ASCII characters, and only the non-reversible SHA-256 digest computed over the exact 64-character ASCII token string is stored, together with an opaque `principal_id`, closed role set (`run_submitter`, `reviewer`), explicit authorized scope tuples, and active/revoked state. Provisioning and revocation are out-of-band and local-only through the offline `server token provision` and `server token revoke` CLI subcommands on the existing binary with no HTTP serving; input comes from the explicit `<input-file|->` argument (`-` for standard input, otherwise an ordinary operator-managed file with no server-enforced permission restrictions), never from argv, environment, or logs; plaintext tokens never appear in argv, environment, logs, or the database; no token issuance API exists and no token is persisted in browser storage. Exact CLI syntax, input fields, scope-tuple representation, and exit outcomes are defined in the offline token CLI section below:

| Operation | Required token and role | Required scope and additional rules |
|---|---|---|
| `getHealth`, `getOpenApiDocument` | No token; no role | Public live operations, unchanged in both scaffold and promoted states. |
| `createRun` | Bearer token with `run_submitter` role | Declared cohort, assignment, and comparison scope must be within the token's trusted scope; otherwise audited `403` `scope_denied`. Declarations not backed by trusted membership, collaboration, or shared-source records within that scope return audited `422` `validation_failed`; declarations never grant scope; wrong role returns audited `403` `insufficient_role`. |
| `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair` | Bearer token with `run_submitter` or `reviewer` role | Run must be within the token's trusted cohort and comparison scope; a run, pair, or evidence absent or outside that scope returns the identical concealed `404` `not_found` (audited when a denial is recognized); wrong role returns audited `403` `insufficient_role`. |
| `createPairReview` | Bearer token with `reviewer` role | Run and pair must be within the reviewer's trusted cohort scope; absent or out-of-scope run/pair returns concealed `404` `not_found`, wrong role returns audited `403` `insufficient_role`, pending/unready run returns `409` `run_not_ready`; reviewer identity is the token principal. |

#### Offline local token provisioning and revocation CLI

The existing server binary provides two local offline subcommands that never start or serve HTTP:

- `server token provision --db <path> <input-file|->`
- `server token revoke --db <path> <input-file|->`

Invocation and input rules:

- The subcommand, `--db <path>`, and the positional input source are required and explicit. `--db <path>` names the local SQLite token-store database with no default; the input source is either literal `-` for standard input or an ordinary file path with no default or implicit stdin. The operator manages input-file permissions; the server imposes no permission, ownership, or mode restrictions on the input file. For a path input (not `-`), the CLI performs standard-library file metadata checks only (no `libc` or platform-specific APIs): before opening, it checks that the path names an ordinary file rather than a directory or other non-regular entry, and after opening it re-checks the opened file handle metadata to confirm the opened file is an ordinary file. A non-ordinary input fails `invalid input` without changing state. The residual TOCTOU window between the before-open and after-open checks is accepted.
- Input is exactly one strict UTF-8 JSON object with no trailing non-whitespace content, no duplicate keys, no unknown properties, and correct field types; malformed or extra input fails without changing state.
- No subcommand generates, returns, or accepts a token from argv or environment, and no token is written to logs, standard output, standard error, or the database in plaintext. `provision` input is a closed object with required non-null fields: `token` (string of exactly 64 lowercase ASCII hexadecimal characters representing 32 externally generated random bytes; uppercase, whitespace, and other lengths are rejected; the stored digest is SHA-256 over the exact 64-byte ASCII token string, never over decoded bytes), `principal_id` (non-empty `Id`), `roles` (non-empty list of unique strings from the closed set `run_submitter`, `reviewer`), and `scopes` (non-empty list of unique authorized scope tuples). Each scope tuple is a closed object with exactly `assignment_id` and `cohort_id`, both non-empty `Id` values, using the existing typed-contract field names; authorization is only the explicit listed tuples, never a Cartesian product of independent assignment and cohort lists. No cross-cohort approval, membership, collaboration, or shared-source approval fields are accepted or stored by this CLI, and no approval store is created or modified here; those trusted lookups remain as specified elsewhere. `revoke` input is a closed object with only the required `token` field (same format); token format is validated before any lookup.
- `provision` creates the local SQLite database and token-store schema if `--db` does not exist, and stores only the token digest, `principal_id`, `roles`, `scopes`, and active state. It never overwrites an existing record or permits token reuse: if the digest already exists in active or revoked state, provision fails without changing the database. Failed provision commits no partial record. `revoke` requires an existing database, token-store schema, and token record and never creates them; it marks the existing record revoked while preserving it so the token cannot be reused, and does not modify other fields. Revoking an already revoked existing record is an idempotent success.
- Exit and output outcomes:
  - Exit `0` on success; standard output contains only one brief acknowledgment line: `provisioned` for provision or `revoked` for revoke, with no token, digest, principal, roles, scopes, database path, input path, or input content.
  - Exit `2` on command-line usage error (unknown subcommand or flag, missing required `--db <path>` or input source, extra or missing positional argument); standard error prints only `usage error`.
  - Exit `1` on all other failures, with fixed sanitized standard-error text only: `invalid input` for input read, ordinary-file, UTF-8, JSON, schema, field, token-format, role, or scope-tuple validation failure; `token exists` when provision finds an existing digest (active or revoked); `token not found` when revoke finds no matching token record; and `storage error` when the database cannot be opened, created, migrated, read, or committed, or when revoke's existing database/schema is absent. Errors and diagnostics never echo SQL, database path, input path, input content, token, token digest, principal, roles, scopes, exception text, or stack traces.

### Internal error diagnostics, correlation, and error/status mapping

This future pre-promotion protocol-delta version makes internal failures observable with redacted typed details while leaving the current scaffold runtime, two live responses, and current scaffold DTO schema unchanged. It adds one optional `diagnostic` member of named DTO `ErrorDiagnostic` to `ErrorResponse.error` and also applies the future DTO delta defined under Future pre-promotion DTO delta; the later availability-only promotion changes no delta schema or behavior. `diagnostic` MUST be present on every `500` response with `error.code` `internal_error` or `core_output_invalid` and on every persisted failed-run `ErrorResponse` using those codes, and MUST be omitted on all `4xx` responses (`field_errors` remains the validation-detail mechanism). `ErrorDiagnostic` is closed and rejects extra properties.

The closed `ErrorDiagnostic` fields and their exact value allowlists are defined once in [ErrorDiagnostic](#errordiagnostic). `stage` is required and names the phase where the failure was detected; `cause` is required and names the allowlisted internal cause (never exception text, SQL, stack trace, path, or engine message); `invariant` is required when `error.code` is `core_output_invalid` and omitted otherwise; `retryable` is required and is true only when the failure was transient and no state change was accepted or committed (for example storage read unavailable or transaction failure before commit), false for configuration, corruption, invariant, interruption, serialization, and other non-transient failures, and is diagnostic only without authorizing automatic retry; `run_id` and `pair_id` are optional correlation identifiers present when known and never derived from content. No other diagnostic fields are permitted. Messages remain generic and redacted; diagnostic fields MUST NOT contain raw tokens, `Authorization` header values, key material, SQL, exception text, stack traces, or file paths.

Correlation rules: every request already receives a server-assigned opaque `request_id`, which is the `error.request_id` in its `ErrorResponse`, the `request_id` in its audit record(s) when audited, and the correlation ID in content-free operational logs; it is generated for every request, including `401`, `403`, `404`, and `500`, and for each run-processing failure, never derived from submitted content or credentials, and never accepted from a client as authority. For a persisted failed run, the server generates and stores one failure correlation `request_id`, returns it unchanged as `RunDetail.failure.error.request_id` on every read, and records the same value on the failure audit record; `diagnostic.run_id` equals the run identifier and `diagnostic.pair_id` is present when the failure concerns a known pair. For synchronous `500` responses, `error.request_id` and the failure audit record match, and `run_id`/`pair_id` are present when known at the failure point.

Error/status mapping (exact):

| Status | `error.code` | Trigger | Diagnostic and audit |
|---|---|---|---|
| `400` | `malformed_request`, `invalid_cursor` | Malformed JSON/syntax or invalid/mismatched `cursor` | `diagnostic` omitted; no field hashes. |
| `401` | `unauthenticated` | Missing, unrecognized, revoked, or invalid Bearer token | `diagnostic` omitted; `WWW-Authenticate` present; authentication failure audited with `request_id` and `principal_id` null or resolved principal. |
| `403` | `insufficient_role`, `scope_denied` | Wrong role; or `createRun` declared scope outside token's trusted scope/cross-cohort approval | `diagnostic` omitted; audited denial. |
| `404` | `not_found` | Path resource absent or outside authorized scope, with identical response | `diagnostic` omitted; audited when denial is recognized. |
| `409` | `duplicate_run_id`, `run_not_ready` | Duplicate run or unready result operation | `diagnostic` omitted. |
| `413` | `request_too_large` | Request body over 64 MiB before parsing | `diagnostic` omitted. |
| `422` | `validation_failed`, `run_limits_exceeded`, `definition_version_mismatch` | Request validation or aggregate limits before scoring | `diagnostic` omitted; optional `field_errors`; audited when authorization-related. |
| `429` | `queue_saturated` | Full eight-job waiting queue | `diagnostic` omitted; audited; no run record created. |
| `500` | `internal_error` | Unexpected internal failure | `diagnostic` required with allowlisted `stage`/`cause`/`retryable`; audited failure; persisted in `RunDetail.failure` when asynchronous. |
| `500` | `core_output_invalid` | Core/model handoff violates a DTO or evidence invariant | `diagnostic` required with `stage` `core_output_validation`, `cause` `core_output_invariant_failed`, non-null allowlisted `invariant`, `retryable` false; run fails with no partial fabricated results; audited failure. |

Internal failure-to-diagnostic mapping (exact):

| Internal condition | `stage` | `cause` | `invariant` | `retryable` |
|---|---|---|---|---|
| Missing, unreadable, or invalid configuration | `configuration` | `invalid_configuration` | omitted | `false` (fail closed before bind/serve) |
| Storage open/read unavailable | `persistence` | `storage_unavailable` | omitted | `true` when no mutation committed |
| Corrupt database | `persistence` | `storage_corrupt` | omitted | `false` |
| Transaction fails before acceptance/commit | `persistence` | `transaction_failed` | omitted | `true` when state remains unchanged |
| Queue persistence/enqueue I/O fails before acceptance | `queue` | `queue_io_failed` | omitted | `true` (no `202`, no run record) |
| Accepted run found `running` on restart | `execution` | `worker_interrupted` | omitted | `false` (run marked failed, never resumed) |
| Native core/model execution failure | `core_execution` | `core_execution_failed` | omitted | `false` (run marked failed, no substitute) |
| Core/model output violates a DTO/evidence invariant | `core_output_validation` | `core_output_invariant_failed` | required allowlisted value matching the violated invariant | `false` |
| On-read `excerpt_base64` byte/length/hash verification fails | `response_projection` | `evidence_verification_failed` | omitted | `false` (no excerpt emitted; audited) |
| Response projection/serialization fails | `response_projection` | `serialization_failed` | omitted | `false` |
| Unclassified internal failure | `server` | `unexpected_failure` | omitted | `false` |

### Durable persistence and queue recovery

- Persistence uses a local SQLite database. The current scaffold has no database behavior. Database access is part of the trusted server-side boundary and storage writes are transactional.
- When live, `createRun` validates before scoring and returns `202 Accepted` only after transactionally persisting the accepted run record, manifest summary, input scope, pending state, and queue entry. Validation-before-acceptance covers the limit, scope, and duplicate rules above; per-file defects remain in the redacted exclusion ledger. Run processing uses one worker and a bounded waiting queue of eight jobs; accepted runs wait in deterministic acceptance order (acceptance sequence with `run_id` tie-break) and only one run executes at a time.
- Single-instance worker guarantee: the SQLite queue adds no lock file, lease file, or other instance-coordination file. Single-instance execution is guaranteed externally by the caller/integrator, who MUST hold exclusive scheduler ownership of the queue database continuously across startup recovery (including interrupted-running detection and transition), claim, and the entire execution of each run, not merely for individual SQLite transactions. SQLite transactions alone do not provide single-instance worker exclusion. Runtime enforcement and verification of this external exclusive-scheduler-ownership precondition are left to later integration and are a future blocker for live/promoted queue execution; isolated queue units MUST NOT introduce an additional coordination file.
- Restart recovery resumes `accepted` runs only: queued accepted runs remain accepted and resume in order, and any run found in `running` state at startup transitions deterministically to `failed` with a redacted `ErrorResponse` (`error.code` `internal_error`, diagnostic `stage` `execution`, `cause` `worker_interrupted`, `retryable` false) rather than resuming. Durably accepted runs MUST NOT be lost. Completed results, including pairs, evidence metadata, coverage ledger, run state, and audit entries, are committed atomically in one transaction after invariant validation; a failure or invalid core output (`core_output_invalid`) leaves no partial fabricated result set and marks the run failed with a redacted `ErrorResponse` carrying the allowlisted `diagnostic` (for `core_output_invalid`: `stage` `core_output_validation`, `cause` `core_output_invariant_failed`, a non-null allowlisted `invariant`, `retryable` false). Pending coverage remains null; completed coverage satisfies all ledger invariants; failed runs report null or a valid earlier atomic snapshot.
- Persisted state MUST include run lifecycle state and timestamps, `ManifestSummary`, redacted `ExclusionLedger`, completed `CoverageLedger`, pair records and evidence metadata, the immutable raw content needed to authorize and verify `excerpt_base64` emission, recorded reviews, and audit records. Resource measurements (for example queue wait and processing resource usage) may be recorded as internal operational metadata with no DTO field and no performance guarantee; they MUST NOT contain content.
- Raw content MUST NOT be sent to third-party services, telemetry, or external processing without explicit authorization, and no plaintext content, excerpts, or raw tokens may appear in logs, telemetry, temporary files, or error messages.

### Trusted access, privacy, and redaction

- Every live invocation of the six operations MUST require `bearerAuth`; missing, invalid, unrecognized, or revoked tokens return `401` `unauthenticated` with a `WWW-Authenticate` header. Token principal, roles, cohort membership, comparison-scope approval including cross-cohort approval, permitted-collaboration membership, shared-source registry approval, and reviewer permissions MUST come from trusted server-side records, never from request declarations or flags.
- On live `createRun`, declared scope outside the token's trusted scope (including cross-cohort comparison without trusted approval) returns audited `403` `scope_denied`; declarations not backed by trusted membership, collaboration, or shared-source records within the authorized scope return audited `422` `validation_failed` before scoring. Scoped reads and reviews return audited `403` `insufficient_role` for wrong role and the identical concealed `404` `not_found` for absent or out-of-scope resources, as declared in the status model and auth matrix.
- Evidence excerpts MUST be emitted only in authorized `getRunPair` `PairDetail` responses after the exact immutable byte range, length, and SHA-256 verification; mismatches or unauthorized access MUST NOT emit excerpts. Errors, logs, telemetry, run, coverage, pair-list, manifest, and exclusion responses MUST NOT contain excerpts or raw content bytes.
- Access, denial, evidence-read, and review actions MUST be audited; loopback-only serving, no-third-party-data, no-telemetry, and no-external-leakage obligations of [architecture.spec.md](../architecture.spec.md) (REQ-040, REQ-046, REQ-047, REQ-048, REQ-049) MUST hold in the promoted live service.

### Audit, human review, and review correctness

- Audit records are append-only in the local store, written in the same transaction as the state change they describe, and include authentication failures, authorization denials, run acceptance and lifecycle transitions, failures, evidence access, and review actions. Each record carries an event code, timestamp, `request_id` equal to the originating request or run-failure correlation ID, `principal_id` (nullable: present as null only when no token principal can be resolved, such as a missing, malformed, or unrecognized token; a recognized revoked token records its resolved principal, and the event code distinguishes missing, invalid, and revoked), role/scope outcome, and relevant run or pair identifier without content, excerpts, content hashes, offsets, raw tokens, or Authorization header values. Authentication-failure records always record `principal_id` as null or the resolved principal and never fail for lack of a principal. Failure audit records match the error code, `request_id`, and diagnostic `stage`/`cause`/`invariant` (when present) of the persisted `ErrorResponse`. No API modifies or deletes audit records, and review audit records retain token-derived `reviewer_id`, `reviewed_at`, disposition, rationale, `supporting_evidence_ids`, and `definition_version`.
- The promoted review operations satisfy REQ-040 live: queue ordering by calibrated review priority with `pair_id` tie-break, capacity `limit`, coverage caveats on every page, ontology dispositions with rationale, token-derived reviewer identity, and `201` `PairReview` with `advisory_only` value `true`.
- Review correctness on `createPairReview`: the run must exist within the reviewer's trusted scope else concealed `404` `not_found`; the run must have ready results else `409` `run_not_ready`; once ready, the pair must exist in the run within scope else concealed `404` `not_found`; the disposition must be in the active REQ-027 ontology; the rationale must be 1 through 4000 characters; `supporting_evidence_ids` must be unique and each must reference stored evidence on that pair else `422` `validation_failed`; `definition_version` must equal the active label-definition version in the trusted store else `422` with `definition_version_mismatch`; the reviewer role and scope must pass the auth matrix. The server generates `review_id` and `reviewed_at`, derives `reviewer_id` from the token, stores the review append-only alongside its audit entry in one transaction, and retains multiple reviews as chronological history; `PairRecord.review_status` becomes `reviewed` once any review is stored.
- Human review remains advisory only. No promoted operation attaches an automatic sanction, grade change, disciplinary record, or verdict to a score, and no single review or unreviewed case triggers an immediate online model update or changes model artifacts. Feedback remains authorized, versioned, and adjudicated before use; conflicting reviews are not auto-resolved or weighted by the API. Fully explained or `not_evaluated` pairs are never presented as copying-positive risk.

### Evidence and DTO mapping

- Canonical pair orientation is deterministic: for the unordered pair of distinct submission identifiers, the lexicographically smaller identifier in UTF-8 byte order is `left_submission_id` and the other is `right_submission_id`; `pair_id` is a deterministic opaque identifier derived by SHA-256 over the canonical comparison scope and sorted submission identifiers, stable across reruns, restarts, filters, and pagination, and independent of submission array order. Query filters and cursors do not alter pair identity, left/right labels, or ordering.
- Core evidence is mapped without resegmentation into the DTO evidence fields: `evidence_id`, side, `file_id`, `content_sha256`, `start_byte`, `end_byte`, `byte_length`, `excerpt_sha256`, `excerpt_length`, `location_status`, line/column fields, `view_id`, `chunk_id`, `match_strength`, `boilerplate_annotation`, `cited_registry_id`, and `is_top_evidence` (plus `provenance` and nullable `view_id`/`chunk_id` with positive-integer `match_strength` in the pre-promotion DTO delta) are mapped field-by-field from the frozen core output according to the mapping table below and validated against span, hash, length, location, and uniqueness invariants. Storage uses `EvidenceMatch`/`EvidenceSpan` metadata without emitting excerpt bytes; `PairDetail` projects `VerifiedEvidenceSpan`/`VerifiedEvidenceMatch` only after on-read authorization and exact immutable-byte verification. Evidence lists and pair lists use deterministic ordering from the frozen core output with `pair_id` or `evidence_id` tie-breaks, never storage iteration order.
- `ManifestSummary` and `SharedSourceSummary` are built from the stored manifest with counts only and no files or content bytes; `CoverageLedger`, `ExclusionLedger`, `RiskAssessment` variants, `RawSimilarity`, `CohortRelative`, and `AlternativeExplanation` are mapped from the frozen core/model handoff and validated against all DTO invariants before atomic commit. If the handoff violates any invariant, the run fails with `core_output_invalid` instead of fabricating, downcasting, or emitting invalid values; uncalibrated assessments remain ordinal-only with no numeric probability, fully explained pairs carry no risk score, and no output is a verdict. Matching normalization, overlap, baseline, candidate, and scoring rules remain owned by [core](../core/core.spec.md) (REQ-067) and [model](../model/model.spec.md), and label ontology by [architecture.spec.md](../architecture.spec.md) (REQ-027); this section maps their frozen outputs only.

#### Core-to-server typed field mapping

This table is the single mapping authority from the frozen Core/model `PipelineHandoff`, declared request, and server-stored validation results to server DTOs. Core owns matching, evidence, risk, and coverage semantics; server DTO names and shapes stay server-owned. Missing required source values, incompatible nullability, unknown enums, orientation or ordering mismatches, and violated DTO invariants fail the run with `500` `core_output_invalid` (or a persisted failed-run `ErrorResponse`) using the matching allowlisted diagnostic `invariant` below; the server MUST NOT fabricate, downcast, reorder ambiguously, or emit invalid partial results.

| Server DTO / field | Core or stored source | Conversion, nullability, and ordering | Invariant failure (`diagnostic.invariant`) |
|---|---|---|---|
| `RunCreateRequest` → Core `RunInput` (`RunManifest`, `Submission`, `RawFile`, `TrustedRunContext`) | Wire request plus trusted stores | `manifest.scope` → `comparison_scope`; `candidate_policy` copied with same nullable rule (non-null in `candidate`, null in `exhaustive`); `permitted_collaboration[].group_id` → `collaboration_groups[].collaboration_id` with `submission_ids` copied; each `SharedSource` filtered to the run assignment and authorized cohorts, then projected to one Core `SharedSource` per eligible `(assignment_id, cohort_id)` preserving `registry_id`, `provenance`, and `files`; `languages` retained in the stored server manifest summary; `SubmissionInput`/`SubmissionFile` → `Submission`/`RawFile` with `path` → `filename` after `SafePath` validation, exact media type, verified base64 decode, and recomputed `content_sha256`. `cross_cohort_authorized` stays a declaration; `TrustedRunContext.submission_cohorts` and `cross_cohort_authorization` come from trusted server records. Request failures are `4xx`; per-file defects become exclusion entries. | Request-level validation uses `422` `validation_failed` or `run_limits_exceeded`; per-file defects map through `ExclusionLedger`; mismatched trusted scope is audited `403` `scope_denied` (declared scope outside token scope) or `422` (unbacked membership/collaboration/shared-source declaration). |
| `ManifestSummary`, `SharedSourceSummary`, `PermittedCollaboration` | Validated stored request manifest | Response-only summary built from stored manifest, never from Core output bytes; IDs, versions, scope, mode, candidate policy, languages, and collaboration groups copied; each `SharedSource` collapsed to `SharedSourceSummary` with `file_count` equal to its declared registry file count and no files, content, or hashes; `SharedSource.scope` and `PermittedCollaboration.submission_ids` copied; manifest-derived arrays preserve validated declaration order. If Core manifest IDs, scope, mode, or candidate policy disagree with the stored validated manifest, fail. | `manifest_summary_invalid` |
| `ExclusionLedger` / `ExclusionEntry` | Core `Exclusion` and server validation | `owner_kind` and `owner_id` (pre-promotion delta): Core `Submission` → `submission` with submission ID, Core `SharedSource` → `shared_source` with registry ID as owner ID, never requiring a submission ID (current scaffold `submission_id` applies only before the delta); `file_id` copied or null; `path` copied only when it is a valid `SafePath` and stored declared path, otherwise null (never echo an unsafe path). `reason`: `UnsupportedMedia` → `unsupported_media`; `Unreadable`, `UnsafePath`, `Undecodable`, `HashMismatch`, `DuplicateSubmissionId`, `DuplicateFileId` → `invalid_content`; `MissingScope`, `UnauthorizedCrossCohort` → `excluded_scope`; `Oversized`, `Other` → `other`. `code` mapped from the same Core variant: `unreadable`, `unsafe_path`, `undecodable`, `hash_mismatch`, `duplicate_submission_id`, `duplicate_file_id`, `unsupported_media`, `missing_scope`, `unauthorized_cross_cohort`, `file_too_large`, `other`; Core redacted message is never copied. `total` equals item count; items sorted by `owner_kind`, `owner_id`, `file_id` ascending with null last, `path` with null last, `reason`, `code`. | `exclusion_invalid` |
| `CoverageLedger` (`mode`, `scope`, counts, completeness) | Core `CoverageLedger` and `DetectionScope` | `mode` exact; `scope.cohort_ids` is sorted `included_cohort_ids` and must equal the stored authorized scope set, `cross_cohort_authorized` from stored declared scope; `eligible_pairs`, `candidate_pairs`, `evaluated_pairs`, `partial_pairs`, `not_evaluated_pairs` copied exact; `coverage_complete` is true only for exhaustive mode with zero not-evaluated, zero partial, and null `approximate_index`, and must match Core `complete`; `incomplete_coverage` is derived by the DTO rule from mode, not-evaluated count, partial count, and `approximate_index`. Validate `partial_pairs <= evaluated_pairs`, `eligible_pairs == evaluated_pairs + not_evaluated_pairs`, and exhaustive `candidate_pairs == eligible_pairs`. | `coverage_mismatch` |
| `CoverageBreakdown` | Core `not_evaluated_by_reason` | Each `ReasonCount.reason` maps to its exact field; duplicate or unknown reasons fail; omitted reasons are `0`; the six counts sum to `not_evaluated_pairs` and partial pairs are not counted. | `coverage_mismatch` |
| `CoverageInclusion` | Core policy/handoff version and inclusion rule | `rule_version` from frozen handoff policy version (required non-empty); `rules` is a one-element list containing the exact non-empty Core `inclusion_rules` string (empty fails); `enumeration` is the server-owned authorized constant `endpoint: /api/v1/runs/{run_id}/pairs`, `query: {status: not_evaluated}`, valid only when Core inclusion/enumeration semantics permit that enumeration. | `version_incomplete`, `coverage_mismatch` |
| `CandidateRecall` | Core `CandidateRecall` and handoff version | Core `Validated` → `status: estimated`, `estimate` copied, `uncertainty: {lower, upper, level: confidence_level}` with `Unit` bounds and `lower <= estimate <= upper`, `method_version` from frozen handoff required, `blind_spots` from handoff or empty; Core `Unknown` → `status: unknown`, `method_version` and `blind_spots` copied, `estimate`/`uncertainty` null; exhaustive mode → `status: not_applicable`, `estimate`/`uncertainty` null, `blind_spots` empty, `method_version` required; `reference` retained internal. `estimate` and `uncertainty` are non-null exactly for `estimated`; mode/status mismatch fails. | `version_incomplete`, `coverage_mismatch` |
| `CoverageLedger.approximate_index` | Core `Approximation` or null | `index_version` → `version`; `parameters` (`NamedParameter` list) → `ScalarMap` of string/number/integer/boolean values; duplicate keys or non-scalar values fail; absent → null; exhaustive mode requires null; candidate mode may be null. | `coverage_mismatch` |
| `PairRecord` identity, scope, mode, status, reason codes | Core `PairRecord` and canonical scope | `pair_id` copied and must equal the server canonical SHA-256 derivation over canonical scope and sorted IDs; `scope` canonical stored `ComparisonScope`; `mode` exact; `left_submission_id`/`right_submission_id` must be distinct and ascending in UTF-8 byte order (reversed or self-pairs fail; no silent swap); `status` maps `Evaluated`/`Partial`/`NotEvaluated` to exact wire literals; `reason_codes` map `CoverageReason` exact, unique, non-empty for `not_evaluated` and `partial`; `rank` and `tie_breaker` are internal only and never emitted. | `pair_identity`, `pair_orientation`, `duplicate_pair`, `ordering_invalid` |
| `PairRecord` nullability and pair invariants | Core risk/explanation status | `not_evaluated`: `raw_similarity`, `cohort_relative`, and `calibrated_risk` null, `alternative_explanations` empty, `fully_explained` false, `evidence_count` 0, evidence empty; `evaluated`/`partial`: `raw_similarity` and `cohort_relative` non-null, while `calibrated_risk` is required nullable and may be null when no risk estimate is produced (missing required scoring signal or fully explained; pre-promotion delta); `partial`: `reason_codes` non-empty; `fully_explained` equals Core `ExplanationStatus::FullyExplained`, and when true `calibrated_risk` is null or the no-score `fully_explained` variant; `evidence_count` equals stored evidence entry count; `review_status` is server-derived (`unreviewed` until a stored review, then `reviewed`) and `reviews` retain chronological order. | `payload_invariant_invalid`, `fully_explained_invalid` |
| `PairRecord.raw_similarity` | Core/handoff `RawSimilarity` | `localized_strength` ← `localized_match_strength`; `matched_coverage_left` ← `left_matched_coverage`; `matched_coverage_right` ← `right_matched_coverage`; `overall` and `measure_version` must be supplied by the frozen handoff as `Unit` and non-empty `Id`; `spatial_distribution`, `matched_chunk_pairs`, and `exact_match` remain internal/validated and are not emitted. Nullability follows pair status; no value is derived or defaulted. | `raw_similarity_invalid` |
| `PairRecord.cohort_relative` | Core `CohortRelative` and `CohortBaseline` | `baseline_id` from frozen baseline identifier/version (non-empty); `baseline_kind` maps `Empirical` → `cohort_empirical`, `PooledPrior` → `pooled_prior`, `TemplateAware` → `template_aware_prior`; `robust_z` ← `anomaly_score` nullable; `percentile` ← `percentile` nullable and must be null when `small_cohort_caveat` is true; `small_cohort_caveat` ← baseline flag; `contaminated_fallback` true iff baseline indicates contamination/fallback; `caveats` from handoff caveats (redacted, no content); `leave_cluster_out` is internal only. Nullability follows pair status. | `cohort_relative_invalid` |
| `PairRecord.calibrated_risk` (`RiskAssessment` variants) | Core `RiskAssessment`/`RiskEstimate`, `ExplanationStatus`, and frozen handoff stratum metadata | `status: calibrated` from Core calibrated estimate with in-domain support: `copying_positive_likelihood` ← `value`, `uncertainty` ← `Interval` as `UncertaintyInterval` or `Band` as `UncertaintyBand` (`Undefined` fails), `target` must be `copying_positive`, `reference_population` and `base_rate` copied, `support_scope.in_domain` true and `support_count >= 1`, single non-empty `modality`/`language`/`length_regime`/`cohort_size_regime`/`assignment_family` identifiers from the frozen stratum (multi-valued or missing fails), `ordinal_score` and `calibration_version`/`threshold_version` from frozen handoff required, `review_priority_band` optional per threshold policy artifact (omitted/null when no threshold is declared; opaque non-empty policy band label with policy-defined priority; pre-promotion delta; current scaffold fixed `high`/`medium`/`low` applies only before the delta). `status: uncalibrated` from Core uncalibrated estimate/out-of-domain: ordinal score only; likelihood, uncertainty, target, reference population, and base rate present as null; support scope `in_domain` false or `support_count` 0; optional `review_priority_band` per threshold policy (`high`/`medium`/`low` only in current scaffold); at least one caveat including the uncalibrated rationale; required version IDs present (explicit uncalibrated selection identifier allowed when no calibration artifact exists). When ExplanationStatus is fully explained: `calibrated_risk` may be null when Core provides no risk estimate (pre-promotion delta), or maps to `status: fully_explained` with ordinal score and all score/probability fields null, optional/null band (or literal `explained` if present), at least one caveat, support scope nullable; a positive score or probability with fully-explained status fails. Missing required scoring signals permit `calibrated_risk` null and no band (pre-promotion delta) rather than fabricating a score. No numeric probability for uncalibrated risk; no risk score for fully explained. | `risk_variant_invalid`, `fully_explained_invalid`, `version_incomplete` |
| `PairRecord.alternative_explanations` / `fully_explained` | Core `AlternativeExplanation`, `ExplanationKind`, `ExplanationStatus` | `SharedSource` → `shared_source`; `PermittedCollaboration` → `permitted_collaboration`; `CommonBoilerplate` → `boilerplate`; `RepeatedAcrossCohort` → `repeated_across_cohort`; `template_or_starter` and `common_library` only from frozen handoff/registry provenance, never inferred; `confidence` copied `Unit`; `summary` copied non-empty redacted string; `cited_registry_id` ← `registry_id` nullable; Core `evidence_ids` and `collaboration_id` are internal only. `fully_explained` equals `ExplanationStatus::FullyExplained`. Sort by `flag` ascending, then `cited_registry_id` ascending with null last; duplicate entries fail. | `payload_invariant_invalid`, `fully_explained_invalid` |
| `EvidenceMatch` / `EvidenceSpan` (and `VerifiedEvidenceMatch`/`VerifiedEvidenceSpan`) | Core `EvidenceSpanPair`/`RawSpan`/`EvidenceAnnotation`/`LineColumn` plus frozen evidence metadata | `evidence_id` copied and unique per pair; left span must have `Side::Left`, right span `Side::Right`; `provenance` (`chunk` for Core chunk-based spans, `exact_file` for byte-identical full-file pairs), `file_id`, `content_sha256`, `start_byte`, `end_byte`, `excerpt_sha256`, `view_id` (`view.view_id`, null for `exact_file`), and `chunk_id` (null for `exact_file`) copied; exact-file spans use full-file half-open offsets and never invent a chunk or view ID; `byte_length = end_byte - start_byte`; `excerpt_length` ← `excerpt_byte_length`; all must satisfy `0 <= start_byte < end_byte <= stored file length`, `byte_length == excerpt_length == end_byte - start_byte`, file hash match, and exact excerpt SHA-256 match; verification resolves the side owner plus `file_id` plus `content_sha256`, never `file_id` alone. `LineColumn::Available` → `location_status: available` with `line_start`←`start_line`, `column_start`←`start_column`, `line_end`←`end_line`, `column_end`←`end_column` (all `>= 1`); `Unavailable` → `location_status: unavailable` with all four null; unavailable reason not exposed. `match_strength` is a positive integer of at least 1 (normalized nonspace scalar run length for chunk evidence or matched raw file byte length for exact-file evidence; pre-promotion delta replaces current scaffold `Unit`), `boilerplate_annotation`, `cited_registry_id`, and `is_top_evidence` must be supplied by the frozen handoff and validated: `SharedSource{registry_id}` → `shared_source` with that `cited_registry_id` (single registry ID), `Boilerplate` → `boilerplate`, no annotation → `none`, while permitted-collaboration and repeated-cohort annotations remain alternative explanations and do not create a boilerplate annotation; conflicting or missing required metadata fails. Order evidence by `is_top_evidence` true first, then `evidence_id` ascending. Storage keeps metadata plus immutable raw bytes; `excerpt_base64` is projected only in authorized `PairDetail` after exact byte-range/length/hash verification, and verification failure returns redacted `internal_error` without partial excerpts. | `evidence_span_bounds`, `evidence_span_invalid`, `evidence_hash_mismatch`, `evidence_length_mismatch`, `evidence_location_invalid`, `evidence_uniqueness`, `evidence_match_invalid`, `ordering_invalid` |
| `VersionManifest` and nested version DTOs | Frozen handoff `VersionManifest` plus stored validated manifest | Copy `input_snapshot_sha256`, `pipeline_version`, `config_version`, `random_seed`, and all version identifiers exactly; nested DTO fields (`encoder`, `tokenizer`, `normalization_versions`, `chunking_version`, `candidate_index`, `calibration_version`, `threshold_version`, `runtime_environment`) must be supplied by the frozen handoff or validated manifest with no fabricated defaults; map corresponding flat Core fields (`encoder_artifact_id`/`encoder_artifact_sha256`, `tokenizer_revision`, `chunking_version`, `candidate_index_version`/parameters, `calibration_version`, `threshold_policy_version`, `runtime_version`) and require frozen `offline`/`external_processing_authorized` values; preserve declared nullable fields (`encoder.artifact_id`, `encoder.artifact_sha256`, `candidate_index`, `calibration_version.base_rate`) as null when absent; in the pre-promotion delta also map and verify `replay_provenance`: `AnalysisContextProvenance` (`version` and canonical effective-context `sha256`), loaded `LoadedArtifact` identities/hashes/versions with unique roles including required `encoder` and `scorer` plus `calibration`/`threshold` exactly when loaded, and `replay_provenance_sha256` over verified snapshot digest, complete manifest, context digest, and sorted artifacts; required non-null fields missing, hash/ID mismatch with stored manifest or loaded artifacts, or missing required stratum/provenance fail, and no default is fabricated. | `version_incomplete` |
| `PairReview` and `PairRecord.review_status` | Server request, token, audit, and stored reviews | Server-owned, not mapped from Core review records: validate `PairReviewRequest` fields, copy `disposition`, `rationale`, unique `supporting_evidence_ids`, and active `definition_version`; server generates `review_id` and `reviewed_at`; `reviewer_id` is the token principal; `advisory_only` is `true`; store append-only with audit in one transaction; order multiple reviews by `reviewed_at` ascending then `review_id` ascending; `review_status` becomes `reviewed` after the first stored review. | `payload_invariant_invalid` |

List ordering summary: `PairPage.items` follows the requested view ordering (`review_queue`: pre-promotion protocol-delta review-priority ordering defined under Future pre-promotion DTO delta, on the current scaffold calibrated review priority descending, then `pair_id` ascending; other views: `pair_id` ascending) with `PairPage.ordering` reflecting `by` and the `pair_id` tie-breaker; `PairDetail.evidence` and `reviews` follow the ordering above; storage iteration order is never observable.

### Contract evidence and milestone gates

- Before availability promotion, the scaffold evidence for exactly two live operations and six contract-only operations MUST remain valid and separately retained from final demo/release evidence. The pre-promotion protocol-delta change set MUST include generated OpenAPI export and HTTP parity evidence, all eight operationIds and schema references, evidence that paths, methods, parameters, and live operation bodies are unchanged while the declared limits, status codes, error codes, auth matrix, and the future DTO delta defined under Future pre-promotion DTO delta (including optional `ErrorResponse.error.diagnostic` and the DTO changes for optional risk/bands, typed exclusion owners, exact-file evidence provenance without chunk IDs, positive-integer strengths, and replay artifact/context provenance) are added only by that version while the retained current scaffold schema remains unchanged, and focused service/repository/contract checks for limits, error precedence, typed diagnostic allowlists and correlation, status/error mapping, offline token provisioning/revocation CLI credential rules (explicit `--db` and input source, strict JSON fields, digest-only/no-reuse, sanitized outputs, exit outcomes), cursor binding, concealed `404` versus `403` rules, nullable audit principals, local persistence, queue recovery under external exclusive single-instance scheduler ownership (no additional coordination file), audit, evidence mapping, and review correctness without mounting the six routes; the current scaffold build emits no `diagnostic` and its two live responses and schema remain unchanged.
- The availability-only promotion change set MUST include a generated-contract comparison proving that only availability and contract version metadata changed (the pre-promotion future DTO delta schema and behavior, including `ErrorDiagnostic`, optional risk/bands, typed exclusion owners, exact-file evidence provenance without chunk IDs, positive-integer strengths, and replay artifact/context provenance, are retained unchanged), all eight operations live, the two existing GET operations retaining their exact documented behavior, each scoped operation enforcing its declared success and `400`/`401`/`403`/`404`/`409`/`413`/`422`/`429`/`500` behavior, closed schemas with exact enums and nullable-required rules, trusted access/audit/excerpt verification/redaction/persistence/restart/failure/human-review semantics passing, and no undeclared route responding successfully. Optional `--web-dir` static serving MUST NOT alter API behavior.
- Downstream Web contract types MUST be generated from the promoted OpenAPI standard output in memory, not from a committed or cached contract file; documentation API reference generation and presentation are owned by [docs/docs.spec.md](../docs/docs.spec.md) and MUST NOT duplicate the contract; server usage notes MUST support documentation and demo evidence without duplicating the contract.
- The M4 gate is satisfied only after M3-J1 completion, the pre-promotion protocol delta implemented and verified, the specification-defined server choices recorded with no unresolved default, explicit promotion approval, the draft independent evaluation report from B's post-freeze test evaluation, and recorded contract evidence: the six declared operations become live while both existing endpoints are retained. M5 UI implementation enters only after the M4 API gate and explicit UI approval, and exits only with the final independent evaluation report and rehearsal; the documentation draft precedes rehearsal and publication follows it. M6 requires a repeatable two-run local demo with a functional local human-review UI. The M6 demo is not a production deployment and does not replace the full release gate; scientific safety invariants (advisory human review, no verdicts, explicit unknown/partial coverage, no synthetic-only evidence) remain in force, and M4 promotion approval, M5 UI approval, and numerical outcomes remain pending until evidenced.

## Server CLI

- The `--bind` flag is required and takes a loopback address and port. The server binds only the specified loopback address and port.
- The `--web-dir` flag is optional and takes a path to built static WebUI assets, for example `web/dist`. When omitted, no static WebUI assets are served. See [Optional same-origin WebUI static serving](#optional-same-origin-webui-static-serving).
- Running `cargo run --quiet --bin export-openapi` freshly generates the OpenAPI 3.1 JSON document in memory, emits it to standard output with `x-availability` metadata for all eight operations, and exits. It does not start the HTTP server, cache the document, or write any JSON or YAML OpenAPI file into the repository.

## Optional same-origin WebUI static serving

When `--web-dir` is provided, the server MAY serve built static WebUI files from that path same-origin. This is optional deployment convenience only:

- It serves non-API static UI assets only; it MUST NOT add, extend, simulate, or dispatch any `/api/` operation and MUST NOT change the generated OpenAPI contract.
- It MUST NOT make any undeclared API route respond successfully, and MUST NOT make an operation that remains contract-only respond successfully. In the current scaffold phase, API request handling remains limited to the two live operations; after approved REQ-063 promotion, it remains limited to the declared live operations.
- If `--web-dir` is omitted or the directory is absent, serving UI assets is not required; requests outside the declared live API operations still MUST NOT return a successful API response.
- WebUI behavior, generated client types, and same-origin live connection requirements are owned by [web/web.spec.md](../web/web.spec.md) (REQ-059).

## Data model (typed DTO schemas)

### Conventions

These definitions are normative for the server's typed DTOs and therefore for the generated OpenAPI 3.1 artifact. Each named DTO and shared type is defined once here; routes, payload references, and generated contract schemas reference these definitions by name. Shared definitions such as `ComparisonScope`, `VersionManifest`, and `Disposition` are reused, not redefined per endpoint.

All objects are closed and reject unknown extra properties, except `OpenApiDocument` and `ScalarMap`, which are open as described below. Every field listed in a DTO table is required and must be present with a non-null value unless its presence column states Optional or Required, nullable. A required nullable field must be present with either a valid value or null. An optional non-null field may be omitted and, when present, must not be null. An optional nullable field may be omitted or present as null. Lists and ranges use inclusive bounds as stated.

### Shared types

There are twelve shared types:

| Shared type | Definition |
|---|---|
| `Id` | Non-empty opaque string. |
| `Sha256` | Lowercase hexadecimal string of exactly 64 characters representing a SHA-256 hash. |
| `Unit` | Number from 0 through 1 inclusive. |
| `Timestamp` | RFC 3339 date-time string. |
| `Code` | snake_case identifier beginning with a lowercase letter and continuing with lowercase letters, digits, or underscores. |
| `SafePath` | Relative path that does not begin with a slash and contains no path segment equal to `..`. |
| `Mode` | One of the exact literals `exhaustive` or `candidate`. |
| `PairStatus` | One of the exact literals `evaluated`, `partial`, or `not_evaluated`. |
| `View` | One of the exact literals `all` or `review_queue`. |
| `UncertaintyInterval` | Closed object with required non-null fields `lower` of type `Unit`, `upper` of type `Unit`, and `level` as a number greater than 0 and at most 1. |
| `UncertaintyBand` | Closed object with required non-null field `label` of type `Id`. |
| `RiskUncertainty` | One of `UncertaintyInterval` or `UncertaintyBand`; never null by itself. |

### Named DTO definitions

#### HealthResponse

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `status` | constant literal `ok` | Required, non-null | Must be exactly `ok`. |

#### OpenApiDocument

This is an open document object; additional top-level keys are allowed.

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `openapi` | string beginning with `3.1.` followed by one or more digits | Required, non-null | OpenAPI version identifier. |
| `info` | open object with required string fields `title` and `version`, with additional keys allowed | Required, non-null | Document metadata. |
| `paths` | open map of path items keyed by strings | Required, non-null | Document path definitions. |

#### ErrorResponse

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `error` | closed object containing `code`, `message`, `request_id`, optional `field_errors`, and optional `diagnostic` | Required, non-null | Sole redacted error envelope. |

Within `error`, `code` is a required non-null `Code` value; `message` is a required non-null redacted string of at most 512 characters; `request_id` is a required non-null `Id`; `field_errors` is an optional list whose entries are closed objects with required non-null `field` of type `Id`, required non-null `code` of type `Code`, and optional redacted string `message` of at most 256 characters; and `diagnostic` is an optional non-null `ErrorDiagnostic` defined below. The `diagnostic` member belongs only to the future pre-promotion protocol-delta contract version: it is required on `500` errors with `error.code` `internal_error` or `core_output_invalid` and on persisted failed-run `ErrorResponse` values using those codes, MUST be omitted on all `4xx` errors, and is absent from the current scaffold build and generated schema until that version is implemented. Messages, field errors, and diagnostic fields never include tokens, SQL, exception text, or file paths.

#### ErrorDiagnostic

Future pre-promotion protocol-delta only; closed object.

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `stage` | one of `configuration`, `request`, `authentication`, `authorization`, `validation`, `queue`, `persistence`, `execution`, `core_execution`, `core_output_validation`, `response_projection`, `server` | Required, non-null | Allowlisted failure phase. |
| `cause` | one of `invalid_configuration`, `storage_unavailable`, `storage_corrupt`, `transaction_failed`, `queue_io_failed`, `worker_interrupted`, `core_execution_failed`, `core_output_invariant_failed`, `serialization_failed`, `evidence_verification_failed`, `unexpected_failure` | Required, non-null | Allowlisted internal cause. |
| `invariant` | one of `pair_identity`, `pair_orientation`, `duplicate_pair`, `raw_similarity_invalid`, `cohort_relative_invalid`, `risk_variant_invalid`, `fully_explained_invalid`, `evidence_span_bounds`, `evidence_span_invalid`, `evidence_hash_mismatch`, `evidence_length_mismatch`, `evidence_location_invalid`, `evidence_uniqueness`, `evidence_match_invalid`, `coverage_mismatch`, `manifest_summary_invalid`, `exclusion_invalid`, `version_incomplete`, `ordering_invalid`, `model_output_invalid`, `payload_invariant_invalid` | Optional, non-null when present | Required when `error.code` is `core_output_invalid`; omitted for `internal_error` and all other errors. |
| `retryable` | boolean | Required, non-null | True only for transient failures with no accepted or committed state change; diagnostic only, never automatic retry. |
| `run_id` | `Id` | Optional, non-null when present | Correlated run identifier when known. |
| `pair_id` | `Id` | Optional, non-null when present | Correlated pair identifier when known. |

`ErrorDiagnostic` rejects unknown properties and excludes free-form messages, exception/SQL text, stack traces, file paths, content, excerpts, hashes, offsets, tokens, authorization headers, and key material. Exact allowlists, correlation, and error/status mapping are defined under [Internal error diagnostics, correlation, and error/status mapping](#internal-error-diagnostics-correlation-and-errorstatus-mapping).

#### ScalarMap

Open map with string keys. Each value is a string, number, integer, or boolean. No object, list, or null values are allowed.

#### ComparisonScope

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `cohort_ids` | list of `Id` values | Required, non-null | At least one item; items must be unique. |
| `cross_cohort_authorized` | boolean | Required, non-null | When `cohort_ids` contains two or more identifiers, this field must be true. Declaration only: never grants authority; the server verifies cross-cohort approval against trusted server-side membership and approval records. |

#### RegistryScope

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `assignment_ids` | list of `Id` values | Required, non-null | At least one item; items must be unique. |
| `cohort_ids` | list of `Id` values | Required, non-null | At least one item; items must be unique. |

#### SubmissionFile

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `file_id` | `Id` | Required, non-null | Opaque file identifier used by evidence spans. |
| `path` | `SafePath` | Required, non-null | Safe relative path with no leading slash and no traversal segment. |
| `media_type` | one of `text`, `code`, or `mixed` | Required, non-null | Declared file media type. |
| `content_base64` | non-empty base64 string decoding to raw file bytes | Required, non-null | Immutable raw file content of record. |
| `content_sha256` | `Sha256` | Required, non-null | SHA-256 of the raw file bytes. |

#### SubmissionInput

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `submission_id` | `Id` | Required, non-null | Opaque submission identifier. |
| `author_key` | `Id` | Optional, non-null when present | Opaque author key used only for grouping, split, and audit logic, never as a model feature. |
| `files` | list of `SubmissionFile` | Required, non-null | At least one file. |

#### CandidateIndexSpec

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `version` | `Id` | Required, non-null | Approximate or candidate index version. |
| `parameters` | `ScalarMap` | Required, non-null | Recorded index parameters. |

#### CandidatePolicy

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `signals` | list whose items are one of `exact_hash`, `lexical_fingerprint`, or `encoder_retrieval` | Required, non-null | At least two items; items must be unique. |
| `budget_pair_ceiling` | integer of at least 0, or null | Required, nullable | Maximum number of pairs to evaluate; null only when the blocking policy bounds the set without a numeric ceiling. |
| `blocking_policy_version` | `Id` | Required, non-null | Version of the deterministic blocking policy. |
| `approximate_index` | `CandidateIndexSpec`, or null | Required, nullable | Approximate index version and parameters, or null when exact. |

#### SharedSource

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `registry_id` | `Id` | Required, non-null | Authorized shared-source registry identifier. |
| `provenance` | one of `starter_file`, `template`, `licensed_snippet`, `common_library`, or `approved_prior_example` | Required, non-null | Registry provenance category. |
| `scope` | `RegistryScope` | Required, non-null | Authorized registry scope. |
| `files` | list of `SubmissionFile` | Required, non-null | At least one registry file. |

#### PermittedCollaboration

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `group_id` | `Id` | Required, non-null | Authorized collaboration group identifier. |
| `submission_ids` | list of `Id` values | Required, non-null | At least two items; items must be unique. |

#### RunManifest

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `schema_version` | `Id` | Required, non-null | Manifest schema version. |
| `policy_version` | `Id` | Required, non-null | Run policy version. |
| `run_id` | `Id` | Required, non-null | Opaque run identifier. |
| `cohort_id` | `Id` | Required, non-null | Authorized cohort identifier. |
| `assignment_id` | `Id` | Required, non-null | Assignment identifier. |
| `scope` | `ComparisonScope` | Required, non-null | Declared comparison scope. |
| `mode` | `Mode` | Required, non-null | Run comparison mode. |
| `candidate_policy` | `CandidatePolicy`, or null | Required, nullable | Must be a `CandidatePolicy` object when `mode` is `candidate`; must be null when `mode` is `exhaustive`. |
| `languages` | list of non-empty strings | Optional, non-null when present | Declared language tags for stratification and calibration support. |
| `shared_sources` | list of `SharedSource` | Optional, non-null when present | Authorized known shared-source registry entries. |
| `permitted_collaboration` | list of `PermittedCollaboration` | Optional, non-null when present | Declared permitted-collaboration groups. |

#### SharedSourceSummary

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `registry_id` | `Id` | Required, non-null | Shared-source registry identifier. |
| `provenance` | one of `starter_file`, `template`, `licensed_snippet`, `common_library`, or `approved_prior_example` | Required, non-null | Registry provenance category. |
| `scope` | `RegistryScope` | Required, non-null | Authorized registry scope. |
| `file_count` | integer of at least 1 | Required, non-null | Number of registry files; summary only, with no files or content bytes. |

#### ManifestSummary

Response-only; never accepted as a request body.

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `schema_version` | `Id` | Required, non-null | Manifest schema version. |
| `policy_version` | `Id` | Required, non-null | Run policy version. |
| `run_id` | `Id` | Required, non-null | Opaque run identifier. |
| `cohort_id` | `Id` | Required, non-null | Authorized cohort identifier. |
| `assignment_id` | `Id` | Required, non-null | Assignment identifier. |
| `scope` | `ComparisonScope` | Required, non-null | Declared comparison scope. |
| `mode` | `Mode` | Required, non-null | Run comparison mode. |
| `candidate_policy` | `CandidatePolicy`, or null | Required, nullable | Same mode and `candidate_policy` invariants as `RunManifest`: non-null object in `candidate` mode, null in `exhaustive` mode. |
| `languages` | list of non-empty strings | Optional, non-null when present | Declared language tags. |
| `shared_sources` | list of `SharedSourceSummary` | Optional, non-null when present | Shared-source summaries only. |
| `permitted_collaboration` | list of `PermittedCollaboration` | Optional, non-null when present | Declared permitted-collaboration groups. |

`ManifestSummary` contains no shared-source files, `content_base64`, content hashes, or other raw bytes.

#### RunCreateRequest

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `manifest` | `RunManifest` | Required, non-null | Run manifest declaration. |
| `submissions` | list of `SubmissionInput` | Required, non-null | At least one item; `submission_id` values must be unique. Pair identity is unordered over submission IDs and independent of array order. |

#### RunAccepted

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `run_id` | `Id` | Required, non-null | Accepted run identifier. |
| `status` | constant literal `accepted` | Required, non-null | Acceptance status. |

#### ReasonCode

Allowed values are `blocking`, `budget`, `invalid_content`, `excluded_scope`, `unsupported_media`, and `other`.

#### ExclusionReason

Allowed values are `invalid_content`, `unsupported_media`, `excluded_scope`, and `other`.

#### ExclusionEntry

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `submission_id` | `Id` | Required, non-null | Excluded submission identifier. |
| `file_id` | `Id`, or null | Required, nullable | Null when the exclusion applies to the whole submission. |
| `path` | `SafePath`, or null | Required, nullable | Null when the exclusion applies to the whole submission. |
| `reason` | `ExclusionReason` | Required, non-null | Exclusion category. |
| `code` | `Code` | Required, non-null | Machine-readable detail code. |

An `ExclusionEntry` carries only the listed closed fields; the Core exclusion message is never copied.

#### ExclusionLedger

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `items` | list of `ExclusionEntry` | Required, non-null | Exclusion entries. |
| `total` | integer of at least 0 | Required, non-null | Must equal the number of items. |

The ledger is closed and carries only the listed fields.

#### CoverageBreakdown

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `blocking` | integer of at least 0 | Required, non-null | Count of pairs not evaluated due to blocking. |
| `budget` | integer of at least 0 | Required, non-null | Count of pairs not evaluated due to budget. |
| `invalid_content` | integer of at least 0 | Required, non-null | Count of pairs not evaluated due to invalid content. |
| `excluded_scope` | integer of at least 0 | Required, non-null | Count of pairs not evaluated due to excluded scope. |
| `unsupported_media` | integer of at least 0 | Required, non-null | Count of pairs not evaluated due to unsupported media. |
| `other` | integer of at least 0 | Required, non-null | Count of pairs not evaluated for other reasons. |

The sum of the six counts must equal `CoverageLedger.not_evaluated_pairs`.

#### CoverageInclusion

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `rule_version` | `Id` | Required, non-null | Coverage inclusion rule version. |
| `rules` | list of strings | Required, non-null | At least one inclusion rule string. |
| `enumeration` | closed object with required fields `endpoint` and `query` | Required, non-null | Authorized way to enumerate missing coverage. |

Within `enumeration`, `endpoint` is the constant literal `/api/v1/runs/{run_id}/pairs`, and `query` is a closed object with required field `status` having the constant literal value `not_evaluated`.

#### CandidateRecall

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `status` | one of `not_applicable`, `estimated`, or `unknown` | Required, non-null | Recall reporting status. |
| `method_version` | `Id` | Required, non-null | Recall method version; required in every status, including `unknown`. |
| `estimate` | `Unit`, or null | Required, nullable | Recall estimate; non-null and numeric only when `status` is `estimated`. |
| `uncertainty` | `UncertaintyInterval`, or null | Required, nullable | Recall uncertainty; non-null only when `status` is `estimated`. |
| `blind_spots` | list of strings | Required, non-null | Known blind spots; required in every status, including `unknown`, and an empty list when none are known. |

When `status` is `estimated`, `estimate` is a number and `uncertainty` is an object; when `status` is `not_applicable` or `unknown`, both are null. For exhaustive mode `status` is `not_applicable`; for candidate mode `status` is `estimated` or `unknown`.

#### CoverageLedger

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `mode` | `Mode` | Required, non-null | Run comparison mode. |
| `scope` | `ComparisonScope` | Required, non-null | Declared comparison scope. |
| `coverage_complete` | boolean | Required, non-null | True only when mode is exhaustive, `not_evaluated_pairs` is zero, `partial_pairs` is zero, and `approximate_index` is null. |
| `incomplete_coverage` | boolean | Required, non-null | True when `not_evaluated_pairs` is positive, `partial_pairs` is positive, `approximate_index` is non-null, or mode is `candidate`. |
| `eligible_pairs` | integer of at least 0 | Required, non-null | Count of eligible unordered pairs in the declared scope. |
| `candidate_pairs` | integer of at least 0 | Required, non-null | Count of nominated candidate pairs; equals `eligible_pairs` in exhaustive mode. |
| `evaluated_pairs` | integer of at least 0 | Required, non-null | Includes `partial_pairs`; counts pairs with status `evaluated` or `partial`. |
| `partial_pairs` | integer of at least 0 | Required, non-null | Subset of `evaluated_pairs` with `PairRecord.status` value `partial`. |
| `not_evaluated_pairs` | integer of at least 0 | Required, non-null | Counts pairs with status `not_evaluated`; `evaluated_pairs` plus `not_evaluated_pairs` equals `eligible_pairs`. |
| `not_evaluated_by_reason` | `CoverageBreakdown` | Required, non-null | Breakdown of not-evaluated pairs; partial pairs are not counted here. |
| `inclusion` | `CoverageInclusion` | Required, non-null | Inclusion rules and missing-coverage enumeration. |
| `candidate_recall` | `CandidateRecall` | Required, non-null | Candidate recall status and disclosure. |
| `approximate_index` | `CandidateIndexSpec`, or null | Required, nullable | Approximate index version and parameters; null for exact exhaustive runs. |

Invariants: `partial_pairs` is at most `evaluated_pairs`; `eligible_pairs` equals `evaluated_pairs` plus `not_evaluated_pairs`; the sum of values in `not_evaluated_by_reason` equals `not_evaluated_pairs`. Partial pairs are evaluated for coverage counting but carry status `partial` and non-empty `reason_codes`, are enumerable via `listRunPairs` with `status` value `partial`, and are not enumerated when `status` is `not_evaluated`. In exhaustive mode `approximate_index` is null and `candidate_recall.status` is `not_applicable`; in exhaustive mode `incomplete_coverage` is true when either `not_evaluated_pairs` or `partial_pairs` is positive. In candidate mode `incomplete_coverage` is true and `candidate_recall.status` is `estimated` or `unknown`.

#### EncoderVersion

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `encoder_id` | `Id` | Required, non-null | Single shared encoder identifier used for both text and code. |
| `artifact_id` | `Id`, or null | Required, nullable | Pinned artifact identifier or stub identifier. |
| `artifact_sha256` | `Sha256`, or null | Required, nullable | SHA-256 of the pinned artifact when present. |
| `preprocessing_version` | `Id` | Required, non-null | Encoder preprocessing version. |
| `pooling` | `Id` | Required, non-null | Pooling identifier. |
| `version` | `Id` | Required, non-null | Encoder version. |

#### TokenizerVersion

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `tokenizer_id` | `Id` | Required, non-null | Tokenizer identifier. |
| `revision` | `Id` | Required, non-null | Tokenizer revision. |

#### NormalizationVersion

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `view_id` | `Id` | Required, non-null | Normalization view identifier. |
| `version` | `Id` | Required, non-null | Normalization view version. |

#### ChunkingVersion

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `version` | `Id` | Required, non-null | Chunking version. |
| `filter_version` | `Id` | Required, non-null | Tiny and boilerplate filtering version. |
| `parameters` | `ScalarMap` | Required, non-null | Chunking parameters. |

#### CalibrationVersion

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `calibration_id` | `Id` | Required, non-null | Calibration identifier. |
| `version` | `Id` | Required, non-null | Calibration version. |
| `target` | constant literal `copying_positive` | Required, non-null | Calibration target label. |
| `reference_population` | `Id` | Required, non-null | Reference population identifier. |
| `base_rate` | `Unit`, or null | Required, nullable | Base-rate assumption when available. |

#### ThresholdVersion

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `policy_id` | `Id` | Required, non-null | Threshold policy identifier. |
| `version` | `Id` | Required, non-null | Threshold policy version. |

#### RuntimeEnvironment

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `summary` | `Id` | Required, non-null | Runtime environment summary. |
| `offline` | boolean | Required, non-null | Whether processing runs offline. |
| `external_processing_authorized` | boolean | Required, non-null | True only when external processing is explicitly authorized and policy-gated. |

#### VersionManifest

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `input_snapshot_sha256` | `Sha256` | Required, non-null | Input snapshot content hash. |
| `pipeline_version` | `Id` | Required, non-null | Pipeline version. |
| `encoder` | `EncoderVersion` | Required, non-null | Encoder provenance. |
| `tokenizer` | `TokenizerVersion` | Required, non-null | Tokenizer provenance. |
| `normalization_versions` | list of `NormalizationVersion` | Required, non-null | At least one normalization view version. |
| `chunking_version` | `ChunkingVersion` | Required, non-null | Chunking provenance. |
| `candidate_index` | `CandidateIndexSpec`, or null | Required, nullable | Candidate index provenance, or null when not applicable. |
| `calibration_version` | `CalibrationVersion` | Required, non-null | Calibration provenance. |
| `threshold_version` | `ThresholdVersion` | Required, non-null | Threshold provenance. |
| `config_version` | `Id` | Required, non-null | Configuration version. |
| `random_seed` | integer | Required, non-null | Deterministic random seed. |
| `runtime_environment` | `RuntimeEnvironment` | Required, non-null | Runtime environment summary. |

#### SupportScope

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `in_domain` | boolean | Required, non-null | Applicability domain of the calibration support. |
| `support_count` | integer of at least 0 | Required, non-null | Calibration-split support for the matching stratum. |
| `modality` | `Id` | Required, non-null | Modality stratum. |
| `language` | `Id` | Required, non-null | Language stratum. |
| `length_regime` | `Id` | Required, non-null | Length regime stratum. |
| `cohort_size_regime` | `Id` | Required, non-null | Cohort-size regime stratum. |
| `assignment_family` | `Id` | Required, non-null | Assignment family stratum. |

#### RiskAssessment

`RiskAssessment` is a discriminated DTO whose `status` field selects exactly one of three closed variants: `CalibratedRiskAssessment` for `calibrated`, `UncalibratedRiskAssessment` for `uncalibrated`, and `FullyExplainedRiskAssessment` for `fully_explained`.

##### CalibratedRiskAssessment

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `status` | constant literal `calibrated` | Required, non-null | Calibrated variant selector. |
| `ordinal_score` | `Unit` | Required, non-null | Ordinal review priority, not a probability. |
| `review_priority_band` | one of `high`, `medium`, or `low` | Required, non-null | Review priority band. |
| `calibration_version` | `Id` | Required, non-null | Calibration version. |
| `threshold_version` | `Id` | Required, non-null | Threshold version. |
| `copying_positive_likelihood` | `Unit` | Required, non-null | Calibrated likelihood of the declared `copying_positive` target label. |
| `uncertainty` | `RiskUncertainty`: either `UncertaintyInterval` or `UncertaintyBand` | Required, non-null | Numeric interval or band uncertainty. |
| `target` | constant literal `copying_positive` | Required, non-null | Calibration target label. |
| `reference_population` | `Id` | Required, non-null | Reference population identifier. |
| `base_rate` | `Unit` | Required, non-null | Base-rate assumption. |
| `support_scope` | `SupportScope` | Required, non-null | Calibration applicability support; `in_domain` must be true and `support_count` must be at least 1. |
| `caveats` | list of strings | Required, non-null | Caveats for the assessment. |

##### UncalibratedRiskAssessment

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `status` | constant literal `uncalibrated` | Required, non-null | Uncalibrated variant selector. |
| `ordinal_score` | `Unit` | Required, non-null | Ordinal score only; no numeric probability. |
| `review_priority_band` | one of `high`, `medium`, or `low` | Required, non-null | Review priority band. |
| `calibration_version` | `Id` | Required, non-null | Calibration version. |
| `threshold_version` | `Id` | Required, non-null | Threshold version. |
| `copying_positive_likelihood` | null | Required, nullable | Must be present as null. |
| `uncertainty` | null | Required, nullable | Must be present as null. |
| `target` | null | Required, nullable | Must be present as null. |
| `reference_population` | null | Required, nullable | Must be present as null. |
| `base_rate` | null | Required, nullable | Must be present as null. |
| `support_scope` | `SupportScope` | Required, non-null | Calibration applicability support; `in_domain` must be false or `support_count` must be 0. |
| `caveats` | list of strings | Required, non-null | At least one caveat explaining why the assessment is uncalibrated. |

##### FullyExplainedRiskAssessment

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `status` | constant literal `fully_explained` | Required, non-null | Fully explained variant selector. |
| `ordinal_score` | null | Required, nullable | Must be present as null; no risk score. |
| `review_priority_band` | constant literal `explained` | Required, non-null | Explained band; no copying-positive risk band is emitted. |
| `calibration_version` | `Id` | Required, non-null | Calibration version. |
| `threshold_version` | `Id` | Required, non-null | Threshold version. |
| `copying_positive_likelihood` | null | Required, nullable | Must be present as null. |
| `uncertainty` | null | Required, nullable | Must be present as null. |
| `target` | null | Required, nullable | Must be present as null. |
| `reference_population` | null | Required, nullable | Must be present as null. |
| `base_rate` | null | Required, nullable | Must be present as null. |
| `support_scope` | `SupportScope`, or null | Required, nullable | Applicability support when available, or null. |
| `caveats` | list of strings | Required, non-null | At least one caveat explaining the alternative explanation. |

Risk variant semantics: calibrated means in-domain support with positive `support_count`, numeric interval or band uncertainty, and a calibrated copying-positive likelihood; uncalibrated means ordinal score only, never a numeric probability, with caveats explaining why; fully explained means no risk score, all score and probability fields null, band `explained`, and no copying-positive risk band. Generated OpenAPI enforces the variant-specific `support_scope` constraints contextually on `CalibratedRiskAssessment` (`in_domain` true and `support_count` at least 1) and `UncalibratedRiskAssessment` (`in_domain` false or `support_count` 0); Rust serialization and deserialization both reject assessments that violate them.

#### RawSimilarity

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `overall` | `Unit` | Required, non-null | Overall raw similarity observation. |
| `localized_strength` | `Unit` | Required, non-null | Localized match strength observation. |
| `matched_coverage_left` | `Unit` | Required, non-null | Matched coverage on the left submission. |
| `matched_coverage_right` | `Unit` | Required, non-null | Matched coverage on the right submission. |
| `measure_version` | `Id` | Required, non-null | Similarity measure version. |

#### CohortRelative

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `baseline_id` | `Id` | Required, non-null | Baseline identifier. |
| `baseline_kind` | one of `cohort_empirical`, `pooled_prior`, or `template_aware_prior` | Required, non-null | Baseline category. |
| `robust_z` | number, or null | Required, nullable | Robust cohort-relative z measure when available. |
| `percentile` | number from 0 through 100 inclusive, or null | Required, nullable | Cohort percentile when available. |
| `small_cohort_caveat` | boolean | Required, non-null | Whether the small-cohort caveat applies. |
| `contaminated_fallback` | boolean | Required, non-null | Whether a contaminated-baseline fallback was used. |
| `caveats` | list of strings | Required, non-null | Cohort-relative caveats. |

When `small_cohort_caveat` is true, `percentile` must be null.

#### AlternativeExplanation

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `flag` | one of `shared_source`, `template_or_starter`, `common_library`, `boilerplate`, `permitted_collaboration`, or `repeated_across_cohort` | Required, non-null | Alternative explanation category. |
| `confidence` | `Unit` | Required, non-null | Confidence in the alternative explanation. |
| `cited_registry_id` | `Id`, or null | Required, nullable | Non-null only when citing a registry entry. |
| `summary` | `Id` | Required, non-null | Brief explanation summary. |

#### EvidenceSpan

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `side` | one of `left` or `right` | Required, non-null | Submission side of the evidence span. |
| `file_id` | `Id` | Required, non-null | File identifier within the side. |
| `content_sha256` | `Sha256` | Required, non-null | SHA-256 of the immutable raw file bytes. |
| `start_byte` | integer of at least 0 | Required, non-null | Zero-based inclusive start byte offset in the raw file. |
| `end_byte` | integer of at least 1 | Required, non-null | Zero-based exclusive end byte offset in the raw file. |
| `byte_length` | integer of at least 1 | Required, non-null | Byte length of the span. |
| `excerpt_sha256` | `Sha256` | Required, non-null | SHA-256 of the exact raw excerpt. |
| `excerpt_length` | integer of at least 1 | Required, non-null | Byte length of the exact raw excerpt. |
| `location_status` | one of `available` or `unavailable` | Required, non-null | Whether line and column locations are available. |
| `line_start` | integer of at least 1, or null | Required, nullable | One-based start line when location is available. |
| `column_start` | integer of at least 1, or null | Required, nullable | One-based start column when location is available. |
| `line_end` | integer of at least 1, or null | Required, nullable | One-based end line when location is available. |
| `column_end` | integer of at least 1, or null | Required, nullable | One-based end column when location is available. |
| `view_id` | `Id` | Required, non-null | Normalization view identifier. |
| `chunk_id` | `Id` | Required, non-null | Chunk identifier. |

Invariants: `start_byte` must be less than `end_byte`; `end_byte` must be at most the raw file byte length; `byte_length` must equal `end_byte` minus `start_byte`; `excerpt_length` must equal the byte length of the exact raw excerpt. When `location_status` is `available`, all four line and column fields are non-null integers of at least 1; when `location_status` is `unavailable`, all four are null.

#### EvidenceMatch

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `evidence_id` | `Id` | Required, non-null | Evidence identifier. |
| `left` | `EvidenceSpan` | Required, non-null | Left-side raw evidence span. |
| `right` | `EvidenceSpan` | Required, non-null | Right-side raw evidence span. |
| `match_strength` | `Unit` | Required, non-null | Match strength observation. |
| `boilerplate_annotation` | one of `none`, `shared_source`, `template_or_starter`, `common_library`, or `boilerplate` | Required, non-null | Boilerplate or shared-source annotation. |
| `cited_registry_id` | `Id`, or null | Required, nullable | Registry identifier when citing an authorized registry entry. |
| `is_top_evidence` | boolean | Required, non-null | Whether this is top evidence. |

#### VerifiedEvidenceSpan

Has all fields and invariants of `EvidenceSpan`, plus:

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `excerpt_base64` | non-empty base64 string decoding to the exact raw excerpt bytes | Required, non-null | Server-verified and authorized excerpt returned only in `PairDetail` evidence. |

Invariant: before emission, the server verifies that the base64-decoded bytes equal the immutable raw bytes in the half-open byte range beginning at `start_byte` and ending at `end_byte` under `content_sha256`, that their byte length equals `excerpt_length`, and that their SHA-256 equals `excerpt_sha256`.

#### VerifiedEvidenceMatch

Has all fields and invariants of `EvidenceMatch`, except that `left` and `right` are each `VerifiedEvidenceSpan` instead of `EvidenceSpan`.

#### Disposition

Allowed values are `copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, and `uncertain`.

#### PairReviewRequest

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `disposition` | `Disposition` | Required, non-null | Reviewer disposition from the REQ-027 ontology. |
| `rationale` | string from 1 through 4000 characters | Required, non-null | Reviewer rationale. |
| `supporting_evidence_ids` | list of `Id` values | Required, non-null | Items must be unique. |
| `definition_version` | `Id` | Required, non-null | Label definition version. |

#### PairReview

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `review_id` | `Id` | Required, non-null | Review identifier. |
| `run_id` | `Id` | Required, non-null | Run identifier. |
| `pair_id` | `Id` | Required, non-null | Pair identifier. |
| `disposition` | `Disposition` | Required, non-null | Reviewer disposition from the REQ-027 ontology. |
| `rationale` | string from 1 through 4000 characters | Required, non-null | Reviewer rationale. |
| `supporting_evidence_ids` | list of `Id` values | Required, non-null | Items must be unique. |
| `definition_version` | `Id` | Required, non-null | Label definition version. |
| `reviewer_id` | `Id` | Required, non-null | Authenticated reviewer subject from the Bearer token, recorded in the audit trail. |
| `reviewed_at` | `Timestamp` | Required, non-null | Review timestamp. |
| `advisory_only` | constant literal `true` | Required, non-null | Review is advisory only and triggers no automatic consequence. |

#### PairRecord

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `pair_id` | `Id` | Required, non-null | Deterministic identifier derived from scope and unordered submission IDs. |
| `left_submission_id` | `Id` | Required, non-null | Left submission identifier. |
| `right_submission_id` | `Id` | Required, non-null | Right submission identifier. |
| `scope` | `ComparisonScope` | Required, non-null | Comparison scope. |
| `mode` | `Mode` | Required, non-null | Run mode. |
| `status` | `PairStatus` | Required, non-null | Pair evaluation status. |
| `reason_codes` | list of `ReasonCode` | Required, non-null | Items must be unique. |
| `raw_similarity` | `RawSimilarity`, or null | Required, nullable | Raw similarity observation. |
| `cohort_relative` | `CohortRelative`, or null | Required, nullable | Cohort-relative observation. |
| `calibrated_risk` | `RiskAssessment`, or null | Required, nullable | Calibrated, uncalibrated, or fully explained risk assessment. |
| `alternative_explanations` | list of `AlternativeExplanation` | Required, non-null | Alternative explanation flags. |
| `fully_explained` | boolean | Required, non-null | True when shared source or permitted collaboration fully explains the evidence. |
| `evidence_count` | integer of at least 0 | Required, non-null | Number of evidence entries. |
| `review_status` | one of `unreviewed` or `reviewed` | Required, non-null | Review state. |
| `versions` | `VersionManifest` | Required, non-null | Version provenance. |

Invariants: when `status` is `not_evaluated`, `raw_similarity`, `cohort_relative`, and `calibrated_risk` are null; `alternative_explanations` is empty; `fully_explained` is false; `evidence_count` is 0; `reason_codes` is non-empty; and `PairDetail.evidence` is empty. Such pairs are never low risk and carry no fabricated evidence. When `status` is `evaluated` or `partial`, `raw_similarity`, `cohort_relative`, and `calibrated_risk` are non-null. When `status` is `partial`, `reason_codes` is non-empty; some content was evaluated while excluded files are recorded in the run exclusion ledger and never represented as low risk. `fully_explained` is true if and only if `calibrated_risk.status` is `fully_explained`; fully explained pairs carry no risk score and are excluded from the `review_queue` view.

#### PairDetail

Has all fields and invariants of the list-only `PairRecord`, plus required non-null `evidence` and `reviews`, with `evidence` containing `VerifiedEvidenceMatch` entries. `PairRecord` is emitted only as the list-item schema and omits `evidence` and `reviews`:

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `evidence` | list of `VerifiedEvidenceMatch` | Required, non-null | Verified, authorized evidence matches. |
| `reviews` | list of `PairReview` | Required, non-null | Recorded review history. |

`excerpt_base64` is returned only here, only to an authorized caller, and only after the server verifies the exact raw excerpt against immutable bytes, offsets, length, and hashes.

#### PairPage

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `items` | list of `PairRecord` | Required, non-null | Pair list items; never include evidence, reviews, or `excerpt_base64`. |
| `next_cursor` | `Id`, or null | Required, nullable | Cursor for the next page, or null when no next page exists. |
| `page_size` | integer from 1 through 200 inclusive | Required, non-null | Page size. |
| `view` | `View` | Required, non-null | Requested view. |
| `ordering` | closed object with required non-null fields `by` and `tie_breaker` | Required, non-null | Deterministic ordering description. |
| `coverage_caveats` | list of strings | Required, non-null | Coverage warnings for the run; present on every page. |

Within `ordering`, `by` is one of `review_priority` or `pair_id`, and `tie_breaker` is the constant literal `pair_id`.

#### RunDetail

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `run_id` | `Id` | Required, non-null | Run identifier. |
| `state` | one of `accepted`, `running`, `completed`, or `failed` | Required, non-null | Asynchronous run lifecycle state. |
| `manifest` | `ManifestSummary` | Required, non-null | Response-only manifest summary; no shared-source files or content bytes. |
| `coverage` | `CoverageLedger`, or null | Required, nullable | Run coverage ledger; null while state is `accepted` or `running`. |
| `exclusions` | `ExclusionLedger` | Required, non-null | File exclusion ledger. |
| `versions` | `VersionManifest` | Required, non-null | Version provenance. |
| `failure` | `ErrorResponse`, or null | Optional, nullable | Failure detail when the run failed. |
| `created_at` | `Timestamp` | Required, non-null | Creation timestamp. |
| `updated_at` | `Timestamp` | Required, non-null | Last update timestamp. |

Invariants: when `state` is `accepted` or `running`, `coverage` is null and pending-run coverage is not fabricated; when `state` is `completed`, `coverage` is non-null; when `state` is `failed`, `coverage` may be null or partial coverage and `failure` may be present. `manifest` never echoes submission files or shared-source content bytes.

### Future pre-promotion DTO delta (protocol-delta contract version)

This section is normative only for the pre-promotion protocol-delta contract version; it is not part of the present scaffold's DTO definitions, generated schema, or runtime. The current scaffold remains unchanged. After this version is implemented, availability remains two live operations and six contract-only declarations until the M4 gate, and the availability-only promotion at M4 changes only operation availability and contract version metadata while retaining these delta DTOs unchanged. The delta consists of `ErrorResponse.error.diagnostic` (`ErrorDiagnostic`, defined above) and the following typed field changes required for a lossless Core-to-server handoff:

| DTO / field | Current scaffold | Pre-promotion protocol-delta change |
|---|---|---|
| `ErrorResponse.error.diagnostic` | absent | Optional non-null `ErrorDiagnostic`; required on `500` with `internal_error` or `core_output_invalid` and on persisted failed-run failures using those codes; omitted on all `4xx` responses. |
| `PairRecord.calibrated_risk`, `PairRecord.fully_explained` | `evaluated`/`partial` require non-null `calibrated_risk`; `fully_explained` is true iff `calibrated_risk.status == fully_explained` | For `evaluated`/`partial`, `raw_similarity` and `cohort_relative` remain required non-null, while `calibrated_risk` remains required nullable and MAY be null when no risk estimate is produced (missing required scoring signal or fully explained). `fully_explained` is true iff Core `ExplanationStatus::FullyExplained`; when true, `calibrated_risk` is null or a no-score `FullyExplainedRiskAssessment`, and the pair carries no copying-positive risk or band. `not_evaluated` remains all null/empty as defined above. |
| `CalibratedRiskAssessment.review_priority_band`, `UncalibratedRiskAssessment.review_priority_band` | Required non-null fixed `high`/`medium`/`low` | Optional, nullable non-empty `Id` label assigned by the versioned threshold policy; omitted or null when no band is assigned because no threshold artifact is supplied or the pair's risk scale has no declared threshold. Band labels are not restricted to `high`/`medium`/`low`; priority order comes from the threshold policy. |
| `FullyExplainedRiskAssessment.review_priority_band` | Required constant `explained` | Optional, nullable; omitted or null when no band is assigned; if present, must be the literal `explained`; no copying-positive band. |
| `PairPage` review-priority ordering (fields unchanged) | Ordered by fixed calibrated priority and band policy | `review_queue`/`review_priority` follows the frozen Core deterministic total ranking: first, pairs with a band precede unbanded pairs, ordered by threshold-policy band priority highest first; second, within the same band or unbanded group, risk scale rank compares in the fixed order `calibrated` before `uncalibrated` before unscored missing-required-signal before fully explained, and risk values compare only within the same calibrated or uncalibrated scale with no cross-scale numeric comparison; third, `localized_strength` descending, bilateral minimum matched coverage descending with unavailable last, and `pair_id` ascending. `PairPage.ordering` fields remain `by` (`review_priority` or `pair_id`) and `tie_breaker` (`pair_id`). |
| `ExclusionEntry` | `submission_id` required non-null | Replace `submission_id` with required non-null `owner_kind` (`submission` or `shared_source`) and required non-null `owner_id` `Id`; keep required nullable `file_id` and `path`, required `reason`, and required `code`. Core `Exclusion` typed owner maps losslessly (`shared_source` owner ID is the registry ID); owner identity never requires a submission ID; order entries by `owner_kind`, `owner_id`, `file_id` with null last, `path` with null last, `reason`, `code`. Entries remain redacted. |
| `EvidenceSpan`, `VerifiedEvidenceSpan` | Required non-null `view_id` and `chunk_id` | Add required non-null `provenance` one of `chunk` or `exact_file`; make `view_id` and `chunk_id` required nullable: non-null when `provenance` is `chunk`, present as null when `provenance` is `exact_file`. `exact_file` represents byte-identical nonempty file-pair evidence using full-file half-open raw offsets `[0, file byte length)`, full-file excerpt SHA-256 and length, and location `available` or `unavailable`; it never invents a chunk ID or view ID, resolves by side owner plus `file_id` plus `content_sha256`, and an empty byte-identical file emits no span. |
| `EvidenceMatch.match_strength`, `VerifiedEvidenceMatch.match_strength` | `Unit` | Positive integer of at least 1: normalized nonspace scalar run length for `provenance: chunk` exact matching runs, or matched raw file byte length for `provenance: exact_file` file pairs. |
| `VersionManifest` | No scorer, analysis-context, or replay provenance | Add required non-null `replay_provenance` of type `ReplayProvenance` defined below; loaded artifact identities and effective analysis context bind to verified replay provenance separately from `input_snapshot_sha256`. Existing version fields remain. |

New named DTOs defined only by this future delta:

| New DTO | Definition |
|---|---|
| `AnalysisContextProvenance` | Closed object with required non-null `version` of type `Id` and required non-null `sha256` of type `Sha256`. `version` is the effective analysis-context digest domain identifier (v1 `homework-detector/analysis-context/v1`); `sha256` uses the same domain-separated framed SHA-256 encoding, canonical field order, and UTF-8 byte ordering as snapshot framing over effective analysis context—run/assignment/cohort scope and trusted membership, collaboration groups and membership, declared language tags, in-scope shared-source provenance and scope, normalization/chunking/filtering versions, candidate mode/signals/policy/index parameters/budget/blocking policy, configuration version and seed, pipeline/handoff/runtime versions, and any other output-affecting analysis input—excluding content bytes and itself. |
| `LoadedArtifact` | Closed object with required non-null `role` one of `encoder`, `scorer`, `calibration`, or `threshold`; required non-null `artifact_id` of type `Id`; required non-null `artifact_sha256` of type `Sha256`; and required non-null `version` of type `Id`. |
| `ReplayProvenance` | Closed object with required non-null `context` of type `AnalysisContextProvenance`; required non-null `artifacts` list of `LoadedArtifact` with at least two items, unique roles including both `encoder` and `scorer`, and `calibration` and/or `threshold` present exactly when those artifacts are loaded, ordered canonically as `encoder`, `scorer`, `calibration`, `threshold`; and required non-null `replay_provenance_sha256` of type `Sha256`, a domain-separated framed SHA-256 binding the verified `input_snapshot_sha256`, the complete `VersionManifest`, `context.sha256`, and the sorted loaded artifact identities, excluding itself and distinct from both the snapshot and context digests. |

In the pre-promotion delta, missing required encoder/scorer artifact identity or hash, missing analysis-context or replay provenance, or mismatch with actually loaded artifacts fails before scoring or fails the run with `core_output_invalid` `version_incomplete`; the server never fabricates artifact identities/hashes, band labels, band values, or chunk IDs. In the current scaffold, generated OpenAPI omits all future delta fields and `ErrorDiagnostic`; once the delta is implemented, its schema is retained unchanged through availability-only promotion.

## Generated OpenAPI schema shape

The generated OpenAPI 3.1 document represents the data model above with this shape:

- Every named DTO and shared type is emitted once under `components.schemas` using its exact name, including `Id`, `Sha256`, `Unit`, `Timestamp`, `Code`, `SafePath`, `Mode`, `PairStatus`, `View`, `UncertaintyInterval`, `UncertaintyBand`, `RiskUncertainty`, `Disposition`, `ReasonCode`, `ExclusionReason`, and every named object; `ErrorDiagnostic` and the future delta's `AnalysisContextProvenance`, `LoadedArtifact`, and `ReplayProvenance` are emitted only from the pre-promotion protocol-delta version onward as stated below. Fields reference shared schemas by reference rather than duplicating definitions.
- Closed object schemas reject additional properties and list every non-optional property as required, including properties that are required and nullable. Optional properties are not listed as required. Nullable properties allow null in addition to their declared value domain using OpenAPI 3.1 null typing while remaining required when they are not optional.
- In the current scaffold build, `ErrorResponse.error` contains only its existing members and `ErrorDiagnostic` is not present in `components.schemas`. The pre-promotion protocol-delta contract version adds the optional non-null `diagnostic` property referencing the closed `ErrorDiagnostic` schema, emits `ErrorDiagnostic` under `components.schemas`, and applies the future DTO delta defined under Future pre-promotion DTO delta (optional risk/bands, typed exclusion owners, exact-file evidence provenance without chunk IDs, positive-integer strengths, and replay artifact/context provenance); the later availability-only promotion changes only operation availability and contract version metadata and retains those delta schemas unchanged.
- `RiskAssessment` is emitted as a tagged discriminated schema whose discriminator is the `status` field and maps `calibrated` to `CalibratedRiskAssessment`, `uncalibrated` to `UncalibratedRiskAssessment`, and `fully_explained` to `FullyExplainedRiskAssessment`, each a closed variant schema. `RiskUncertainty` is represented by the closed schemas `UncertaintyInterval` and `UncertaintyBand`; `PairDetail` and `VerifiedEvidenceSpan` are emitted as closed schemas with explicit properties; no variant is an open map.
- `PairDetail` is emitted as its own closed object schema with the flattened `PairRecord` properties plus required `evidence` containing `VerifiedEvidenceMatch` entries and required `reviews` containing `PairReview` entries; list items use `PairRecord`, which omits `evidence` and `reviews`.
- `OpenApiDocument` is the only open document schema, allowing additional top-level document keys; `ScalarMap` is an open object whose additional properties permit string, number, or boolean values. All other domain objects reject additional properties.
- Enum values are exact string literals from this specification, including `Mode`, `PairStatus`, `View`, `Disposition`, `ReasonCode`, `ExclusionReason`, `RiskAssessment.status`, and current scaffold review priority bands (`high`, `medium`, `low`, `explained`; the pre-promotion delta uses policy-defined non-empty band labels and optionality), with no added aliases or case variants.
- Each operation object under its path and HTTP method carries `x-availability` with value `live` or `contract-only`; in the current scaffold exactly two operations have `live` and the six scoped operations have `contract-only`, and after approved REQ-063 promotion all eight have `live`. `components.securitySchemes` defines `bearerAuth` as HTTP bearer auth; only the six scoped operations declare the `bearerAuth` security requirement, and the two public operations declare none. Success and error responses reference their named schemas; `createRun` declares the `Location` header on `202`, and all six scoped operations declare the `WWW-Authenticate` header on `401`.
- `getHealth` returns `200` `HealthResponse`; `getOpenApiDocument` returns `200` `OpenApiDocument`; no operation or component is added outside this specification and the typed Rust `utoipa` declarations.

## Local acceptance details

### REQ-058 local checks (scaffold)

- `GET /api/v1/health` without a token returns `200` JSON whose only field is `status` with value `ok`, conforming to `HealthResponse`.
- `GET /api/v1/openapi.json` without a token returns `200` JSON conforming to `OpenApiDocument`; it is freshly generated in memory on every request from the typed Axum and utoipa declarations, is not cached and not read from disk, matches this specification's routes, schemas, security, and availability, and equals the JSON emitted on standard output by `cargo run --quiet --bin export-openapi` for the same build.
- `cargo run --quiet --bin export-openapi` emits only the generated OpenAPI 3.1 JSON document on standard output, with all eight operations and per-operation `x-availability` metadata, and exits; no JSON or YAML OpenAPI file is committed, cached, or written to disk.
- In the current scaffold phase, the generated document defines all eight operations and marks exactly the two live operations with `x-availability` value `live` and the six remaining operations with `x-availability` value `contract-only`; the six contract-only operations exist as typed Rust declarations only and are not mounted in the Axum router. After approved REQ-063 promotion, all eight operations have `x-availability` value `live` while remaining defined by the same typed declarations and schemas.
- In the current scaffold phase, requests to any contract-only operation or any undeclared route never return a successful response; they do not dispatch, simulate, or present contract-only behavior, and the server has no handler serving contract-only operations as live. After approved REQ-063 promotion, requests to undeclared routes still never return a successful response.
- The `--bind` CLI flag binds only loopback; optional `--web-dir` serves static non-API assets only and never changes `/api/` behavior or availability.
- Wire payload conformance: UTF-8 JSON, snake_case, closed domain objects rejecting unknown fields, opaque identifiers, lowercase 64-character hexadecimal SHA-256 hash fields, base64 raw file bytes, exact `exhaustive` and `candidate` modes, exact `evaluated`, `partial`, and `not_evaluated` statuses, and exact REQ-027 disposition values.
- Risk assessment schema conformance: `RiskAssessment.status` is one of `calibrated`, `uncalibrated`, or `fully_explained`; calibrated requires `support_scope.in_domain` true, `support_scope.support_count` of at least 1, non-null `copying_positive_likelihood`, and `uncertainty` as either `UncertaintyInterval` or `UncertaintyBand`; uncalibrated carries `ordinal_score` with null probability, uncertainty, target, reference, and base-rate fields and caveats; fully explained carries null score and probability fields, band `explained`, and no copying-positive risk band.
- Coverage and pending-run schema conformance: `CoverageLedger.partial_pairs` is a subset of `evaluated_pairs`, `evaluated_pairs` plus `not_evaluated_pairs` equals `eligible_pairs`, the sum of `not_evaluated_by_reason` equals `not_evaluated_pairs`, partial pairs are excluded from `not_evaluated` enumeration and counted as incomplete coverage, and `RunDetail.coverage` is null for `accepted` and `running` and non-null for `completed`.
- Response privacy schema conformance: `RunDetail.manifest` uses response-only `ManifestSummary` and `SharedSourceSummary` with no shared-source files or content bytes; `RunDetail.exclusions` is a redacted file exclusion ledger with no content, excerpts, hashes, offsets, or content-derived messages; `excerpt_base64` appears only as required verified fields on `PairDetail` evidence (`VerifiedEvidenceSpan` and `VerifiedEvidenceMatch`) and never in list items, errors, or other responses.
- Trusted authorization conformance: scope, cross-cohort approval, permitted-collaboration membership, and shared-source registry approval are resolved from trusted server-side records; request `cross_cohort_authorized` and manifest declarations are not authority; unbacked references within an authorized scope yield audited `422` `validation_failed` on `createRun`, only `createRun` declared scope outside token scope yields audited `403` `scope_denied`, and path resources absent or outside authorized scope yield concealed `404` `not_found` (with audited `403` `insufficient_role` only for wrong role).
- Generated-schema shape conformance: `components.schemas` uses exact data-model names with shared schema references reused, closed objects declare rejection of additional properties and complete required lists, nullable required fields remain required and allow null, `RiskAssessment` is a `status`-discriminated choice among three closed variants, `PairDetail` is a flattened closed object, and only `OpenApiDocument` and `ScalarMap` are open.
- Payload schemas are defined once in this specification's data model and referenced by name; the generated OpenAPI 3.1 document is derived from the Rust typed DTO and utoipa annotations rather than a hand-maintained JSON file. Web type generation consumes the standard-output export, with web-owned checks under REQ-059.

### REQ-040 local checks

- The declared review queue operation (`listRunPairs` with query `view` set to `review_queue`) specifies calibrated-priority ordering led by review priority with `pair_id` tie-break, reviewer-capacity `limit`, coverage caveats on every page, and exclusion of `not_evaluated` and fully explained pairs; pair detail provides verified, authorized evidence context with `excerpt_base64` only there and alternative explanations; list items omit evidence, reviews, and excerpt bytes.
- The declared review write operation (`createPairReview`) requires a REQ-027 disposition, non-empty rationale, evidence references, and `definition_version`; returns `201` `PairReview` with `reviewer_id` from the authenticated token, `reviewed_at`, and `advisory_only` value `true`; invalid disposition or evidence references fail with `422`; access, review actions, and denials are audited.
- No route or workflow attaches an automatic consequence to a score, and review recording specifies no immediate online model update from a single case.
- Because the REQ-040 operations are contract-only under REQ-058 in the current scaffold, they are declared in the generated contract and not served until promoted under REQ-063 at the M4 gate.

### REQ-063 promotion checks (gated; not yet applicable)

- Before promotion: M0 scope/protocol decisions and M0–M3 milestone evidence are recorded, M3-J1 freeze is recorded, the specification-defined pre-promotion protocol-delta contract version has been implemented and verified while encoded as two live and six contract-only, and explicit M4 promotion approval is recorded; scaffold evidence is retained separately from final demo/release evidence; promotion is not presented as available.
- Protocol-delta evidence: generated OpenAPI export equals the live `GET /api/v1/openapi.json`; all eight operationIds and schema references exist; paths, methods, parameters, and live operation bodies are unchanged while the delta adds the future DTO delta defined under Future pre-promotion DTO delta (including optional `ErrorResponse.error.diagnostic` and the DTO changes for optional risk/bands, typed exclusion owners, exact-file evidence provenance without chunk IDs, positive-integer strengths, and replay artifact/context provenance) and the declared limits, `409`/`413`/`422`/`429` errors, error codes, and auth matrix; the retained current scaffold emits no `diagnostic` and omits all future delta fields; service/repository/contract checks cover 500-submission, 1 MiB per-file, 32 MiB aggregate, and 64 MiB request limits with correct precedence, diagnostic allowlists and request/audit correlation for injected internal failures, cursor binding/invalid-cursor behavior, concealed `404` versus `403` rules, trusted local token provisioning/revocation through the offline `server token provision`/`revoke` CLI credential rules, nullable audit principals, and the unmounted six routes still refuse.
- Availability promotion evidence: a generated-contract comparison shows only `x-availability` and contract version metadata changed with the pre-promotion future DTO delta schema and behavior (including `ErrorDiagnostic`, optional risk/bands, typed exclusion owners, exact-file evidence provenance without chunk IDs, positive-integer strengths, and replay artifact/context provenance) retained unchanged; all eight operations are live; the two existing GET operations keep their exact documented behavior; the six scoped operations enforce their declared success and `400`/`401`/`403`/`404`/`409`/`413`/`422`/`429`/`500` behaviors, exact `error.code` values, and closed schemas; no OpenAPI file is cached or committed; undeclared routes still refuse; optional `--web-dir` serving does not change API behavior.
- Limits and errors: request body over 64 MiB returns `413` `request_too_large` without parsing/truncation before acceptance; simultaneous failures on the six scoped operations follow the recorded stage order (body cap, authentication/role, syntax and cursor binding, concealed resource/scope, readiness, business validation, duplicate then capacity) with internal failures mapped to the allowlisted `500` diagnostic and audited outcomes matching the error/status mapping; more than 500 submissions or 32 MiB total decoded bytes including shared sources returns `422` `run_limits_exceeded` before acceptance; per-file over 1 MiB decoded is isolated in the redacted `ExclusionLedger` (`file_too_large`) without failing the request or fabricating evidence; duplicate `run_id` returns `409` `duplicate_run_id`; full eight-job queue returns audited `429` `queue_saturated` without creating a run; malformed requests/cursors return `400` `malformed_request`/`invalid_cursor`; validation failures map to `422` `validation_failed`/`definition_version_mismatch`; every injected `500` `internal_error`/`core_output_invalid` carries the allowlisted `diagnostic` with exact `stage`/`cause`/`invariant`/`retryable`, matching `request_id` in response, audit, and content-free logs, while all `4xx` responses omit `diagnostic` and no diagnostic/message/field-error contains raw tokens, SQL, exception text, or paths.
- Pending, persistence, and queue recovery: pending `getRun` returns coverage null while coverage/pair/review operations return `409` `run_not_ready`; exclusive single-instance scheduler ownership is held externally across startup recovery, claim, and execution with no additional coordination file; `createRun` persists transactionally before `202`; one worker resumes `accepted` runs only and marks interrupted `running` runs failed with redacted `internal_error` and diagnostic `stage` `execution`/`cause` `worker_interrupted`/`retryable` false; completed results, coverage, pairs, evidence metadata, reviews, and audit entries commit atomically; persistence uses a local SQLite database without an encryption or key-file requirement and has no current-scaffold database behavior; no raw tokens, credentials, or key material appear in logs, telemetry, temporary files, or errors.
- Trusted access and privacy: live six operations use out-of-band locally provisioned opaque Bearer tokens stored only as a non-reversible digest with principal, role set, authorized scope, and revocation state; matrix enforces `run_submitter` for `createRun`, either role for reads, and `reviewer` for `createPairReview`; `401` `unauthenticated` includes `WWW-Authenticate` and audits authentication failure with `principal_id` null or the resolved principal; wrong role yields audited `403` `insufficient_role`; only `createRun` declared scope outside the token's trusted scope returns audited `403` `scope_denied`; unbacked declarations within authorized scope yield audited `422` `validation_failed`; path-resource lookups absent or outside scope return the identical concealed `404` `not_found` (audited when denial is recognized); `excerpt_base64` is emitted only in authorized verified `PairDetail`; no raw tokens, SQL, exception text, or paths appear in errors or logs.
- Audit, evidence mapping, and review correctness: append-only audit records are written with state changes and cover authentication failures, denials, lifecycle, failures, evidence access, and review actions without raw tokens, carrying `request_id` and nullable `principal_id` (null only when no principal resolves); canonical ascending-ID left/right orientation and filter-independent `pair_id` are deterministic; the Core-to-server mapping table is enforced field-by-field with nullability, ordering, evidence span/hash/length/location invariants, and risk/coverage variants; invariant violations fail the run with `core_output_invalid`, the matching allowlisted diagnostic `invariant`, and no fabricated values; review requires ready results, existing in-scope pair, active ontology disposition, rationale, unique in-pair evidence references, active `definition_version`, and `reviewer` role, stores review and audit atomically with server-generated IDs and token-derived `reviewer_id`, preserves chronological history, returns `advisory_only` `true`, and never triggers an automatic consequence, model-artifact change, or online update.
- Milestone gates and approval timing: M4 closes only after M3-J1, protocol-delta implementation/verification, the specification-defined server choices recorded with no unresolved default, explicit M4 promotion approval, B's post-freeze test evaluation draft, and recorded contract evidence; M5 UI entry requires M4 and explicit UI approval only, and exit requires B's final evaluation report and rehearsal with guide draft before rehearsal and publication after; no test tuning; M6 is a repeatable two-run local demo with functional local human review, does not claim production deployment, and does not replace the full release gate; M4 promotion approval, M5 UI approval, and numerical outcomes remain pending until evidenced.

## External requirement references

- Project layout and Rust scope: [architecture.spec.md](../architecture.spec.md) REQ-053, REQ-055.
- Label ontology and privacy/access requirements enforced at the boundary: [architecture.spec.md](../architecture.spec.md) REQ-027, REQ-046, REQ-047, REQ-048, REQ-049.
- OpenAPI and API-reference language localization: cross-project REQ-061 in [architecture.spec.md](../architecture.spec.md); internal docs remain English.
- Root milestone roadmap (M0–M6), joint demo acceptance, and role ownership: [architecture.spec.md](../architecture.spec.md), [architecture.task.md](../architecture.task.md).
- Typed model/dataset boundaries and web generation: [model/model.spec.md](../model/model.spec.md), [datasets/datasets.spec.md](../datasets/datasets.spec.md), [web/web.spec.md](../web/web.spec.md).
