# Server Specification

Canonical design: [architecture.spec.md](../architecture.spec.md). Global tracker: [architecture.task.md](../architecture.task.md). Server tracker: [server.task.md](server.task.md).

Owners of related boundaries: [core](../core/core.spec.md) (detection engine, cohort analysis, evidence), [model](../model/model.spec.md) (encoder/model boundaries), [datasets](../datasets/datasets.spec.md) (dataset split exchange), [web](../web/web.spec.md) (WebUI and generated client), [docs](../docs/docs.spec.md) (documentation site).

## Scope and responsibilities

- `server/` is the Rust backend (REQ-055). It implements the HTTP contract, live-versus-declared operation separation, scoped access enforcement, redacted error handling, and review-workflow backend boundary for this project.
- This document is the normative REST standard for the server: routes, availability, methods, parameters, request and response payload shapes, status codes, security, and errors. Payload schemas are defined once in [Data model (typed DTO schemas)](#data-model-typed-dto-schemas) and referenced by name everywhere else; do not duplicate them in other docs, web code, or a hand-maintained contract file.
- The server's typed DTOs and handler declarations are annotated through `utoipa` to generate the OpenAPI 3.1 document automatically for all eight operations. In the current scaffold phase, exactly two operations are live (`getHealth`, `getOpenApiDocument`) and the other six operations exist as typed Rust declarations only: they are not mounted in the Axum router and are not served live in the scaffold. OpenAPI JSON is generated from typed Rust declarations, never hand-maintained. Controlled promotion of the six scoped operations to live is defined by REQ-063 and MUST NOT occur before its M4 gate; promotion changes availability and contract version metadata only, never the DTO schemas.
- OpenAPI generation is fresh on every HTTP request to `GET /api/v1/openapi.json` and on every `cargo run --quiet --bin export-openapi` invocation, produced in memory or on standard output only. No OpenAPI document is cached on disk or committed; no versioned JSON or YAML OpenAPI file exists.
- OpenAPI export: `cargo run --quiet --bin export-openapi` writes the freshly generated OpenAPI 3.1 JSON document to standard output, with no other standard output, including per-operation `x-availability` metadata with value `live` or `contract-only` for all eight operations, and exits without starting the server.
- `GET /api/v1/openapi.json` returns a freshly generated canonical OpenAPI 3.1 document unchanged, identical to the export output for the same build. Web contract types are generated from the JSON emitted by the export binary, as owned by the [web owner](../web/web.spec.md); the server does not own hand-written web types.
- Runtime CLI: the server binary requires a `--bind` flag whose value names a loopback address and port, and accepts an optional `--web-dir` flag naming a directory of built static WebUI assets for same-origin hosting. See [Server CLI](#server-cli) and [Optional same-origin WebUI static serving](#optional-same-origin-webui-static-serving).
- The server owns neither detection, risk, or evidence computation nor model inference; those boundaries remain with [core](../core/core.spec.md) and [model](../model/model.spec.md).
- An optional convenience deployment mode may serve built static WebUI assets from the `--web-dir` path, for example `web/dist`, same-origin; see [Optional same-origin WebUI static serving](#optional-same-origin-webui-static-serving).

## Requirements (extracted)

**REQ-040 — Review workflow and feedback.** Reviewers MUST receive a queue ordered by calibrated priority within capacity, with coverage caveats, alternative explanations, and evidence context. Reviewers MUST record dispositions from the label ontology with rationale. Feedback MUST be authorized, versioned, and adjudicated before use; single cases MUST NOT trigger immediate online model updates. Review actions and access MUST be audited.
*Acceptance:* dispositions are recorded with rationale and reviewer identity in the audit trail; no automatic consequence follows a score; model artifacts do not change from one unreviewed or single case.

**REQ-058 — Server-first HTTP contract and live versus declared operations.** The backend HTTP contract MUST be normative in `server/server.spec.md` and defined by the single OpenAPI 3.1 document generated automatically from typed Rust Axum DTO and handler declarations via `utoipa`; together they are the sole authority for HTTP paths, methods, parameters, request and response schemas, status codes, and API versioning, and no other document, client type, or implementation may define or extend the HTTP surface independently. Contract payloads MUST use UTF-8 JSON with snake_case field names, opaque string identifiers, SHA-256 content hashes, and base64-encoded raw file bytes; run modes MUST use `exhaustive` and `candidate`, and labels MUST use the REQ-027 ontology exactly. The OpenAPI document MUST be generated fresh per HTTP request and per CLI invocation in memory and standard output only, with no cached, on-disk, committed, or versioned JSON or YAML document, and MUST explicitly distinguish live operations from declared contract-only operations. In the current scaffold phase, only `GET /api/v1/health`, returning a JSON object whose only field is `status` with value `ok`, and `GET /api/v1/openapi.json`, returning the freshly generated canonical OpenAPI 3.1 document, are live. Run submission, run status and results, evidence retrieval, and review disposition MUST be declared as contract-only asynchronous operations with their request, response, and async status semantics specified through typed Rust declarations only (not mounted in the Axum router), and MUST NOT be served or presented as available unless and until they are promoted to live under REQ-063 through an explicit approved spec and contract version update at the M4 gate; no promotion is currently in effect. An operation not declared in the contract MUST NOT be served.
*Acceptance:* in the current scaffold phase, the server serves exactly the two live operations with their documented bodies; `GET /api/v1/openapi.json` returns the freshly generated canonical OpenAPI 3.1 document unchanged and equal to the JSON emitted by `cargo run --quiet --bin export-openapi`; every operation that remains contract-only is marked non-live with `x-availability` value `contract-only` and specifies async request, response, and status schemas without being mounted or served; payloads follow snake_case, opaque identifiers, base64 raw files, SHA-256 hashes, exact mode values, and exact label values; no undeclared route responds successfully. After promotion under REQ-063, the two existing live operations remain unchanged and live, and the six scoped operations are served with `x-availability` value `live` and the same declared schemas and behavior.

**REQ-063 — Controlled promotion of the six scoped operations to live.** The six scoped operations (`createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview`) MUST be promoted from contract-only to live only through a controlled, explicit spec and contract version update at the M4 gate, after M3-J1 freeze and explicit approval, satisfaction of the server-side prerequisites in this requirement, and conformance. Before availability changes, a separate pre-promotion protocol-delta contract version MUST be approved and implemented while availability remains two live and six contract-only, adding limits, error statuses and codes, the trusted role/scope auth matrix, encrypted persistence, queue recovery, retention, audit, evidence mapping, and review-correctness rules without changing paths, methods, or request/response DTO schemas. The availability-only promotion MUST retain `GET /api/v1/health` and `GET /api/v1/openapi.json` unchanged and live, and MUST change only operation availability and contract version metadata; no path, method, parameter, DTO schema, enum, status code, error envelope, or security scheme may change at that step. Promotion is not currently in effect and the current scaffold MUST remain two live operations and six contract-only declarations. Once promoted, the six operations MUST execute with durable encrypted server-side persistence, bounded one-worker asynchronous execution and failure semantics, trusted server-side access and privacy enforcement, audit trail and human-review behavior, and contract evidence defined in this specification. The server calls the project's native Rust core library boundary and may use in-process PyO3 model calls only after A delivers them; it MUST NOT introduce or depend on a separate Python model HTTP, RPC, file, pipe, IPC, JSONL, or SDK service.
*Acceptance:* before promotion, the scaffold evidence of exactly two live and six contract-only operations remains valid; the protocol-delta version is separately approved and verified with unchanged DTO shapes and unmounted six routes; availability promotion is backed by recorded M4 approval, completed M3-J1 prerequisites, and the server decision gates; after promotion all eight operations are live with the two existing GET operations unchanged, the generated OpenAPI export and live endpoint match, schemas and behavior are identical to the approved pre-promotion delta except availability and contract version metadata, all six operations satisfy their declared success and error behavior including limits, `409` duplicate/pending, `413`, `422`, `429`, scoped access, encrypted persistence/restart, failure, audit, retention, evidence mapping, and review correctness, and no undeclared route responds successfully; scaffold evidence remains separately retained, all approvals and outcomes remain pending until evidenced, and M6 two-run demo evidence is not substituted for the full release gate.

## REST standard

- API base path is `/api/v1`; all paths are same-origin relative paths. No hardcoded cross-origin base URL, alternate transport, or IPC is part of the HTTP contract.
- Request and response bodies are UTF-8 JSON with `Content-Type` value `application/json`. Field names are `snake_case`.
- Identifiers are opaque strings as defined by `Id`, and must be non-empty. Content and excerpt hashes use the `Sha256` domain. Raw uploaded file bytes are base64-encoded in `content_base64` in requests; response bodies never echo submission or shared-source raw bytes except verified, authorized `excerpt_base64` in `PairDetail` evidence spans.
- All enum values are closed and exact: modes are `exhaustive` and `candidate`; pair statuses are `evaluated`, `partial`, and `not_evaluated`; dispositions use the REQ-027 ontology exactly: `copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, `uncertain`; run states are `accepted`, `running`, `completed`, `failed`.
- Domain objects are closed: unknown extra properties are rejected. Only `OpenApiDocument` and `ScalarMap` are intentionally open maps as defined below.
- Error responses use the single `ErrorResponse` envelope defined below and never include submission content, excerpts, content hashes, or offsets into content.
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

The `Availability` column and every `x-availability` value above state the current scaffold phase. Status codes `409` on pending reads/reviews, `413`, and `429` on `createRun`, and the role/limit/error details in [Pre-promotion protocol delta](#pre-promotion-protocol-delta) belong to the next pre-promotion contract version and are declared here without mounting or changing current runtime behavior. Before availability promotion, that protocol-delta contract version is implemented and verified while availability remains two live and six contract-only. Under an approved REQ-063 availability-only promotion at the M4 gate, the six scoped operations then change from `contract-only` to `live` with identical methods, paths, inputs, outputs, success statuses, error statuses, and security requirements; the two existing live operations remain live and unchanged. No other route, schema, or component is added or altered by promotion beyond operation availability and contract version metadata.

### Shared route parameters

| Name | Location and presence | Value domain | Rules |
|---|---|---|---|
| `run_id` | path, required | `Id` | Opaque run identifier. |
| `pair_id` | path, required | `Id` | Opaque deterministic identifier derived from comparison scope and unordered submission IDs. |
| `view` | query, optional | `View` | Default value `all`. Value `review_queue` lists evaluated and partial pairs ordered by calibrated review priority with `pair_id` tie-break, excludes `not_evaluated` and fully explained pairs, and carries coverage caveats. |
| `status` | query, optional | `PairStatus` | Filter by pair status. A `status` value of `not_evaluated` is the authorized enumeration path for missing coverage. |
| `submission_id` | query, optional | `Id` | Filter to pairs containing this submission on either side; does not change pair identity, ordering, or left and right labels. |
| `cursor` | query, optional | `Id` | Opaque cursor returned as `next_cursor` by the previous page. |
| `limit` | query, optional | integer from 1 through 200 inclusive | Default value `50`. In the review queue view this is the reviewer capacity. |

Parameter alias names map to wire fields as follows: `RunId` is the alias for path field `run_id`, `PairId` is the alias for path field `pair_id`, `View` is the alias for query field `view`, `PairStatus` is the alias for query field `status`, `SubmissionIdFilter` is the alias for query field `submission_id`, `Cursor` is the alias for query field `cursor`, and `Limit` is the alias for query field `limit`.

### Async semantics for declared run operations

- `createRun` accepts a manifest and submissions and returns `202 Accepted` with `RunAccepted` whose `status` is `accepted` and a canonical `Location` header. Validation occurs before scoring; request-level failures use `422` or `400`; manifest declarations of cohort scope, cross-cohort comparison, permitted collaboration, and shared-source registry entries are checked against trusted server-side membership and approval records; per-file defects are isolated in the redacted run exclusion ledger rather than failing the request.
- `getRun` reports asynchronous lifecycle state via `state`, whose value is one of `accepted`, `running`, `completed`, or `failed`. Pending runs in `accepted` or `running` state report `coverage` as null rather than fabricated counts; `completed` reports a `CoverageLedger`; `failed` may report null or partial coverage and may carry `failure` using the redacted `ErrorResponse`. `RunDetail.manifest` is a response-only `ManifestSummary` containing no shared-source files or content bytes, and `exclusions` is the redacted `ExclusionLedger` containing only identifiers, safe paths, reasons, and redacted codes; no content, excerpts, hashes, offsets, or raw bytes.
- Coverage, pair, and review operations are accessed only within the run's authorized scope after the run exists in the backend. They are contract-only declarations in the current scaffold and are not served live until promoted under REQ-063 after its prerequisites and M4 gate.

## Status codes and error model

| Status | Meaning | Where declared |
|---|---|---|
| `200` | Successful live response or successful scoped read | All GET operations |
| `201` | Review recorded in the audit trail | `createPairReview` |
| `202` | Run accepted for asynchronous processing, with `Location` header | `createRun` |
| `400` | Malformed JSON or invalid request syntax | `createRun`, `listRunPairs`, `createPairReview` |
| `401` | Missing, unrecognized, revoked, or invalid Bearer token; includes `WWW-Authenticate` header | All six scoped operations |
| `403` | Token role lacks the operation permission (`insufficient_role`) or token lacks access to the requested run, cohort, or comparison scope (`scope_denied`), including unauthorized cross-cohort access not backed by trusted server-side approval; denial is audited | All six scoped operations |
| `404` | Run, pair, or evidence not found within the authorized scope | Run, coverage, pair, and review operations; also transport-level refusal for unserved routes |
| `409` | A run with the manifest `run_id` already exists (`duplicate_run_id`), or coverage, pair list, pair detail, or review is requested while the run is still `accepted` or `running` (`run_not_ready`) | `createRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview` |
| `413` | HTTP request body exceeds the 64 MiB server request limit (`request_too_large`); rejected before parsing or acceptance, with no truncation | `createRun` |
| `422` | Request-level validation failure: missing or inconsistent scope, duplicate submission IDs, unauthorized cross-cohort reference, unapproved membership, collaboration, or shared-source registry reference, missing required version, invalid disposition or evidence reference, missing approved retention expiry, or exceeding 500 submissions or 32 MiB total decoded bytes including shared sources (`run_limits_exceeded`); refused before scoring; per-file defects belong in the redacted exclusion ledger instead | `createRun`, `createPairReview` |
| `429` | Run queue has one worker and eight waiting jobs at capacity (`queue_saturated`); rejected before acceptance and audited | `createRun` |
| `500` | Unexpected server failure or failed core-output invariant validation (`internal_error` or `core_output_invalid`); error message is redacted | All six scoped operations |

In the current scaffold phase, the statuses declared for the six scoped operations are contract-only metadata because those operations are not dispatched; they become enforced live responses only after the pre-promotion protocol delta is implemented and approved REQ-063 availability promotion occurs. The `401`, `403`, `500`, and `404` refusal behavior for unserved scaffold routes remains as stated in [Live versus declared operations](#live-versus-declared-operations). The exact `409`, `413`, `422`, `429`, and `500` cases and their ordering are fixed in [Pre-promotion protocol delta](#pre-promotion-protocol-delta).

`ErrorResponse` is the sole error envelope defined below. Its `error.code` and each field-error `code` are `Code` values: snake_case identifiers that begin with a lowercase letter and continue with lowercase letters, digits, or underscores. `error.message` is redacted and at most 512 characters. `request_id` is a non-empty opaque identifier. Optional `field_errors` entries contain `field`, `code`, and optional redacted `message` of at most 256 characters. Error messages and field errors MUST NOT contain submission content, excerpts, content hashes, or offsets into content. Unauthorized cross-cohort access returns `403` and is audited; lookups outside the caller's authorized scope return `404`. Response bodies other than `PairDetail`, including errors, coverage, pair lists, run detail, and manifests, never include `excerpt_base64` or raw content bytes.

## Scoped access, privacy, and audit

- The two public operations (`getHealth`, `getOpenApiDocument`) require no token in the current scaffold and remain unauthenticated after any REQ-063 promotion. All six scoped run, coverage, pair, evidence, and review operations require a scoped opaque Bearer token (`bearerAuth`, HTTP bearer), whether contract-only in the scaffold or live after promotion.
- Every request on one of the six scoped operations is authorized against the run's authorized cohort and comparison scope once the operation is live, and its declared authorization behavior applies before promotion. The server enforces the scoped access, audit, pseudonymization, redaction, retention, and no-external-leakage obligations of [architecture.spec.md](../architecture.spec.md) (REQ-040, REQ-046, REQ-047, REQ-048, REQ-049) at the HTTP boundary: denial and cross-cohort refusal are audited; access to evidence and review actions is audited; API payloads expose only pseudonymous or opaque identifiers; reviewer identity comes from the authenticated Bearer token, not from a client-supplied field; content is never written to logs, telemetry, or error messages by default and is not sent to third-party services without explicit authorization.
- **Trusted authorization, membership, and approval lookup.** Scope authorization is resolved server-side from trusted records, never from request data. Token principal, cohort membership, comparison-scope approval including cross-cohort approval, permitted-collaboration membership, shared-source registry approval, and reviewer role and permissions are looked up from trusted server-side stores. Request fields such as `ComparisonScope.cross_cohort_authorized`, manifest `shared_sources`, `permitted_collaboration`, query parameters, or review bodies are declarations only and never authority; setting a flag does not grant access. On `createRun`, declarations not backed by a trusted membership or approval record are refused before scoring with `422` and audited. On scoped read and review operations, runs or resources outside the caller's trusted scope return `403` audited or `404` when outside the authorized scope, and unauthorized cross-cohort access returns `403` audited.
- **Evidence excerpt authorization and verification.** `excerpt_base64` appears only in `getRunPair` `PairDetail` evidence spans (`VerifiedEvidenceSpan`). Before returning it, the server authorizes access to that run, pair, and evidence and verifies that the decoded excerpt bytes match the immutable raw bytes in the half-open byte range beginning at `start_byte` and ending at `end_byte` for `content_sha256`, that their byte length equals `excerpt_length`, and that their SHA-256 equals `excerpt_sha256`; mismatched or unauthorized excerpts are never emitted. `excerpt_base64` is absent from pair list items, run, coverage, manifest, and exclusion responses, errors, logs, and telemetry.
- Reviewer actions are advisory. No API operation attaches an automatic sanction, grade change, or disciplinary record to a score, and a single review does not trigger an immediate online model update.

## Review workflow contract (REQ-040)

- Review queue: `listRunPairs` with query `view` set to `review_queue` returns evaluated and partial pairs ordered by calibrated review priority with deterministic `pair_id` tie-break; `limit` acts as reviewer capacity; `PairPage.coverage_caveats` is present on every page; fully explained and `not_evaluated` pairs are excluded from the queue. Pair list items omit evidence, reviews, and `excerpt_base64`; `getRunPair` returns `PairDetail` with verified, authorized evidence spans carrying `excerpt_base64` only there, alternative explanations, and recorded review history. Fully explained pairs carry `RiskAssessment` with `status` value `fully_explained`, no risk score, and `review_priority_band` value `explained`.
- Review disposition: `createPairReview` accepts `PairReviewRequest` containing `disposition` from the REQ-027 ontology, non-empty `rationale` up to 4000 characters, unique `supporting_evidence_ids`, and `definition_version`. The server validates that the disposition is from the ontology, that `definition_version` equals the active label-definition version in the trusted store, and that referenced evidence belongs to the pair and run; invalid values or references yield `422`. The response `PairReview` has `reviewer_id` derived from the Bearer token, `reviewed_at`, and `advisory_only` value `true`, and is recorded in the audit trail; success is `201`. Feedback is authorized and versioned, requires adjudication before use, and no single unreviewed or single review changes model artifacts.
- Both review operations remain contract-only in the current scaffold and become live only through approved REQ-063 promotion at the M4 gate; their live behavior must satisfy this contract without schema change.

## Controlled six-operation promotion (REQ-063)

Promotion is not currently in effect. This section defines the gated obligations for promoting `createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview` from contract-only to live. Until the M4 gate and explicit approved specification and contract version update occur, the scaffold MUST continue to serve only `GET /api/v1/health` and `GET /api/v1/openapi.json`, MUST NOT mount or dispatch the six operations, and MUST keep all DTO definitions unchanged.

### Version sequencing and approval timing

- Two ordered contract steps are required, with no overlapping availability change. First, a **pre-promotion protocol-delta contract version** is approved and implemented while availability remains two live and six contract-only: it records the limits, error statuses and codes, authentication role matrix, persistence/encryption, queue recovery, audit, evidence mapping, retention, and review-correctness rules below without changing paths, methods, request or response DTO schemas, or the two live operations. Second, an **availability-only promotion contract version** at the M4 gate changes the six scoped operations from `contract-only` to `live` and updates contract version metadata, retaining both existing live operations and the pre-promotion delta behavior unchanged. A build MUST NOT combine the protocol delta and availability promotion into one unverified step or present a mixed state where some scoped operations are live and others remain contract-only.
- The current scaffold evidence remains valid and separately retained; the protocol delta is specified now but is not implemented in the running scaffold and MUST NOT be mounted before its own approved change and conformance checks.
- M0 human approval is still open and MUST precede any authorized data use or pilot work; no mock model, substitute evaluator, or fabricated scores are permitted. M1 is independent acceptance only after M0; M2 integrated pilot uses PyO3 in process only after A delivers the corresponding actual Python function through the same typed API, with no SDK, IO/IPC, or JSONL bridge; M2 locks the formal split before fitting; M3-J1 freezes pipeline and protocol with B custody ready, independent of completed evaluation. Only after that freeze may B run blinded formal evaluation; the evaluation report is drafted at M4 and final at M5, and MUST NOT tune on locked tests. M4 promotion requires M3-J1 completion, explicit approval, and conformance. M5 UI entry requires the M4 promotion gate and explicit UI approval only; exit from M5 requires the final evaluation report and rehearsal, with the draft guide before rehearsal and publication after. M6 is a repeatable two-run joint demo and not a production deployment. All approvals, data rights, custody, numerical outcomes, and sign-offs remain pending until evidenced.
- The promoted server calls the project's native Rust core library boundary for computation and replay. It MUST NOT depend on or introduce a separate Python model HTTP, RPC, file, pipe, IPC, JSONL, or SDK transport; Python model code may be invoked only through the approved in-process PyO3 boundary after A delivers it.
- This approved plan fixes the server choices below; any remaining unstated choice stays an explicit owned decision gate and MUST NOT be silently defaulted into implementation.

### Input limits, error precedence, and authentication role matrix

- Hard per-run limits: at most 500 submissions; at most 1 MiB decoded bytes per file; at most 32 MiB total decoded bytes including shared-source files; at most 64 MiB for the HTTP request body. Limits are exact bounds, never silently truncated, and are enforced before acceptance or per file as stated.
- Precedence and failure cases on `createRun`: an HTTP body over 64 MiB returns `413` with `request_too_large` before JSON parsing or acceptance; malformed JSON or request syntax returns `400`; missing, unrecognized, revoked, or invalid Bearer tokens return `401` with `WWW-Authenticate`; role or scope denial returns audited `403`; request-level validation and aggregate limits (more than 500 submissions, more than 32 MiB total decoded bytes including shared sources, missing approved retention expiry, or unapproved declarations) return `422` (`run_limits_exceeded`, `retention_not_authorized`, or the applicable validation code) before scoring or persistence; a duplicate manifest `run_id` returns `409` with `duplicate_run_id` after validation and before queue acceptance; a full queue returns audited `429` with `queue_saturated` without creating a run record. No rejected request is partially accepted or truncated.
- A file over 1 MiB decoded, invalid content, or unsupported media is isolated per file in the redacted `ExclusionLedger` (for example `reason` `invalid_content` with redacted code `file_too_large`), not returned as a request-level failure; pairs affected solely by excluded content remain honestly `not_evaluated` or `partial` with no fabricated evidence, and the run continues. Exceeding the aggregate decoded limit or submission count rejects the entire request before acceptance.
- Pending and failed results: while a run is `accepted` or `running`, `getRun` returns `200` `RunDetail` with `coverage` null, while `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview` return `409` with `run_not_ready`; a `failed` run with no committed pair/coverage artifacts returns the same `409` for those result operations, and if a valid earlier atomic result snapshot exists it may be read as stored. `createPairReview` never records a review for a run without ready pair results.
- Authentication role matrix, resolved from the trusted local token store (opaque, locally provisioned Bearer tokens; only a non-reversible digest of each token is stored with an opaque principal identifier, role set, authorized cohort/assignment/comparison scope, and active/revoked state; no token issuance API and no token persistence in browser storage):

| Operation | Required token and role | Required scope and additional rules |
|---|---|---|
| `getHealth`, `getOpenApiDocument` | No token; no role | Public live operations, unchanged in both scaffold and promoted states. |
| `createRun` | Bearer token with `run_submitter` role | Authorized cohort, assignment, and comparison scope plus trusted membership/approval records; declarations never grant scope; wrong role returns audited `403` `insufficient_role`. |
| `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair` | Bearer token with `run_submitter` or `reviewer` role | Run within the token's trusted cohort and comparison scope; cross-cohort/out-of-scope returns audited `403` `scope_denied` or `404` as declared; wrong role returns audited `403` `insufficient_role`. |
| `createPairReview` | Bearer token with `reviewer` role | Run and pair within the reviewer's trusted cohort scope; reviewer identity is the token principal; wrong role returns audited `403` `insufficient_role`. |

### Durable persistence, encryption, queue recovery, and retention

- Persistence uses an encrypted local SQLite database via SQLCipher, with the encryption key supplied externally at server startup through protected local runtime configuration and never stored in the repository, logged, or returned by an API. Missing or invalid key configuration fails closed; no plaintext database or fallback is permitted. Database access is part of the trusted server-side boundary and storage writes are transactional.
- When live, `createRun` validates before scoring and returns `202 Accepted` only after transactionally persisting the accepted run record, manifest summary, input scope, pending state, and queue entry. Validation-before-acceptance covers the limit, scope, retention, and duplicate rules above; per-file defects remain in the redacted exclusion ledger. Run processing uses one worker and a bounded waiting queue of eight jobs; accepted runs wait in deterministic acceptance order (acceptance sequence with `run_id` tie-break) and only one run executes at a time.
- Restart recovery resumes `accepted` runs only: queued accepted runs remain accepted and resume in order, and any run found in `running` state at startup transitions deterministically to `failed` with a redacted failure code (for example `interrupted`) rather than resuming. Durably accepted runs MUST NOT be lost. Completed results, including pairs, evidence metadata, coverage ledger, run state, and audit entries, are committed atomically in one transaction after invariant validation; a failure or invalid core output (`core_output_invalid`) leaves no partial fabricated result set and marks the run failed with a redacted `ErrorResponse`. Pending coverage remains null; completed coverage satisfies all ledger invariants; failed runs report null or a valid earlier atomic snapshot.
- Persisted state MUST include run lifecycle state and timestamps, `ManifestSummary`, redacted `ExclusionLedger`, completed `CoverageLedger`, pair records and evidence metadata, the immutable raw content needed to authorize and verify `excerpt_base64` emission, recorded reviews, and audit records. Resource measurements (for example queue wait and processing resource usage) may be recorded as internal operational metadata with no DTO field and no performance guarantee; they MUST NOT contain content.
- Retention requires an approved retention expiry from a trusted server-side policy record matching the manifest `policy_version`; if no approved unexpired retention is available, intake is denied before acceptance with `422` `retention_not_authorized`. At expiry or at demo end, whichever is earlier, the server purges raw content, excerpts, derived content, runs, and pairs and deletes or de-identifies audit records according to the approved retention policy; no later excerpt or content access is possible. Raw content MUST NOT be sent to third-party services, telemetry, or external processing without explicit authorization, and no plaintext content, excerpts, or raw tokens may appear in logs, telemetry, temporary files, or error messages.

### Trusted access, privacy, and redaction

- Every live invocation of the six operations MUST require `bearerAuth`; missing, invalid, unrecognized, or revoked tokens return `401` with a `WWW-Authenticate` header. Token principal, roles, cohort membership, comparison-scope approval including cross-cohort approval, permitted-collaboration membership, shared-source registry approval, and reviewer permissions MUST come from trusted server-side records, never from request declarations or flags.
- Unapproved declarations on live `createRun` return `422` and are audited before scoring; scoped reads and reviews return audited `403` for wrong role or unauthorized cross-cohort/out-of-scope access and `404` for resources outside the caller's authorized scope, as declared in the status model and auth matrix.
- Evidence excerpts MUST be emitted only in authorized `getRunPair` `PairDetail` responses after the exact immutable byte range, length, and SHA-256 verification; mismatches or unauthorized access MUST NOT emit excerpts. Errors, logs, telemetry, run, coverage, pair-list, manifest, and exclusion responses MUST NOT contain content, excerpts, content or excerpt hashes, offsets, or raw bytes.
- Access, denial, evidence-read, and review actions MUST be audited; retention, pseudonymization, minimum data, loopback-only serving, no-third-party-data, no-telemetry, and no-external-leakage obligations of [architecture.spec.md](../architecture.spec.md) (REQ-040, REQ-046, REQ-047, REQ-048, REQ-049) MUST hold in the promoted live service.

### Audit, human review, and review correctness

- Audit records are append-only in the encrypted store, written in the same transaction as the state change they describe, and include authentication failures, authorization denials, run acceptance and lifecycle transitions, failures, evidence access, and review actions. Each record carries an event code, timestamp, `request_id`, token principal identifier, role/scope outcome, and relevant run or pair identifier without content, excerpts, content hashes, offsets, or raw tokens. No API modifies or deletes audit records; retention purge follows the approved policy, and review audit records retain token-derived `reviewer_id`, `reviewed_at`, disposition, rationale, `supporting_evidence_ids`, and `definition_version`.
- The promoted review operations satisfy REQ-040 live: queue ordering by calibrated review priority with `pair_id` tie-break, capacity `limit`, coverage caveats on every page, ontology dispositions with rationale, token-derived reviewer identity, and `201` `PairReview` with `advisory_only` value `true`.
- Review correctness on `createPairReview`: the run must have ready results else `409` `run_not_ready`; the pair must exist in the run within scope else `404`; the disposition must be in the active REQ-027 ontology; the rationale must be 1 through 4000 characters; `supporting_evidence_ids` must be unique and each must reference stored evidence on that pair else `422`; `definition_version` must equal the active label-definition version in the trusted store else `422` with `definition_version_mismatch`; the reviewer role and scope must pass the auth matrix. The server generates `review_id` and `reviewed_at`, derives `reviewer_id` from the token, stores the review append-only alongside its audit entry in one transaction, and retains multiple reviews as chronological history; `PairRecord.review_status` becomes `reviewed` once any review is stored.
- Human review remains advisory only. No promoted operation attaches an automatic sanction, grade change, disciplinary record, or verdict to a score, and no single review or unreviewed case triggers an immediate online model update or changes model artifacts. Feedback remains authorized, versioned, and adjudicated before use; conflicting reviews are not auto-resolved or weighted by the API. Fully explained or `not_evaluated` pairs are never presented as copying-positive risk.

### Evidence and DTO mapping

- Canonical pair orientation is deterministic: for the unordered pair of distinct submission identifiers, the lexicographically smaller identifier in UTF-8 byte order is `left_submission_id` and the other is `right_submission_id`; `pair_id` is a deterministic opaque identifier derived by SHA-256 over the canonical comparison scope and sorted submission identifiers, stable across reruns, restarts, filters, and pagination, and independent of submission array order. Query filters and cursors do not alter pair identity, left/right labels, or ordering.
- Core evidence is mapped without resegmentation into the existing DTO fields: `evidence_id`, side, `file_id`, `content_sha256`, `start_byte`, `end_byte`, `byte_length`, `excerpt_sha256`, `excerpt_length`, `location_status`, line/column fields, `view_id`, `chunk_id`, `match_strength`, `boilerplate_annotation`, `cited_registry_id`, and `is_top_evidence` are copied exactly from the frozen core output and validated against span, hash, length, location, and uniqueness invariants. Storage uses `EvidenceMatch`/`EvidenceSpan` metadata without emitting excerpt bytes; `PairDetail` projects `VerifiedEvidenceSpan`/`VerifiedEvidenceMatch` only after on-read authorization and exact immutable-byte verification. Evidence lists and pair lists use deterministic ordering from the frozen core output with `pair_id` or `evidence_id` tie-breaks, never storage iteration order.
- `ManifestSummary` and `SharedSourceSummary` are built from the stored manifest with counts only and no files or content bytes; `CoverageLedger`, `ExclusionLedger`, `RiskAssessment` variants, `RawSimilarity`, `CohortRelative`, and `AlternativeExplanation` are mapped from the frozen core/model handoff and validated against all DTO invariants before atomic commit. If the handoff violates any invariant, the run fails with `core_output_invalid` instead of fabricating, downcasting, or emitting invalid values; uncalibrated assessments remain ordinal-only with no numeric probability, fully explained pairs carry no risk score, and no output is a verdict. Matching normalization, overlap, baseline, candidate, and scoring rules remain owned by [core](../core/core.spec.md) (REQ-067) and [model](../model/model.spec.md), and label ontology by [architecture.spec.md](../architecture.spec.md) (REQ-027); this section maps their frozen outputs only.

### Contract evidence and milestone gates

- Before availability promotion, the scaffold evidence for exactly two live operations and six contract-only operations MUST remain valid and separately retained from final demo/release evidence. The pre-promotion protocol-delta change set MUST include generated OpenAPI export and HTTP parity evidence, all eight operationIds and schema references, evidence that paths, methods, and request/response DTO schemas are unchanged while the declared limits, status codes, error codes, and auth matrix are added, and focused service/repository/contract checks for limits, error precedence, encrypted persistence, queue recovery, retention denial/purge, audit, evidence mapping, and review correctness without mounting the six routes.
- The availability-only promotion change set MUST include a generated-contract comparison proving that only availability and contract version metadata changed, all eight operations live, the two existing GET operations retaining their exact documented behavior, each scoped operation enforcing its declared success and `400`/`401`/`403`/`404`/`409`/`413`/`422`/`429`/`500` behavior, closed schemas with exact enums and nullable-required rules, trusted access/audit/excerpt verification/redaction/persistence/restart/failure/human-review semantics passing, and no undeclared route responding successfully. Optional `--web-dir` static serving MUST NOT alter API behavior.
- Downstream Web contract types and documentation API reference MUST be generated from the promoted OpenAPI standard output in memory, not from a committed or cached contract file; server usage notes MUST support documentation and demo evidence without duplicating the contract.
- The M4 gate is satisfied only after M3-J1 completion, the pre-promotion protocol delta implemented and verified, the resolved server decision gates, the explicitly approved specification and contract version promotion, the draft independent evaluation report from B's blinded post-freeze evaluation, and review of the contract evidence: the six declared operations become live while both existing endpoints are retained. M5 UI implementation enters only after the M4 API gate and explicit UI approval, and exits only with the final independent evaluation report and rehearsal; the documentation draft precedes rehearsal and publication follows it. M6 requires a repeatable two-run final demo with a functional local human-review UI and joint sign-off by all roles. The M6 demo is not a production deployment and does not replace the full release gate; scientific safety invariants (advisory human review, no verdicts, privacy, explicit unknown/partial coverage, no synthetic-only evidence) remain in force, and all approvals, data rights, custody, outcomes, and sign-offs remain pending until evidenced.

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
| `error` | closed object containing `code`, `message`, `request_id`, and optional `field_errors` | Required, non-null | Sole redacted error envelope. |

Within `error`, `code` is a required non-null `Code` value; `message` is a required non-null redacted string of at most 512 characters; `request_id` is a required non-null `Id`; and `field_errors` is an optional list whose entries are closed objects with required non-null `field` of type `Id`, required non-null `code` of type `Code`, and optional redacted string `message` of at most 256 characters. Messages and field errors never include submission content, excerpts, content hashes, or offsets into content.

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
| `author_key` | `Id` | Optional, non-null when present | Pseudonymous author key used only for grouping, split, and audit logic, never as a model feature. |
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
| `code` | `Code` | Required, non-null | Redacted machine-readable detail code. |

An `ExclusionEntry` is redacted: it never contains content, excerpts, content or excerpt hashes, offsets, or content-derived messages.

#### ExclusionLedger

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `items` | list of `ExclusionEntry` | Required, non-null | Redacted exclusion entries. |
| `total` | integer of at least 0 | Required, non-null | Must equal the number of items. |

The ledger is redacted and never includes submission content, excerpts, hashes, offsets, or raw bytes.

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

Risk variant semantics: calibrated means in-domain support with positive `support_count`, numeric interval or band uncertainty, and a calibrated copying-positive likelihood; uncalibrated means ordinal score only, never a numeric probability, with caveats explaining why; fully explained means no risk score, all score and probability fields null, band `explained`, and no copying-positive risk band.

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
| `evidence` | list of `EvidenceMatch` | Optional, non-null when present | Omitted from `PairPage` list items; `PairDetail` uses `VerifiedEvidenceMatch` instead. |
| `reviews` | list of `PairReview` | Optional, non-null when present | Omitted from `PairPage` list items; required in `PairDetail`. |

Invariants: when `status` is `not_evaluated`, `raw_similarity`, `cohort_relative`, and `calibrated_risk` are null; `alternative_explanations` is empty; `fully_explained` is false; `evidence_count` is 0; `reason_codes` is non-empty; and evidence is empty. Such pairs are never low risk and carry no fabricated evidence. When `status` is `evaluated` or `partial`, `raw_similarity`, `cohort_relative`, and `calibrated_risk` are non-null. When `status` is `partial`, `reason_codes` is non-empty; some content was evaluated while excluded files are recorded in the run exclusion ledger and never represented as low risk. `fully_explained` is true if and only if `calibrated_risk.status` is `fully_explained`; fully explained pairs carry no risk score and are excluded from the `review_queue` view.

#### PairDetail

Has all fields and invariants of `PairRecord`, with `evidence` and `reviews` required and non-null, and with `evidence` containing `VerifiedEvidenceMatch` entries:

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
| `exclusions` | `ExclusionLedger` | Required, non-null | Redacted file exclusion ledger. |
| `versions` | `VersionManifest` | Required, non-null | Version provenance. |
| `failure` | `ErrorResponse`, or null | Optional, nullable | Failure detail when the run failed. |
| `created_at` | `Timestamp` | Required, non-null | Creation timestamp. |
| `updated_at` | `Timestamp` | Required, non-null | Last update timestamp. |

Invariants: when `state` is `accepted` or `running`, `coverage` is null and pending-run coverage is not fabricated; when `state` is `completed`, `coverage` is non-null; when `state` is `failed`, `coverage` may be null or partial coverage and `failure` may be present. `manifest` never echoes submission files or shared-source content bytes.

## Generated OpenAPI schema shape

The generated OpenAPI 3.1 document represents the data model above with this shape:

- Every named DTO and shared type is emitted once under `components.schemas` using its exact name, including `Id`, `Sha256`, `Unit`, `Timestamp`, `Code`, `SafePath`, `Mode`, `PairStatus`, `View`, `UncertaintyInterval`, `UncertaintyBand`, `RiskUncertainty`, `Disposition`, `ReasonCode`, `ExclusionReason`, and every named object. Fields reference shared schemas by reference rather than duplicating definitions.
- Closed object schemas reject additional properties and list every non-optional property as required, including properties that are required and nullable. Optional properties are not listed as required. Nullable properties allow null in addition to their declared value domain using OpenAPI 3.1 null typing while remaining required when they are not optional.
- `RiskAssessment` is emitted as a tagged discriminated schema whose discriminator is the `status` field and maps `calibrated` to `CalibratedRiskAssessment`, `uncalibrated` to `UncalibratedRiskAssessment`, and `fully_explained` to `FullyExplainedRiskAssessment`, each a closed variant schema. `RiskUncertainty` is represented by the closed schemas `UncertaintyInterval` and `UncertaintyBand`; `PairDetail` and `VerifiedEvidenceSpan` are emitted as closed schemas with explicit properties; no variant is an open map.
- `PairDetail` is emitted as its own closed object schema with the flattened `PairRecord` properties plus required `evidence` containing `VerifiedEvidenceMatch` entries and required `reviews` containing `PairReview` entries; list items use `PairRecord`, which omits `evidence` and `reviews`.
- `OpenApiDocument` is the only open document schema, allowing additional top-level document keys; `ScalarMap` is an open object whose additional properties permit string, number, or boolean values. All other domain objects reject additional properties.
- Enum values are exact string literals from this specification, including `Mode`, `PairStatus`, `View`, `Disposition`, `ReasonCode`, `ExclusionReason`, `RiskAssessment.status`, and review priority bands, with no added aliases or case variants.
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
- Trusted authorization conformance: scope, cross-cohort approval, permitted-collaboration membership, and shared-source registry approval are resolved from trusted server-side records; request `cross_cohort_authorized` and manifest declarations are not authority, and unapproved references yield `422` on `createRun` or audited `403` or scoped `404`.
- Generated-schema shape conformance: `components.schemas` uses exact data-model names with shared schema references reused, closed objects declare rejection of additional properties and complete required lists, nullable required fields remain required and allow null, `RiskAssessment` is a `status`-discriminated choice among three closed variants, `PairDetail` is a flattened closed object, and only `OpenApiDocument` and `ScalarMap` are open.
- Payload schemas are defined once in this specification's data model and referenced by name; the generated OpenAPI 3.1 document is derived from the Rust typed DTO and utoipa annotations rather than a hand-maintained JSON file. Web type generation consumes the standard-output export, with web-owned checks under REQ-059.

### REQ-040 local checks

- The declared review queue operation (`listRunPairs` with query `view` set to `review_queue`) specifies calibrated-priority ordering led by review priority with `pair_id` tie-break, reviewer-capacity `limit`, coverage caveats on every page, and exclusion of `not_evaluated` and fully explained pairs; pair detail provides verified, authorized evidence context with `excerpt_base64` only there and alternative explanations; list items omit evidence, reviews, and excerpt bytes.
- The declared review write operation (`createPairReview`) requires a REQ-027 disposition, non-empty rationale, evidence references, and `definition_version`; returns `201` `PairReview` with `reviewer_id` from the authenticated token, `reviewed_at`, and `advisory_only` value `true`; invalid disposition or evidence references fail with `422`; access, review actions, and denials are audited.
- No route or workflow attaches an automatic consequence to a score, and review recording specifies no immediate online model update from a single case.
- Because the REQ-040 operations are contract-only under REQ-058 in the current scaffold, they are declared in the generated contract and not served until promoted under REQ-063 at the M4 gate.

### REQ-063 promotion checks (gated; not yet applicable)

- Before promotion: M0 approval and M0–M3 gates are evidenced, M3-J1 freeze is recorded with B custody ready, the approved pre-promotion protocol-delta contract version has been implemented and verified while encoded as two live and six contract-only, and explicit M4 approval is recorded; scaffold evidence is retained separately from final demo/release evidence; promotion is not presented as available.
- Protocol-delta evidence: generated OpenAPI export equals the live `GET /api/v1/openapi.json`; all eight operationIds and schema references exist; paths, methods, parameters, and request/response DTO schemas are unchanged by the delta; declared limits, `409`/`413`/`422`/`429` errors, error codes, and auth matrix are present; service/repository/contract checks cover 500-submission, 1 MiB per-file, 32 MiB aggregate, and 64 MiB request limits with correct precedence and the unmounted six routes still refuse.
- Availability promotion evidence: a generated-contract comparison shows only `x-availability` and contract version metadata changed; all eight operations are live; the two existing GET operations keep their exact documented behavior; the six scoped operations enforce their declared success and `400`/`401`/`403`/`404`/`409`/`413`/`422`/`429`/`500` behaviors and closed schemas; no OpenAPI file is cached or committed; undeclared routes still refuse; optional `--web-dir` serving does not change API behavior.
- Limits and errors: request body over 64 MiB returns `413` `request_too_large` without parsing/truncation before acceptance; more than 500 submissions or 32 MiB total decoded bytes including shared sources returns `422` `run_limits_exceeded` before acceptance; per-file over 1 MiB decoded is isolated in the redacted `ExclusionLedger` (`file_too_large`) without failing the request or fabricating evidence; duplicate `run_id` returns `409` `duplicate_run_id`; full eight-job queue returns audited `429` `queue_saturated` without creating a run; missing approved retention expiry returns `422` `retention_not_authorized`.
- Pending, persistence, encryption, queue recovery, and retention: pending `getRun` returns coverage null while coverage/pair/review operations return `409` `run_not_ready`; `createRun` persists transactionally before `202`; one worker resumes `accepted` runs only and marks interrupted `running` runs failed redacted; completed results, coverage, pairs, evidence metadata, reviews, and audit entries commit atomically; SQLCipher database uses an externally supplied key and fails closed without plaintext fallback; purge at retention expiry or demo end removes content/excerpts/derived data and makes later retrieval impossible; no plaintext content, excerpts, or raw tokens appear in logs, telemetry, temporary files, or errors.
- Trusted access and privacy: live six operations use opaque locally provisioned Bearer tokens with stored digest, role set, scope, and revocation state; matrix enforces `run_submitter` for `createRun`, either role for reads, and `reviewer` for `createPairReview`; `401` includes `WWW-Authenticate`; wrong role yields audited `403` `insufficient_role`, scope/cross-cohort denial audited `403` `scope_denied`, out-of-scope resource `404`; unapproved declarations yield `422` with audit; `excerpt_base64` is emitted only in authorized verified `PairDetail`; no content, excerpts, hashes, offsets, or raw bytes appear in errors, logs, telemetry, lists, coverage, manifests, or exclusions.
- Audit, evidence mapping, and review correctness: append-only audit records are written with state changes and cover authentication failures, denials, lifecycle, failures, evidence access, and review actions without content or raw tokens; canonical left/right orientation and `pair_id` are deterministic and filter-independent; core evidence/risk/coverage outputs map exactly to existing DTO fields and invariant violations fail the run with `core_output_invalid` rather than fabricating; review requires ready results, existing in-scope pair, active ontology disposition, rationale, unique in-pair evidence references, active `definition_version`, and `reviewer` role, stores review and audit atomically with server-generated IDs and token-derived `reviewer_id`, preserves chronological history, returns `advisory_only` `true`, and never triggers an automatic consequence, model-artifact change, or online update.
- Milestone gates and approval timing: M4 closes only after M3-J1, protocol-delta implementation/verification, explicit approval, B's post-freeze blinded evaluation draft, and promotion evidence review; M5 UI entry requires M4 and explicit UI approval only, and exit requires B's final evaluation report and rehearsal with guide draft before rehearsal and publication after; no locked-test tuning; M6 is a repeatable two-run final demo with functional local human review and all-role sign-off, does not claim production deployment, and does not replace the full release gate; all approvals, rights, custody, outcomes, and sign-offs remain pending until evidenced.

## External requirement references

- Project layout and Rust scope: [architecture.spec.md](../architecture.spec.md) REQ-053, REQ-055.
- Label ontology and privacy/access requirements enforced at the boundary: [architecture.spec.md](../architecture.spec.md) REQ-027, REQ-046, REQ-047, REQ-048, REQ-049.
- OpenAPI and API-reference language localization: cross-project REQ-061 in [architecture.spec.md](../architecture.spec.md); internal docs remain English.
- Root milestone roadmap (M0–M6), joint demo acceptance, and role ownership: [architecture.spec.md](../architecture.spec.md), [architecture.task.md](../architecture.task.md).
- Typed model/dataset boundaries and web generation: [model/model.spec.md](../model/model.spec.md), [datasets/datasets.spec.md](../datasets/datasets.spec.md), [web/web.spec.md](../web/web.spec.md).
