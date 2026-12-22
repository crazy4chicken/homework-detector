# Server Specification

Canonical design: [architecture.spec.md](../architecture.spec.md). Global tracker: [architecture.task.md](../architecture.task.md). Server tracker: [server.task.md](server.task.md).

Owners of related boundaries: [core](../core/core.spec.md) (detection engine, cohort analysis, evidence), [model](../model/model.spec.md) (encoder/model boundaries), [datasets](../datasets/datasets.spec.md) (dataset split exchange), [web](../web/web.spec.md) (WebUI and generated client), [docs](../docs/docs.spec.md) (documentation site).

## Scope and responsibilities

- `server/` is the Rust backend (REQ-055). It implements the HTTP contract, live-versus-declared operation separation, account authentication and session lifecycle, run ownership authorization, redacted error handling, and the detection-workflow backend boundary for this project.
- This document is the normative REST standard for the server: routes, availability, methods, parameters, request and response payload shapes, status codes, security, and errors. Payload schemas are defined once in [Data model (typed DTO schemas)](#data-model-typed-dto-schemas) (account DTOs under [Account operations](#account-operations)) and referenced by name everywhere else; do not duplicate them in other docs, web code, or a hand-maintained contract file.
- Contract version is `0.2.0` under API base path `/api/v1`. The typed DTOs and handler declarations are annotated through `utoipa` to generate the OpenAPI 3.1 document automatically for all eighteen operations: two public live `GET` operations (`getHealth`, `getOpenApiDocument`), ten live account operations (four authentication/session operations and six user-administration operations defined under [Account operations](#account-operations)), and six detection operations (`createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview`) declared contract-only and not mounted in the Axum router until the M4 gate. Machine-readable `x-availability` metadata is truthful for every operation; public reader documentation is status-neutral over all eighteen operations and does not imply callability or display live/declared counts. OpenAPI JSON is generated from typed Rust declarations, never hand-maintained.
- OpenAPI generation is fresh on every HTTP request to `GET /api/v1/openapi.json` and on every `cargo run --quiet --bin export-openapi` invocation, produced in memory or on standard output only. `export-openapi` is pure and creates or opens no database. No OpenAPI document is cached on disk or committed; no versioned JSON or YAML OpenAPI file exists.
- OpenAPI export: `cargo run --quiet --bin export-openapi` writes the freshly generated OpenAPI 3.1 JSON document to standard output, with no other standard output, including per-operation `x-availability` metadata with value `live` or `contract-only` for all eighteen operations, and exits without starting the server or touching local persistence.
- `GET /api/v1/openapi.json` returns a freshly generated canonical OpenAPI 3.1 document unchanged, identical to the export output for the same build. Web contract types are generated from the JSON emitted by the export binary, as owned by the [web owner](../web/web.spec.md); the server does not own hand-written web types.
- Runtime CLI: the server binary requires a `--bind` flag whose value names a loopback address and port, accepts an optional `--db <path>` flag overriding the local SQLite database path (default `server.sqlite3` in the server startup directory), and accepts an optional `--web-dir` flag naming a directory of built static WebUI assets for same-origin hosting. See [Server CLI](#server-cli) and [Optional same-origin WebUI static serving](#optional-same-origin-webui-static-serving).
- The server owns neither detection, risk, or evidence computation nor model inference; those boundaries remain with [core](../core/core.spec.md) and [model](../model/model.spec.md). Internal detection business code may depend on the local native Rust core library path (default feature set, no Python) to reuse typed preparation and handoff; the server never invents scores, evidence, or execution results.
- An optional convenience deployment mode may serve built static WebUI assets from the `--web-dir` path, for example `web/dist`, same-origin; see [Optional same-origin WebUI static serving](#optional-same-origin-webui-static-serving). No WebUI activation is part of this contract change.

## Requirements (extracted)

**REQ-040 — Review workflow and feedback.** Authenticated run owners and administrators MUST receive a review queue ordered by calibrated priority within capacity, with coverage caveats, alternative explanations, and evidence context. They MUST record dispositions from the label ontology with rationale. Feedback MUST be authorized, versioned, and adjudicated before use; single cases MUST NOT trigger immediate online model updates. Review actions and access MUST be audited.
*Acceptance:* dispositions are recorded with rationale and authenticated reviewer identity in the audit trail; no automatic consequence follows a score; model artifacts do not change from one unreviewed or single case.

**REQ-058 — Server-first HTTP contract and live versus declared operations.** The backend HTTP contract MUST be normative in `server/server.spec.md` and defined by the single OpenAPI 3.1 document generated automatically from typed Rust Axum DTO and handler declarations via `utoipa`; together they are the sole authority for HTTP paths, methods, parameters, request and response schemas, status codes, and API versioning, and no other document, client type, or implementation may define or extend the HTTP surface independently. Contract payloads MUST use UTF-8 JSON with snake_case field names, opaque string identifiers, SHA-256 content hashes, and base64-encoded raw file bytes; run modes MUST use `exhaustive` and `candidate`, and labels MUST use the REQ-027 ontology exactly. Account operations use username/password accounts, server-issued opaque Bearer sessions, and public roles `admin` and `member`; hand-provisioned tokens and role-scope tuples after manual provisioning are replaced with no backward compatibility. The OpenAPI document MUST be generated fresh per HTTP request and per CLI invocation in memory and standard output only, with no cached, on-disk, committed, or versioned JSON or YAML document, and MUST explicitly distinguish live operations from declared contract-only operations. At contract version `0.2.0`, exactly two public `GET` operations (`GET /api/v1/health`, returning a JSON object whose only field is `status` with value `ok`, and `GET /api/v1/openapi.json`, returning the freshly generated canonical OpenAPI 3.1 document) and exactly ten account operations are live; the ten account operations are defined under [Account operations](#account-operations). Run submission, run status and results, evidence retrieval, and review disposition MUST be declared as contract-only asynchronous operations with their request, response, and async status semantics specified through typed Rust declarations only (not mounted in the Axum router), and MUST NOT be served or presented as available unless and until they are promoted to live under REQ-063 through explicit M4 promotion approval and an availability-only contract version update at the M4 gate; no detection promotion is currently in effect. An operation not declared in the contract MUST NOT be served.
*Acceptance:* at contract version `0.2.0`, the server serves exactly the two public live operations and ten live account operations with their documented bodies and errors, and keeps the six detection operations contract-only, marked non-live with `x-availability` value `contract-only`, not mounted or served; `GET /api/v1/openapi.json` returns the freshly generated canonical OpenAPI 3.1 document unchanged and equal to the JSON emitted by `cargo run --quiet --bin export-openapi`; all eighteen operations and their schemas are defined by typed declarations; payloads follow snake_case, opaque identifiers, base64 raw files, SHA-256 hashes, exact mode values, exact role values, and exact label values; no undeclared route responds successfully; public reader documentation is status-neutral over all eighteen operations and machine metadata is truthful. After promotion under REQ-063, the two public operations and ten account operations remain unchanged and live, and the six detection operations are served with `x-availability` value `live` and the same declared schemas and behavior; historical scaffold acceptance evidence for the superseded `0.1.x` two-live/six-contract-only manual-token contract is retained separately and is not current acceptance evidence.

**REQ-063 — Controlled promotion of the six detection operations to live.** The six detection operations (`createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview`) MUST be promoted from contract-only to live only through the controlled availability-only contract version update at the M4 gate after M3-J1 freeze, explicit promotion approval, satisfaction of the server-side prerequisites in this requirement, and conformance. Internal business code for all six operations, including real transactional result ingestion, coverage and pair queries, and review persistence, and the simplified public DTOs defined in this specification (trimmed to real native Core output fields, with no invented metrics and no server-side second ID derivation) MAY be implemented and verified in isolation before the M4 gate while the six routes remain unmounted contract-only; such early work is not promotion, must not mount or serve the routes, must not start a worker, mock model output, fabricate execution results, or add a model, and must reuse the real local native Rust core path for typed preparation and handoff where computation results are ingested. Before availability promotion, a separate pre-promotion protocol-delta contract version MUST be implemented and verified while the six detection operations remain `contract-only` declarations and availability stays twelve live/six contract-only: it restores the optional closed `ErrorDiagnostic` object in `ErrorResponse.error`, required on detection `500` `internal_error`/`core_output_invalid` responses and persisted failed-run failures, with allowlisted fields, correlation, audit, and internal-failure mapping; account operations and all `4xx` responses remain unchanged without `diagnostic`, and the current `0.2.0` wire contract emits no `diagnostic`. The availability-only promotion MUST retain `GET /api/v1/health`, `GET /api/v1/openapi.json`, and all live account operations unchanged and live, retain the pre-promotion diagnostic schema and behavior unchanged, and MUST change only detection operation availability and contract version metadata; no path, method, parameter, DTO schema, enum, status code, error envelope, or security scheme may change at that step. Promotion is not currently in effect and the six detection operations MUST remain contract-only declarations. Once promoted, the six operations MUST execute with durable local server-side persistence, bounded one-worker asynchronous execution and failure semantics, run-owner/administrator access enforcement, audit trail and human-review behavior, and contract evidence defined in this specification. The server calls the project's native Rust core library boundary and may use in-process PyO3 model calls only after A delivers them; it MUST NOT introduce or depend on a separate Python model HTTP, RPC, file, pipe, IPC, JSONL, or SDK service.
*Acceptance:* the superseded scaffold evidence of two live and six contract-only operations remains separately retained as historical evidence; the current `0.2.0` contract defines eighteen operations with twelve live (two public plus ten account) and six detection operations contract-only, simplified trimmed batch/account/ownership DTOs, no manual token/role-scope/cursor/roster clauses, and unmounted detection routes; internal detection business code may be implemented and verified in isolation using transactional local persistence and real native Core typed preparation and handoff with Core-computed pair/evidence IDs, preserved submitted file hashes, and no second identity derivation, with no worker startup, mock output, new model, or route mounting; before availability promotion the pre-promotion protocol-delta contract version is implemented and verified with no wire `diagnostic` in current `0.2.0` builds and with the exact allowlisted `ErrorDiagnostic` requirement on detection `500`/persisted failures and no diagnostic on `4xx` or account responses; availability promotion is backed by recorded explicit M4 promotion approval, completed M3-J1 prerequisites, verified internal and diagnostic conformance, and recorded server choices with no unresolved default; after promotion all eighteen operations are live with the two public and ten account operations unchanged, the generated OpenAPI export and live endpoint match, detection schemas and behavior are identical to the pre-promotion delta schema (including `ErrorDiagnostic`) except availability and contract version metadata, all six detection operations satisfy their declared success and error behavior including limits, `409` duplicate/pending, `413`, `422`, `429`, owner/administrator access, local persistence/restart, failure, diagnostic allowlists/correlation, audit, evidence mapping, and review correctness, and no undeclared route responds successfully; historical scaffold evidence remains separately retained, M4 promotion approval, M5 UI approval, and numerical outcomes remain pending until evidenced, and M6 two-run demo evidence is not substituted for the full release gate.

## REST standard

- API base path is `/api/v1`; all paths are same-origin relative paths. No hardcoded cross-origin base URL, alternate transport, or IPC is part of the HTTP contract.
- Request and response bodies are UTF-8 JSON with `Content-Type` value `application/json`. Field names are `snake_case`.
- Identifiers are opaque strings as defined by `Id`, and must be non-empty. Content and excerpt hashes use the `Sha256` domain. Raw uploaded file bytes are base64-encoded in `content_base64` in requests; response bodies never echo submission or shared-source raw bytes except verified, authorized `excerpt_base64` in `PairDetail` evidence spans.
- All enum values are closed and exact: modes are `exhaustive` and `candidate`; pair statuses are `evaluated`, `partial`, and `not_evaluated`; dispositions use the REQ-027 ontology exactly: `copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, `uncertain`; run states are `accepted`, `running`, `completed`, `failed`; account roles are `admin` and `member`.
- Domain objects are closed: unknown extra properties are rejected. Only `OpenApiDocument` and `ScalarMap` are intentionally open maps as defined below.
- Error responses use the single `ErrorResponse` envelope defined below and never include raw passwords, tokens, token digests, SQL, exception text, or file or database paths. At the current `0.2.0` contract, internal failures expose only redacted `internal_error` or `core_output_invalid` messages and no diagnostic object is defined or emitted. A future pre-promotion protocol-delta contract version, implemented and verified before M4 availability promotion while detection operations remain `contract-only`, restores the optional closed `ErrorDiagnostic` member on detection `500` responses and persisted failed-run failures as defined under [Future pre-promotion protocol-delta: internal error diagnostics](#future-pre-promotion-protocol-delta-internal-error-diagnostics); account operations and all `4xx` responses remain unchanged without `diagnostic`, and availability promotion retains the delta schema unchanged.
- OpenAPI human text (REQ-061): all human-readable OpenAPI metadata and API reference text produced by the server, including `info.title`, `info.description`, operation `summary` and `description`, and parameter, tag, response, and schema descriptions, MUST be written in Simplified Chinese in the utoipa annotations and generated OpenAPI 3.1 document, and in any server-served API reference text derived from them. Internal project documentation, specs, task trackers, and code comments remain English. The wire contract is unchanged: paths, methods, operationIds, parameter names, JSON field names, enum values, status codes, and schema structure stay as specified; only human-readable title, summary, description, and reference text is localized.
- No operation, parameter, response schema, or status code may be defined or extended outside this specification and the typed Rust DTO and handler declarations that generate the OpenAPI 3.1 document.

## Live versus declared operations

The OpenAPI 3.1 artifact marks every operation with `x-availability` metadata whose value is either `live` or `contract-only`.

- At contract version `0.2.0`, live operations are exactly the two public `GET` operations (`GET /api/v1/health`, `GET /api/v1/openapi.json`) and the ten account operations defined under [Account operations](#account-operations) (four `/auth/*` operations and six `/users` operations). Both public operations are unauthenticated; account operations use the session and role rules defined in that section. After an approved REQ-063 promotion at the M4 gate, these twelve operations MUST remain live and unchanged, and the six detection operations become live; no other operation may become live.
- The six detection operations (`createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview`) are declared contract-only asynchronous operations using typed Rust declarations only (not mounted in the Axum router). They MUST NOT be served, simulated, invoked as live, or presented as available unless and until the REQ-063 prerequisites and M4 gate are satisfied and the specification and contract version are explicitly updated. No detection promotion is currently in effect.
- A request for an operation that remains contract-only in the current build or for any undeclared route MUST NOT return a successful response. Locally, such requests return `404 Not Found`; wrong-method requests on a live path return `405 Method Not Allowed`; when a body is returned it uses the redacted `ErrorResponse` envelope. These refusal statuses do not create or imply additional API operations.

| Operation ID | Purpose | Method and path | Availability | Security | Inputs | Success response | Other declared statuses |
|---|---|---|---|---|---|---|---|
| `getHealth` | Report service health. | `GET /api/v1/health` | live | none | none | `200` `HealthResponse` | none |
| `getOpenApiDocument` | Return the freshly generated canonical OpenAPI 3.1 document. | `GET /api/v1/openapi.json` | live | none | none | `200` `OpenApiDocument` freshly generated in memory | none |
| `createRun` | Accept a comparison batch for asynchronous validation and processing. | `POST /api/v1/runs` | contract-only, async | `bearerAuth` | request body `RunCreateRequest` | `202` `RunAccepted` with `Location` header | `400`, `401`, `409`, `413`, `422`, `429`, `500` |
| `getRun` | Get asynchronous run state and artifact metadata. | `GET /api/v1/runs/{run_id}` | contract-only | `bearerAuth` | path `run_id` | `200` `RunDetail` | `401`, `404`, `500` |
| `getRunCoverage` | Get the run coverage ledger. | `GET /api/v1/runs/{run_id}/coverage` | contract-only | `bearerAuth` | path `run_id` | `200` `CoverageLedger` | `401`, `404`, `409`, `500` |
| `listRunPairs` | List pairs and the reviewer queue for a run. | `GET /api/v1/runs/{run_id}/pairs` | contract-only | `bearerAuth` | path `run_id`; query `view`, `status`, `submission_id`, `page`, `limit` | `200` `PairPage` | `400`, `401`, `404`, `409`, `500` |
| `getRunPair` | Get pair detail with verified, authorized evidence. | `GET /api/v1/runs/{run_id}/pairs/{pair_id}` | contract-only | `bearerAuth` | path `run_id`, `pair_id` | `200` `PairDetail` | `401`, `404`, `409`, `500` |
| `createPairReview` | Record a human pair review disposition. | `POST /api/v1/runs/{run_id}/pairs/{pair_id}/reviews` | contract-only | `bearerAuth` | path `run_id`, `pair_id`; request body `PairReviewRequest` | `201` `PairReview` | `400`, `401`, `404`, `409`, `413`, `422`, `500` |

The ten live account operations (`login`, `logout`, `getCurrentUser`, `changePassword`, `createUser`, `listUsers`, `getUser`, `updateUser`, `deleteUser`, `resetPassword`) are listed with their methods, paths, inputs, success responses, and declared errors under [Account operations](#account-operations). Under an approved REQ-063 availability-only promotion at the M4 gate, the six detection operations change from `contract-only` to `live` with identical methods, paths, inputs, outputs, success statuses, error statuses, security requirements, and DTO schemas; the twelve existing live operations remain live and unchanged. No other route, schema, or component is added or altered by promotion beyond operation availability and contract version metadata.

### Shared route parameters

| Name | Location and presence | Value domain | Rules |
|---|---|---|---|
| `run_id` | path, required | `Id` | Opaque run identifier; at most 128 UTF-8 bytes before expansion, otherwise `422` `validation_failed`. |
| `pair_id` | path, required | `Id` | Opaque Core-computed deterministic identifier; at most 128 UTF-8 bytes before lookup, otherwise `422` `validation_failed`. Response `pair_id` values preserve Core's emitted identifier. |
| `view` | query, optional | `View` | Default value `all`. Value `review_queue` lists evaluated and partial pairs ordered by calibrated review priority with `pair_id` tie-break, excludes `not_evaluated` and fully explained pairs, and carries coverage caveats. |
| `status` | query, optional | `PairStatus` | Filter by pair status. A `status` value of `not_evaluated` is the authorized enumeration path for missing coverage. |
| `submission_id` | query, optional | `Id` | Filter to pairs containing this submission on either side; does not change pair identity, ordering, or left and right labels. At most 128 UTF-8 bytes before expansion/lookup, otherwise `422` `validation_failed`. |
| `page` | query, optional | integer of at least 1 | One-based page number. Default value `1`. |
| `limit` | query, optional | integer from 1 through 200 inclusive | Default value `50`. Page size; in the review queue view this is the reviewer capacity. |

Parameter alias names map to wire fields as follows: `RunId` is the alias for path field `run_id`, `PairId` is the alias for path field `pair_id`, `View` is the alias for query field `view`, `PairStatus` is the alias for query field `status`, `SubmissionIdFilter` is the alias for query field `submission_id`, `Page` is the alias for query field `page`, and `Limit` is the alias for query field `limit`. Malformed or out-of-domain query values return `400` `malformed_request`.

Paging: results are deterministic and stably ordered. `page` is one-based, defaults to `1`, and echoes the requested page; `limit` is the page size, defaults to `50`, and is in `1` through `200`; `total` is the number of matching pairs after applying `view`, `status`, and `submission_id` filters; `items` is the requested slice. A page beyond the last page returns an empty `items` list with the unchanged `total` and echoes `page` and `limit`. Changing filters places a request on a new result set; page requests are independently authorized on every request, and pagination parameters never grant access. No cursor is used or returned.

### Async semantics for declared run operations

- `createRun` accepts a batch manifest and submissions and returns `202 Accepted` with `RunAccepted` whose `status` is `accepted` and a canonical `Location` header. One run is one comparison batch; there is no cross-run comparison or cross-run roster. Validation occurs before scoring; request-level failures use `400` `malformed_request`, `409` `duplicate_run_id`, or `422` `validation_failed`/`run_limits_exceeded`; `shared_sources` are optional caller-supplied reference/template content bounded to the batch and are not subject to trusted registry or approval lookup; per-file defects are isolated in the redacted run exclusion ledger rather than failing the request.
- `getRun` reports asynchronous lifecycle state via `state`, whose value is one of `accepted`, `running`, `completed`, or `failed`. Pending runs in `accepted` or `running` state report `coverage` as null rather than fabricated counts; `completed` reports a `CoverageLedger`; `failed` may report null or partial coverage and may carry `failure` using the redacted `ErrorResponse`. `RunDetail.manifest` is a response-only `ManifestSummary` containing no shared-source files or content bytes, and `exclusions` is the redacted `ExclusionLedger` containing only typed owner identifiers, safe paths, reasons, and redacted codes; no content, excerpts, hashes, offsets, or raw bytes.
- Coverage, pair, and review operations are accessed only by the run owner or an administrator after the run exists in the backend. They are contract-only declarations at contract version `0.2.0` and are not served live until promoted under REQ-063 after its prerequisites and M4 gate.

## Status codes and error model

| Status | Meaning | Where declared |
|---|---|---|
| `200` | Successful response | Live GET operations, `login`, updated user read |
| `201` | Resource created or review recorded in the audit trail | `createUser`, `createPairReview` |
| `202` | Run accepted for asynchronous processing, with `Location` header | `createRun` |
| `204` | Successful operation with no body | `logout`, `changePassword`, `deleteUser`, `resetPassword` |
| `400` | Malformed JSON, invalid request syntax, unknown properties, or invalid or out-of-domain query values (`malformed_request`) | `createRun`, `listRunPairs`, `createPairReview`, `login`, `changePassword`, `createUser`, `updateUser`, `resetPassword` |
| `401` | Missing, unrecognized, expired, revoked, or invalidated Bearer session (`unauthenticated`); includes `WWW-Authenticate` header | All protected account operations and all six detection operations |
| `403` | Authenticated account lacks the role required by the operation (`insufficient_role`) | `/users` operations for non-admin accounts |
| `404` | Target account, run, pair, or evidence is absent, using the same `not_found` response; for detection resources, absent or not owned and not administrator-accessible are concealed identically; audited when a denial is recognized; also transport-level refusal for unserved routes | Account user lookups; run, coverage, pair, and review operations |
| `409` | Existing username (`username_taken`), last enabled administrator protection (`last_admin`), duplicate run (`duplicate_run_id`), or result operation while the run is not ready (`run_not_ready`) | Account operations as listed; `createRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview` |
| `413` | HTTP request body exceeds the 64 MiB server request limit (`request_too_large`); rejected before parsing or acceptance, with no truncation | `login`, `changePassword`, `createUser`, `updateUser`, `resetPassword`, `createRun`, `createPairReview` |
| `422` | Request-level validation failure (`validation_failed`), exceeding 500 submissions or 32 MiB total decoded bytes including shared sources (`run_limits_exceeded`), or inactive label definition version (`definition_version_mismatch`); per-file defects belong in the redacted exclusion ledger instead | `createRun`, `createPairReview`, and account operations per their value-domain rules |
| `429` | Run queue has one worker and eight waiting jobs at capacity (`queue_saturated`); rejected before acceptance and audited | `createRun` |
| `500` | Unexpected server failure or failed core-output invariant validation (`internal_error` or `core_output_invalid`); the message is redacted | All account and detection operations |

The account operations' exact error codes, precedence, and value-domain rules are fixed under [Account operations](#account-operations). Detection operations are contract-only metadata at contract version `0.2.0`; their declared statuses and codes become enforced live responses only after the M4 gate and availability promotion. Internal detection failure precedence and the current `0.2.0` error/status mapping (without `diagnostic`) are fixed under [Internal error handling, correlation, and status mapping](#internal-error-handling-correlation-and-errorstatus-mapping). Before availability promotion, a separate pre-promotion protocol-delta contract version adds `ErrorDiagnostic` to detection `500` and persisted failed-run responses as fixed under [Future pre-promotion protocol-delta: internal error diagnostics](#future-pre-promotion-protocol-delta-internal-error-diagnostics); the current `0.2.0` wire contract emits no `diagnostic`, account operations remain unchanged, and availability promotion retains the delta schema. The refusal behavior for unserved routes remains as stated in [Live versus declared operations](#live-versus-declared-operations).

`ErrorResponse` is the sole error envelope defined below. Its `error.code` and each field-error `code` are `Code` values: snake_case identifiers that begin with a lowercase letter and continue with lowercase letters, digits, or underscores. `error.message` is redacted and at most 512 characters. `request_id` is a non-empty opaque server-assigned correlation identifier: it equals the `error.request_id` of that request's error response, the `request_id` recorded in the request's audit records when the request is audited, and, for a persisted run failure, the stored failure's `error.request_id`; it is generated for every request including `401`, `403`, `404`, and `500`, never derived from submitted content or credentials, and never contains a raw password or session token. Optional `field_errors` entries contain `field`, `code`, and optional redacted `message` of at most 256 characters. At contract version `0.2.0`, `error` carries no `diagnostic` member and the generated OpenAPI schema defines no `ErrorDiagnostic`; the pre-promotion protocol-delta version adds the optional closed `diagnostic` member only on detection `500`/persisted failed-run responses as defined under [Future pre-promotion protocol-delta: internal error diagnostics](#future-pre-promotion-protocol-delta-internal-error-diagnostics), omits it on all `4xx` and account responses, and availability promotion retains that schema unchanged. Error messages and field errors MUST NOT contain raw passwords, session tokens, token digests, SQL, exception text, file or database paths, or content. Detection run, pair, or evidence resources absent or not accessible to the caller return the identical concealed `404` `not_found` response (audited when a denial is recognized). Response bodies other than `PairDetail`, including errors, coverage, pair lists, run detail, and manifests, never include `excerpt_base64` or raw content bytes.

## Account operations

This section defines the member/admin account surface under `/api/v1` for contract version `0.2.0`. The former hand-provisioned opaque token model is replaced, with no backward compatibility: username/password accounts, role-based access, and server-issued Bearer sessions replace externally generated provisioned tokens. The contract retains the two public `GET` operations (`getHealth`, `getOpenApiDocument`) and makes exactly ten account operations live. The six detection operations (`createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, `createPairReview`) remain declared contract-only and unmounted until the M4 gate; they are not account operations, and their availability and contract are defined by the detection sections of this specification. OpenAPI is generated fresh from typed Rust declarations in memory/stdout for all eighteen operations; `export-openapi` remains pure with no database side effects, and `x-availability` metadata is truthful. Human-readable OpenAPI metadata and reader documentation remain Simplified Chinese while wire identifiers stay English; public reader documentation is status-neutral and safe, with no secret disclosure.

### Session and credential rules

- Usernames are case-sensitive exact strings of 1 through 64 Unicode scalar values, nonblank, containing no control characters or whitespace. Inputs are never trimmed. Uniqueness is exact and case-sensitive among existing accounts.
- Passwords are strings of 8 through 128 Unicode scalar values. Passwords are stored only as salted Argon2id hashes; plaintext passwords are never persisted, logged, or returned. There is no forced first-login password change.
- A session token is an opaque Bearer credential formed from 32 random bytes rendered as exactly 64 lowercase hexadecimal ASCII characters. Only the SHA-256 digest of the exact 64-character token string is persisted; the plaintext token is returned only by `login` and is never logged or stored in plaintext.
- Session lifetime is 604800 seconds. `login` returns `expires_in` equal to that lifetime in seconds. Expired, unrecognized, malformed, revoked, or otherwise invalidated tokens yield `401` `unauthenticated`; `401` responses carry the standard `WWW-Authenticate` header. `login` creates a new session without invalidating the account's other sessions.
- `logout` invalidates only the current session. Password change, password reset, disabling (`enabled` set to `false`), role change, and physical deletion invalidate all sessions of the affected account immediately. Re-enabling an account does not restore prior sessions.
- Public role literals are exactly `admin` and `member`. New accounts created by `createUser` are enabled (`enabled` true) and use the supplied role. A request without a valid session is `401`; a valid session whose account is not `admin` receives `403` `insufficient_role` on all `/users` operations.
- On first startup only, the single bootstrap administrator account uses the fixed literal username `admin` (a username value, distinct from the `admin` role literal) and has the `admin` role and `enabled` true; its generated high-entropy password is never logged or returned and is written only to the adjacent `<db>.bootstrap` file as defined under [Local persistence, startup bootstrap, and export purity](#local-persistence-startup-bootstrap-and-export-purity).
- Historic task identifiers, review identifiers, and audit records are retained across account changes and physical deletion. Tasks orphaned by physical deletion are accessible only to administrators. A reused username after physical deletion creates a new account and never transfers historic ownership.

### Strict DTO definitions

All account request and response objects are closed objects with snake_case field names: unknown extra properties are rejected, every listed field is required and non-null unless explicitly marked optional, and optional non-null fields must not be present as null. No account DTO carries a password hash, token digest, or secret. `user_id` uses the shared `Id` type (non-empty opaque string). Errors use the existing `ErrorResponse` envelope unchanged.

| DTO | Fields and exact constraints |
|---|---|
| `User` | Response-only output. `user_id` (`Id`), `username` (string obeying the username domain), `role` (`admin` or `member`), and `enabled` (boolean). No password, session, or audit fields. |
| `LoginRequest` | `username` (string obeying the username domain, required, non-null) and `password` (string obeying the password domain, required, non-null). |
| `LoginResponse` | `access_token` (string of exactly 64 lowercase hexadecimal ASCII characters, required, non-null), `expires_in` (integer number of seconds, exactly 604800 at issuance, required, non-null), and `user` (`User`, required, non-null). |
| `ChangePasswordRequest` | `current_password` (string, required, non-null) and `new_password` (string obeying the password domain, required, non-null). |
| `UserCreateRequest` | `username` (string obeying the username domain, required, non-null), `password` (string obeying the password domain, required, non-null), and `role` (`admin` or `member`, required, non-null). |
| `UserUpdateRequest` | Optional `role` (`admin` or `member`, non-null when present) and optional `enabled` (boolean, non-null when present); at least one of the two fields must be present, and an explicit null for either field is invalid. |
| `UserListResponse` | `users` (list of `User`, required, non-null), in stable ascending username order (deterministic, independent of storage order). |
| `ResetPasswordRequest` | `new_password` (string obeying the password domain, required, non-null). |

### Error model and precedence

Account operations preserve the standard `ErrorResponse` envelope with exact codes: `malformed_request` (`400`), `unauthenticated` (`401`), `insufficient_role` (`403`), `not_found` (`404`), `username_taken` or `last_admin` (`409`), `validation_failed` (`422`), `request_too_large` (`413`), and `internal_error` (`500`). Malformed JSON, wrong JSON types, missing required fields, unknown properties, or invalid enum literals return `400` `malformed_request`; value-domain violations (username or password rules, an update with neither field or with null fields) return `422` `validation_failed`. `404` `not_found` covers absent target users. `413` `request_too_large` applies before parsing when a request body exceeds the server request-body limit (64 MiB), with no truncation. `500` returns only a redacted `internal_error` message. No error, log entry, field error, or message discloses passwords, tokens, token digests, SQL, exception text, or file/database paths.

Precedence for protected account operations is deterministic: request-body cap (`413`), authentication (`401`), role authorization (`403`), JSON/shape syntax (`400`), target lookup (`404`), value validation (`422`), conflict checks (`409`), then success or redacted internal failure (`500`). For `login`, where no Bearer session exists, precedence is request-body cap (`413`), JSON/shape syntax (`400`), value validation (`422`), credential verification (`401`), then redacted internal failure (`500`). Out-of-domain login `username` or `password` values fail `422` `validation_failed`; valid-domain unknown username, disabled or deleted account, and incorrect password all return the same redacted `401` `unauthenticated` without disclosing which condition occurred.

### Account endpoints

`{user_id}` path parameters use the shared `Id` type. Operations with `204` success return no response body.

| Operation ID | Method and path | Access | Inputs | Success | Declared errors |
|---|---|---|---|---|---|
| `login` | `POST /api/v1/auth/login` | Unauthenticated (public) | `LoginRequest` body | `200` `LoginResponse` | `400`, `401`, `413`, `422`, `500` |
| `logout` | `POST /api/v1/auth/logout` | Valid account session | None | `204` no body | `401`, `500` |
| `getCurrentUser` | `GET /api/v1/auth/me` | Valid account session | None | `200` `User` | `401`, `500` |
| `changePassword` | `POST /api/v1/auth/password` | Valid account session | `ChangePasswordRequest` body | `204` no body | `400`, `401`, `413`, `422`, `500` |
| `createUser` | `POST /api/v1/users` | `admin` session only | `UserCreateRequest` body | `201` `User` | `400`, `401`, `403`, `409`, `413`, `422`, `500` |
| `listUsers` | `GET /api/v1/users` | `admin` session only | None | `200` `UserListResponse` | `401`, `403`, `500` |
| `getUser` | `GET /api/v1/users/{user_id}` | `admin` session only | Path `user_id` | `200` `User` | `401`, `403`, `404`, `500` |
| `updateUser` | `PATCH /api/v1/users/{user_id}` | `admin` session only | Path `user_id`; `UserUpdateRequest` body | `200` updated `User` | `400`, `401`, `403`, `404`, `409`, `413`, `422`, `500` |
| `deleteUser` | `DELETE /api/v1/users/{user_id}` | `admin` session only | Path `user_id` | `204` no body | `401`, `403`, `404`, `409`, `500` |
| `resetPassword` | `POST /api/v1/users/{user_id}/reset-password` | `admin` session only | Path `user_id`; `ResetPasswordRequest` body | `204` no body | `400`, `401`, `403`, `404`, `413`, `422`, `500` |

Operation-specific behavior:

- `login` validates the exact username and password domains first (`422` `validation_failed` when out of domain), then verifies the exact username and Argon2id password, creates a new session, and returns the plaintext `access_token`, `expires_in` (604800), and `user`. Valid-domain wrong password, unknown username, disabled account, or deleted account attempts fail as `401` `unauthenticated` without disclosing which condition occurred.
- `logout` invalidates only the Bearer token used for the request; other active sessions of the same account remain valid.
- `getCurrentUser` returns the `User` for the authenticated session's account.
- `changePassword` requires the correct `current_password` else `401` `unauthenticated`, validates `new_password`, stores the new salted Argon2id hash, invalidates all sessions of that account immediately including the requesting session, and returns `204`. For the bootstrap administrator the password/account mutation commits transactionally and records the bootstrap-file cleanup task atomically in the same transaction; removal of the verified original bootstrap file may be deferred, and the operation still returns `204` once committed even if cleanup is deferred or fails, with cleanup retried without rolling back the password change per the bootstrap rules below.
- `createUser` generates a new opaque immutable `user_id`, stores the username (exact case-sensitive uniqueness), password hash, and role, sets `enabled` true, and returns `201` with the `User`. An existing username returns `409` `username_taken`. Usernames of physically deleted accounts may be reused.
- `listUsers` returns every account in stable ascending username order with only the four `User` fields; no secrets or password material are included.
- `getUser` returns the stored `User` or `404` `not_found` when no live account has that `user_id` (including retired IDs of physically deleted accounts).
- `updateUser` applies the optional `role` and/or `enabled` fields (at least one, no null), returning the updated `User`. A role change or disabling invalidates all sessions of that account immediately; re-enabling does not restore sessions. If the request would demote or disable the last enabled `admin`, it returns `409` `last_admin` and changes nothing. Updating fields to their existing values is not a role change or disable.
- `deleteUser` performs physical deletion of the account record, invalidates all its sessions immediately, returns `204`, and, for the bootstrap administrator, commits deletion and records the bootstrap-file cleanup task atomically in the same transaction (with physically verified original-file removal deferred and retried without rolling back the committed deletion; the operation still returns `204` once committed even if cleanup is deferred or fails). Deleting the last enabled `admin` returns `409` `last_admin` and changes nothing. Deletion retires the opaque `user_id` permanently: it is never reused. Historic task and review identifiers and audit records are retained; orphaned tasks are accessible only to administrators; a later account with the same username has no historic ownership.
- `resetPassword` sets the target account's password to the validated `new_password` (salted Argon2id), invalidates all target sessions immediately, and, when the target is the bootstrap administrator, records the bootstrap-file cleanup task atomically in the same transaction before returning `204`; physical cleanup removes only the verified original bootstrap file and may be deferred/retried without rolling back the password reset, with the operation still returning `204` once committed even if cleanup is deferred or fails. No current password is required because the caller is an authorized administrator.

### Last-admin and physical deletion protections

- Never remove, demote, or disable the last enabled administrator. `updateUser` returns `409` `last_admin` when a role change or `enabled` false would leave zero enabled administrators; `deleteUser` returns `409` `last_admin` when deleting the last enabled administrator. These checks are evaluated against enabled administrators and leave state unchanged on refusal. The same protections apply through the local CLI.
- `deleteUser` is physical deletion (no soft-delete tombstone account). The opaque immutable `user_id` is never reused, while the username becomes available for reuse only after physical deletion. Historic task and review IDs and audit records are retained, admin-only access to orphaned tasks is preserved, and no historic ownership transfers to a reused username.

### Local persistence, startup bootstrap, and export purity

- The server uses a local SQLite database. By default it is `server.sqlite3` in the server startup directory; `--db <path>` overrides the path. There is no migration: before serving, an existing database must be validated for the required tables, columns, constraints, and append-only audit triggers/schema ownership; missing, incompatible, or unprovably owned schema fails closed rather than being migrated, silently rewritten, or adopted. `export-openapi` remains pure and creates/opens no database.
- Before database open/initialization and before serving, reject configuration where the database path, any SQLite sidecar (for example `-wal`, `-shm`, `-journal`), the adjacent `<db>.bootstrap` file, or bootstrap ownership/pending-cleanup sidecar files reside in or overlap `--web-dir`; fail closed with no initialization or serving.
- On first startup only, when initializing a new database, the server initializes one bootstrap administrator account with the fixed literal username `admin` (separate from the `admin` role), the `admin` role, `enabled` true, and a high-entropy generated password. The generated password is written only to an exclusive adjacent `<db>.bootstrap` file with mode `0600` containing that password only; it is never logged or stored elsewhere in plaintext. An existing bootstrap file is never overwritten. First-start creation records ownership atomically so restart recovery resumes only provably owned initialization; an unowned or conflicting bootstrap/database/sidecar artifact at first start fails closed without overwriting or adopting it. On restart with an existing database, the bootstrap administrator and bootstrap file are not reset or recreated.
- Bootstrap cleanup is recorded as a pending cleanup task atomically in the same transaction as the bootstrap administrator's password change, password reset, or physical deletion; that account operation succeeds and returns `204` once committed even if physical file cleanup is deferred or fails. Cleanup verifies and removes only the original bootstrap file proven to belong to that recorded initialization (matching recorded identity/content), never a same-name replacement or unverified file; if verification fails or the path is replaced, the replacement is not deleted. Pending cleanup is retried on restart and cleared atomically after verified removal, without rolling back the committed account change.

### Local user management CLI

- The former offline `server token provision` and `server token revoke` subcommands are replaced with no backward compatibility. The server binary provides local account administration: `server user create|list|get|update|reset-password|delete --db <path> [file|-]`.
- `--db <path>` is required and names the local SQLite database. It runs as a trusted local database operator with no extra authentication. `list` takes no input. Every other subcommand takes exactly one input source: literal `-` for standard input or an ordinary file path, containing exactly one strict UTF-8 JSON object with no duplicate keys, unknown properties, wrong types, or trailing content.
- CLI inputs mirror the API request semantics with `user_id` inside the JSON object instead of a URL path identifier: create accepts `username`, `password`, and `role`; get and delete accept `user_id`; update accepts `user_id` plus optional `role` and/or `enabled` with at least one present and no null; reset-password accepts `user_id` and `new_password`. Outputs expose only the safe `User` fields (or the `User` list in stable username order) and success/failure status. Passwords, session tokens, digests, and other secrets are never accepted through command-line arguments or environment variables and never printed to standard output or standard error.
- CLI behavior mirrors the API admin semantics: the same closed-input validation, physical deletion, last-admin protection (`409`-equivalent refusal), immediate session invalidation on password change/reset, disable, role change, and deletion, transactional bootstrap cleanup task recording/verified original-file removal/deferred retry rules (the CLI operation succeeds once the account transaction commits even if cleanup is deferred), username reuse after physical deletion, permanent user ID retirement, and retention of historic task/review IDs, audit records, and admin-only orphaned tasks. Errors are sanitized and never disclose secrets, SQL, exception text, or file/database paths. Human-facing server/account documentation remains safe Simplified Chinese without exposing secrets or implementation state.

## Access, ownership, and audit

- The two public operations (`getHealth`, `getOpenApiDocument`) and `login` require no session. All other account operations and all six detection operations require a valid opaque Bearer session (`bearerAuth`, HTTP bearer), whether the detection operations are contract-only at contract version `0.2.0` or live after promotion. Missing, unrecognized, expired, malformed, revoked, or invalidated sessions return `401` `unauthenticated` with a `WWW-Authenticate` header.
- Account roles are `admin` and `member`. Every `/users` operation requires an `admin` session; a valid non-admin session returns audited `403` `insufficient_role`. The authenticated session's account is the sole source of identity; client-supplied user, owner, or reviewer fields are never trusted.
- Detection ownership: any enabled authenticated account (admin or member) may create a run; the run owner is the authenticated account's `user_id`. A run, its coverage, its pair list, pair detail, evidence, and review operations are accessible only to the run owner or any `admin`. A member who is neither owner nor administrator receives the identical concealed `404` `not_found` response as for an absent run, pair, or evidence, without revealing existence; a recognized ownership denial is audited. Runs orphaned by physical deletion of their owner are accessible only to administrators. Historic run, review, and audit identifiers are retained and never transfer ownership to a reused username. There is no separate run-submitter/reviewer role and no cooperative roster, cohort membership, cross-cohort declaration, collaboration approval, or shared-source registry approval model; one run is one comparison batch, and human reviewers assess permitted collaboration.
- Comparison scope is the batch itself: all submissions in a run are compared within that run only; runs never share submissions, pairs, or results. Optional caller-supplied `shared_sources` are reference/template content bounded to that batch and are never treated as submissions or as cross-run scope.
- The server enforces the access, audit, redaction, and no-external-leakage obligations of [architecture.spec.md](../architecture.spec.md) (REQ-040, REQ-046, REQ-047, REQ-048, REQ-049) at the HTTP boundary when detection operations are live and through internal business services before promotion: denial and ownership refusal are audited when recognized; access to evidence and review actions is audited; API payloads expose only opaque identifiers; reviewer identity comes from the authenticated account, not from a client-supplied field; content, passwords, and session tokens are never written to logs, telemetry, or error messages and are not sent to third-party services without explicit authorization.
- **Evidence excerpt authorization and verification.** `excerpt_base64` appears only in `getRunPair` `PairDetail` evidence spans (`VerifiedEvidenceSpan`). Before returning it, the server authorizes access to that run and pair and verifies that the decoded excerpt bytes match the immutable raw bytes in the half-open byte range beginning at `start_byte` and ending at `end_byte` for `content_sha256`, that their byte length equals `excerpt_length`, and that their SHA-256 equals `excerpt_sha256`; mismatched or unauthorized excerpts are never emitted. `excerpt_base64` is absent from pair list items, run, coverage, manifest, and exclusion responses, errors, logs, and telemetry.
- Reviewer actions are advisory. No API operation attaches an automatic sanction, grade change, or disciplinary record to a score, and a single review does not trigger an immediate online model update.

## Review workflow contract (REQ-040)

- Review queue: `listRunPairs` with query `view` set to `review_queue` returns evaluated and partial pairs ordered by calibrated review priority with deterministic `pair_id` tie-break; `limit` acts as reviewer capacity; `PairPage.coverage_caveats` is present on every page; fully explained and `not_evaluated` pairs are excluded from the queue. Pagination uses one-based `page` (default `1`), `limit` (default `50`, range `1` through `200`), and `total`; no cursor is used. Pair list items omit evidence, reviews, and `excerpt_base64`; `getRunPair` returns `PairDetail` with verified, authorized evidence spans carrying `excerpt_base64` only there, alternative explanations, and recorded review history. Fully explained pairs carry no copying-positive risk or band; `calibrated_risk` is null for fully explained pairs and for unscored pairs without a risk estimate, and `fully_explained` is true only when Core reports the fully explained explanation status.
- Review disposition: `createPairReview` accepts `PairReviewRequest` containing `disposition` from the REQ-027 ontology, non-empty `rationale` up to 4000 characters, unique `supporting_evidence_ids`, and `definition_version`. The server's active label-definition authority is the fixed version `homework-ontology/1`, stored and read locally in the trusted store (never derived from the client, request body, run, or handoff); the server validates that the disposition is from the ontology, that `definition_version` equals that active version, and that referenced evidence belongs to the pair and run; invalid disposition, rationale, or evidence references yield `422` `validation_failed`, and an inactive `definition_version` yields `422` `definition_version_mismatch`. The response `PairReview` has `reviewer_id` equal to the authenticated account's `user_id`, `reviewed_at`, and `advisory_only` value `true`, and is recorded in the append-only audit trail; success is `201`. Multiple reviews are retained as chronological history, and `PairRecord.review_status` becomes `reviewed` once any review is stored. Feedback is authorized, versioned, requires adjudication before use, and no single unreviewed or single review changes model artifacts.
- Both review operations remain contract-only at contract version `0.2.0` and become live only through approved REQ-063 promotion at the M4 gate; their live behavior must satisfy this contract with the `0.2.0` schema and no schema change at promotion. Internal review persistence and history services may be implemented and verified before promotion under [Controlled six-operation promotion (REQ-063)](#controlled-six-operation-promotion-req-063).

## Controlled six-operation promotion (REQ-063)

Promotion is not currently in effect. This section defines the gated obligations for promoting `createRun`, `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview` from contract-only to live. At contract version `0.2.0`, the server MUST serve only the two public operations and ten live account operations, MUST NOT mount or dispatch the six detection operations, and MUST present their availability truthfully as `contract-only` in the OpenAPI document. The simplified public DTO definitions in this specification apply to the six declarations immediately.

### Early internal implementation and schema scope

- Internal, model-independent Rust business code for all six detection operations MAY be implemented and verified in isolation before the M0–M3 readiness tasks and M3-J1 freeze, consistent with early independent Rust unit work in [architecture.spec.md](../architecture.spec.md) (REQ-062). This permission includes real transactional persistence and services for run acceptance/state, result ingestion, coverage and pair queries, evidence projection, review persistence and history, audit, local SQLite account/session infrastructure, and the simplified public DTOs defined in this specification, trimmed to fields with real native Core output sources and no invented metrics.
- Internal detection business code may depend on the local native Rust core library path (default feature set, no Python) to reuse typed run preparation and handoff for result ingestion and invariant validation. Results are posted/ingested only through this real native Core typed boundary; test-only records and fixtures must not fabricate execution, model output, or scores as if they were live results. The server passes submitted `content_sha256` values to Core unchanged (Core performs its own `HashMismatch` check), sets the batch Core `assignment_id` and `cohort_id` to the run's `run_id` within the single-batch internal scope, rejects duplicate `shared_sources` `registry_id` values as `422` validation_failed, copies Core-computed pair and evidence IDs without a second server derivation, and stores pending runs with `VersionManifest.replay_provenance` null.
- This permission is strictly isolated: it MUST NOT mount any of the six detection routes, serve them, present them as live, start a background worker or execution loop, run an experiment or integrated run, invoke model code, emit or fabricate model output, add a new model, activate the WebUI, or alter the two public or ten live account operation behaviors. It MUST NOT change the six operations' availability from `contract-only` or change the generated contract's declared schemas away from this specification.
- Early internal work is NOT promotion, NOT conformance sign-off for live execution, and NOT premature M4 evidence. The six operations remain unmounted contract-only declarations; M4 promotion approval, M5 UI approval, and numerical outcomes remain pending until evidenced.
- The superseded historical scaffold contract (`0.1.x`: two live public operations, six contract-only detection operations, hand-provisioned opaque tokens, role-scope tuples, cursors, and roster/approval declarations) and its verification evidence remain separately retained as historical notes only; no clause of that model applies as current behavior or current acceptance.

### Version sequencing and approval timing

- Contract version `0.2.0` defines the account surface and the simplified, Core-faithful detection DTO schema: two public live operations, ten live account operations, six detection operations contract-only with trimmed batch, pagination, review, ownership, and Core-handoff DTOs (pending `replay_provenance` null), and no hand-provisioned token, role-scope, cursor, or roster clauses. The current `0.2.0` wire contract emits no `diagnostic` and its generated schema contains no `ErrorDiagnostic`.
- A separate **pre-promotion protocol-delta contract version** MUST next be implemented and verified before M4 availability promotion while availability remains twelve live operations (two public plus ten account) and six detection operations contract-only/unmounted: it adds the optional closed `ErrorDiagnostic` object to `ErrorResponse.error` for detection `500`/persisted failed-run responses with the exact allowlists, correlation, audit, and internal-failure mapping under [Future pre-promotion protocol-delta: internal error diagnostics](#future-pre-promotion-protocol-delta-internal-error-diagnostics), leaves account operations and all `4xx` responses unchanged and diagnostic-free, and changes no other schema. That delta MUST NOT be implemented as a mixed live availability state.
- After M3-J1 freeze, explicit M4 promotion approval, conformance verification, and evidence, an **availability-only promotion** at the M4 gate changes the six detection operations from `contract-only` to `live` and updates contract version metadata, retaining the two public operations, ten account operations, and the verified pre-promotion delta DTO schema (including `ErrorDiagnostic`) and behavior unchanged. A build MUST NOT present a mixed state where some detection operations are live and others remain contract-only, and MUST NOT mount the detection routes before promotion.
- M0 records scope and protocol decisions; this specification is authoritative and no multi-party or owner confirmation gate is required. No mock model, substitute evaluator, or fabricated scores are permitted. M1 is independent same-assignment/cohort smoke only, not an integrated pilot; M2 integrated pilot uses PyO3 in process only after A delivers the corresponding actual Python function through the same typed API, with no SDK, IO/IPC, or JSONL bridge; M2 locks the grouped formal split before fitting; M3-J1 freezes pipeline and protocol, independent of completed evaluation. Only after that freeze may B run the independent test evaluation; the evaluation report is drafted at M4 and final at M5, and MUST NOT tune on test data. M4 promotion requires M3-J1 completion, the implemented and verified internal detection services and pre-promotion protocol-delta contract version (including diagnostics), explicit promotion approval, and conformance. M5 UI entry requires the M4 promotion gate and explicit UI approval only; exit from M5 requires the final evaluation report and rehearsal, with the draft guide before rehearsal and publication after. M6 is a repeatable two-run local demo and not a production deployment. M4 promotion approval, M5 UI approval, and numerical outcomes remain pending until evidenced.
- The promoted server calls the project's native Rust core library boundary for computation and replay. It MUST NOT depend on or introduce a separate Python model HTTP, RPC, file, pipe, IPC, JSONL, or SDK transport; Python model code may be invoked only through the defined in-process PyO3 boundary after A delivers it.
- This specification fixes the server choices below; any remaining unstated choice remains unresolved and MUST NOT be silently defaulted into implementation.

### Input limits, error precedence, and access rules

- Hard per-run limits: at most 500 submissions; at most 1 MiB decoded bytes per file; at most 32 MiB total decoded bytes including shared-source files; at most 64 MiB for the HTTP request body. Limits are exact bounds, never silently truncated, and are enforced before acceptance or per file as stated.
- Precedence and failure cases: the following deterministic stage order resolves simultaneous failures on the six detection operations once they are live. Stages are evaluated in order; a matched failure at an earlier stage wins, and only stages applicable to the operation and request are evaluated:
  1. **Hard request-body cap:** an HTTP body over 64 MiB returns `413` `request_too_large` before JSON parsing, authentication, syntax, validation, or acceptance, with no truncation. `413` is declared on detection operations with request bodies (`createRun`, `createPairReview`) and on the body-bearing account operations.
  2. **Authentication:** missing, unrecognized, expired, revoked, or invalidated Bearer sessions return `401` `unauthenticated` with `WWW-Authenticate`, and the authentication failure is audited with `request_id` and `principal_id` null or the resolved principal; otherwise any valid account session is admitted to detection operations (there is no run-submitter or reviewer role restriction and no `403` `insufficient_role` on detection operations). This stage precedes syntax, resource, readiness, and validation checks.
  3. **Syntax:** malformed JSON, unknown properties, invalid types, or invalid or out-of-domain query/path values return `400` `malformed_request`. Query parameter validation (including `page` and `limit` bounds, `view` and `status` literals) is local syntax validation only; it never resolves a run or grants access and never precedes authentication.
  3a. **Detection identifier length bound:** after syntax and before any resource lookup, expansion, or Core call, every client-supplied detection identifier value (`run_id`, `pair_id`, `submission_id`, `author_key`, `file_id`, `registry_id`, query values, and other detection request identifiers, including raw payload identifiers) is measured in UTF-8 bytes before expansion and must be at most 128 bytes; a longer value returns `422` `validation_failed` without expanding or resolving it. This local check never grants access. Response identifier values, including Core-generated `pair_id` and `evidence_id`, preserve their full values and are never truncated or rewritten.
  4. **Concealed resource and ownership:** on `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview`, a run absent or inaccessible because the authenticated member is neither its owner nor an administrator returns the identical concealed `404` `not_found` (audited when a denial is recognized). An orphaned run whose owner was deleted is accessible only to administrators; a non-admin member receives the same concealed `404`. Pair or evidence path resources are checked here only when committed pair results exist; an unready run passes the run-level check into the readiness stage, so pending pair and review requests return `409` rather than performing a pair lookup that does not exist.
  5. **Readiness:** while a run is `accepted` or `running`, or `failed` with no committed pair/coverage result snapshot, `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview` return `409` `run_not_ready`; `getRun` has no readiness failure and returns `200` `RunDetail` with null coverage while pending. Once a run has ready committed results, an absent or inaccessible pair or evidence yields concealed `404` `not_found` before business validation. `createPairReview` never records a review without ready pair results.
  6. **Business validation:** before scoring or persistence: `createRun` returns `422` `run_limits_exceeded` when more than 500 submissions or more than 32 MiB total decoded bytes including shared sources are exceeded (checked before semantic validation when both apply), otherwise `422` `validation_failed` for a missing or empty `run_id`, duplicate submission IDs, any request identifier value over 128 UTF-8 bytes before expansion (`run_id`, `submission_id`, `author_key`, `file_id`, `registry_id`, and other detection identifiers), missing or inconsistent mode/`candidate_policy`, duplicate `registry_id` values or other invalid batch-local `shared_sources` declarations, invalid disposition or evidence reference, or another request-level validation failure; a file over 1 MiB decoded or with invalid or unsupported content remains isolated per file in the redacted `ExclusionLedger` and is not a request-level failure. `createPairReview` returns `422` `validation_failed` for a disposition outside the active ontology, rationale outside 1 through 4000 characters, or non-unique or unknown in-pair `supporting_evidence_ids`, and `422` `definition_version_mismatch` when `definition_version` is not the active version; field and evidence validation precedes the `definition_version` check when both fail. `422` responses may carry optional `field_errors`.
  7. **Duplicate, then capacity:** after validation passes on `createRun`, a duplicate manifest `run_id` returns `409` `duplicate_run_id` before queue acceptance; only when the `run_id` is not a duplicate does a full one-worker/eight-waiting-job queue return audited `429` `queue_saturated` without creating a run record. A duplicate `run_id` therefore wins over a full queue.
- Audit and internal-failure reconciliation: audited outcomes include authentication failures, ownership denials recognized as concealed `404`, `429` `queue_saturated`, and `500` failures; `400`, `409`, `413`, and non-denial `422` are not audited as denials. Internal failures are not competing user errors: if an internal failure occurs before a matched failure is determined, or prevents completing or recording a stage (for example storage unavailability during authentication or session lookup, audit transaction failure for a denial, or acceptance/queue transaction failure), the server returns the mapped `500` `internal_error` (or `core_output_invalid` for a Core-output invariant failure) with a redacted message and leaves state unchanged rather than fabricating a `4xx` or a `202`; an earlier matched failure already determined is returned as is. No rejected request is partially accepted or truncated, and `202` is returned only after the acceptance transaction commits. Asynchronous failures after acceptance (including `core_output_invalid`, native execution failure, and interrupted-running recovery) do not compete with request precedence: the `202` already stands and the run transitions to `failed` with the persisted redacted `ErrorResponse`.
- A file over 1 MiB decoded, invalid content, or unsupported media is isolated per file in the redacted `ExclusionLedger` (for example `reason` `other` with redacted code `file_too_large`), not returned as a request-level failure; pairs affected solely by excluded content remain honestly `not_evaluated` or `partial` with no fabricated evidence, and the run continues. Exceeding the aggregate decoded limit or submission count rejects the entire request before acceptance.
- Pending and failed results: while a run is `accepted` or `running`, `getRun` returns `200` `RunDetail` with `coverage` null, while `getRunCoverage`, `listRunPairs`, `getRunPair`, and `createPairReview` return `409` with `run_not_ready`; a `failed` run with no committed pair/coverage artifacts returns the same `409` for those result operations, and if a valid earlier atomic result snapshot exists it may be read as stored. `createPairReview` never records a review for a run without ready pair results.
- Access matrix for detection operations, resolved from the authenticated session and stored run owner:

| Operation | Required session and role | Access and additional rules |
|---|---|---|
| `getHealth`, `getOpenApiDocument` | No session; no role | Public live operations, unchanged in contract `0.2.0` and after detection promotion. |
| `login` | No session | Public live account operation defined under [Account operations](#account-operations). |
| `logout`, `getCurrentUser`, `changePassword` | Valid account session | Account self-service defined under [Account operations](#account-operations). |
| `/users` operations | Valid `admin` session only | Non-admin valid session returns audited `403` `insufficient_role`; defined under [Account operations](#account-operations). |
| `createRun` | Valid account session (`admin` or `member`) | Any enabled account may create a comparison batch; the run owner is the caller's `user_id`. |
| `getRun`, `getRunCoverage`, `listRunPairs`, `getRunPair` | Valid account session (`admin` or `member`) | Run must be owned by the caller or the caller must be an `admin`; otherwise concealed `404` `not_found` (audited when denied). Pair/evidence within an owned run follows the same ownership rule. No role-based `403` applies. |
| `createPairReview` | Valid account session (`admin` or `member`) | Run and pair must be owned by the caller or the caller must be an `admin`; otherwise concealed `404` `not_found`; pending/unready run returns `409` `run_not_ready`; reviewer identity is the caller's `user_id`. No role-based `403` applies. |

### Internal error handling, correlation, and status mapping

Internal failures are reported with the unchanged `ErrorResponse` envelope and a redacted message; no `diagnostic` object or internal detail is exposed. The message and `field_errors` MUST NOT contain raw passwords, session tokens, token digests, authorization headers, SQL, exception text, stack traces, file paths, content, excerpts, or hashes. Only the declared error codes (`internal_error`, `core_output_invalid` for detection failures) are emitted; internal stage/cause classification may be recorded in content-free operational logs and audit records without exposing it to clients.

Correlation rules: every request receives a server-assigned opaque `request_id`, which is the `error.request_id` in its `ErrorResponse`, the `request_id` in its audit record(s) when audited, and the correlation ID in content-free operational logs; it is generated for every request, including `401`, `403`, `404`, and `500`, and for each run-processing failure, never derived from submitted content or credentials, and never accepted from a client as authority. For a persisted failed run, the server generates and stores one failure correlation `request_id`, returns it unchanged as `RunDetail.failure.error.request_id` on every read, and records the same value on the failure audit record. For synchronous `500` responses, `error.request_id` and the failure audit record match.

Error/status mapping (exact for detection operations):

| Status | `error.code` | Trigger | Audit |
|---|---|---|---|
| `400` | `malformed_request` | Malformed JSON, request syntax, unknown properties, or invalid query values | Not audited as a denial. |
| `401` | `unauthenticated` | Missing, unrecognized, expired, revoked, or invalidated Bearer session | `WWW-Authenticate` present; authentication failure audited with `request_id` and `principal_id` null or resolved principal. |
| `404` | `not_found` | Run, pair, or evidence absent or inaccessible to the member caller, with identical response | Audited when a denial is recognized. |
| `409` | `duplicate_run_id`, `run_not_ready` | Duplicate run identifier or unready result operation | Not audited as a denial. |
| `413` | `request_too_large` | Request body over 64 MiB before parsing | Not audited as a denial. |
| `422` | `validation_failed`, `run_limits_exceeded`, `definition_version_mismatch` | Request validation, aggregate limits before scoring, or inactive label-definition version | Optional `field_errors`; not audited as a denial unless an ownership denial is recognized. |
| `429` | `queue_saturated` | Full eight-job waiting queue | Audited; no run record created. |
| `500` | `internal_error` | Unexpected internal failure | Audited failure; persisted in `RunDetail.failure` when asynchronous. |
| `500` | `core_output_invalid` | Core/model handoff violates a DTO or evidence invariant | Audited failure; run fails with no partial fabricated results; persisted in `RunDetail.failure` when asynchronous. |

### Future pre-promotion protocol-delta: internal error diagnostics

This future pre-promotion protocol-delta contract version is required before M4 availability promotion and is not part of the current `0.2.0` wire schema or runtime: no `diagnostic` member is generated, returned, or emitted now, `ErrorResponse.error` currently carries only `code`, `message`, `request_id`, and optional `field_errors`, and `ErrorDiagnostic` is not present in the current generated OpenAPI document. When implemented and verified before availability promotion, the pre-promotion protocol-delta version adds one optional non-null `diagnostic` member of named DTO `ErrorDiagnostic` to `ErrorResponse.error` for detection operations and persisted failed detection runs while all six detection operations remain `contract-only` and unmounted; the availability-only M4 promotion then changes only detection operation availability and contract version metadata, retaining this delta schema and behavior unchanged. Account operations and all `4xx` responses remain unchanged and MUST omit `diagnostic` (`field_errors` remains the validation-detail mechanism). `diagnostic` MUST be present on every detection `500` response with `error.code` `internal_error` or `core_output_invalid` and on every persisted failed-run `ErrorResponse` using those codes; no `4xx` and no account response carries `diagnostic`.

`ErrorDiagnostic` is closed and rejects extra properties; its fields and exact allowlists are defined once in [ErrorDiagnostic](#errordiagnostic). `stage` is required and names the failure phase; `cause` is required and names the allowlisted internal cause (never exception text, SQL, stack trace, path, or engine message); `invariant` is required when `error.code` is `core_output_invalid` and omitted otherwise; `retryable` is required and is true only when the failure was transient and no state change was accepted or committed (for example storage read unavailable or transaction failure before commit), false for configuration, corruption, invariant, interruption, serialization, and other non-transient failures, and is diagnostic only without authorizing automatic retry; `run_id` and `pair_id` are optional correlation identifiers present when known and never derived from content. No other diagnostic fields are permitted. Messages remain generic and redacted; diagnostic fields MUST NOT contain raw passwords, session tokens, token digests, `Authorization` header values, key material, SQL, exception text, stack traces, file or database paths, content, excerpts, hashes, or offsets.

Correlation rules in the pre-promotion protocol-delta version: every request receives a server-assigned opaque `request_id`, which is the `error.request_id` in its `ErrorResponse`, the `request_id` in its audit record(s) when audited, and the correlation ID in content-free operational logs; it is generated for every request, including `401`, `403`, `404`, and `500`, and for each run-processing failure, never derived from submitted content or credentials, and never accepted from a client as authority. For a persisted failed run, the server generates and stores one failure correlation `request_id`, returns it unchanged as `RunDetail.failure.error.request_id` on every read, and records the same value on the failure audit record; `diagnostic.run_id` equals the run identifier and `diagnostic.pair_id` is present when the failure concerns a known pair. For synchronous `500` responses in detection operations, `error.request_id` and the failure audit record match, and `run_id`/`pair_id` are present when known at the failure point. Failure audit records match the error code, `request_id`, and diagnostic `stage`/`cause`/`invariant` (when present) of the persisted or returned `ErrorResponse`.

Error/status mapping in the pre-promotion protocol-delta version (diagnostic addition only):

| Status | `error.code` | Trigger | Diagnostic and audit |
|---|---|---|---|
| `400` | `malformed_request` | Malformed JSON/syntax or invalid query values | `diagnostic` omitted. |
| `401` | `unauthenticated` | Missing, unrecognized, expired, revoked, or invalidated Bearer session | `diagnostic` omitted; `WWW-Authenticate` present; authentication failure audited with `request_id` and `principal_id` null or resolved account. |
| `404` | `not_found` | Run, pair, or evidence absent or inaccessible to the member caller, with identical response | `diagnostic` omitted; audited when denial is recognized. |
| `409` | `duplicate_run_id`, `run_not_ready` | Duplicate run or unready result operation | `diagnostic` omitted. |
| `413` | `request_too_large` | Request body over 64 MiB before parsing | `diagnostic` omitted. |
| `422` | `validation_failed`, `run_limits_exceeded`, `definition_version_mismatch` | Request validation, aggregate limits before scoring, or inactive label-definition version | `diagnostic` omitted; optional `field_errors`. |
| `429` | `queue_saturated` | Full eight-job waiting queue | `diagnostic` omitted; audited; no run record created. |
| `500` | `internal_error` | Unexpected internal failure | `diagnostic` required with allowlisted `stage`/`cause`/`retryable`; audited failure; persisted in `RunDetail.failure` when asynchronous. |
| `500` | `core_output_invalid` | Core/model handoff violates a DTO or evidence invariant | `diagnostic` required with `stage` `core_output_validation`, `cause` `core_output_invariant_failed`, non-null allowlisted `invariant`, `retryable` false; run fails with no partial fabricated results; audited failure. |

Internal failure-to-diagnostic mapping in the pre-promotion protocol-delta version (exact):

| Internal condition | `stage` | `cause` | `invariant` | `retryable` |
|---|---|---|---|---|
| Missing, unreadable, or invalid configuration | `configuration` | `invalid_configuration` | omitted | `false` (fail closed before bind/serve) |
| Storage open/read unavailable | `persistence` | `storage_unavailable` | omitted | `true` when no mutation committed |
| Corrupt database | `persistence` | `storage_corrupt` | omitted | `false` |
| Transaction fails before acceptance/commit | `persistence` | `transaction_failed` | omitted | `true` when state remains unchanged |
| Queue persistence/enqueue I/O fails before acceptance | `queue` | `queue_io_failed` | omitted | `true` (no `202`, no run record) |
| Accepted run found `running` on restart | `execution` | `worker_interrupted` | omitted | `false` (run marked failed, never resumed) |
| Invalid/malformed persisted accepted job payload or immutable accepted context (nonrecoverable) | `persistence` | `storage_corrupt` | omitted | `false` (run marked failed terminally with redacted audit; queue continues) |
| Native core/model execution failure | `core_execution` | `core_execution_failed` | omitted | `false` (run marked failed, no substitute) |
| Core/model output violates a DTO/evidence invariant | `core_output_validation` | `core_output_invariant_failed` | required allowlisted value matching the violated invariant | `false` |
| On-read `excerpt_base64` byte/length/hash verification fails | `response_projection` | `evidence_verification_failed` | omitted | `false` (no excerpt emitted; audited) |
| Response projection/serialization fails | `response_projection` | `serialization_failed` | omitted | `false` |
| Unclassified internal failure | `server` | `unexpected_failure` | omitted | `false` |

Conformance evidence for the pre-promotion protocol-delta version MUST cover every allowlisted `stage`/`cause`/`invariant`/`retryable` value, required presence on detection `500`/persisted failures, omission on all `4xx` and account responses, `request_id` correlation across response, audit, stored failure, and operational logs, absence of forbidden content/secrets/paths in diagnostics, and verification that the `0.2.0` schema and behavior remain unchanged until that version is implemented and that M4 availability promotion changes only detection availability and contract version metadata.

### Durable persistence and queue recovery

- Persistence uses a local SQLite database with default `server.sqlite3` in the server startup directory and optional `--db <path>` override; there is no migration. Before serving, validate the existing database for required tables, columns, constraints, and append-only audit triggers; missing, incompatible, or unprovably owned schema fails closed and is never adopted or silently rewritten. Reject `--db`/SQLite sidecar/bootstrap/ownership/pending-cleanup paths overlapping `--web-dir` before initialization or serving. Database access is part of the trusted server-side boundary and storage writes are transactional. Account records, password hashes, session digests and expiry/revocation state, runs, results, reviews, pending bootstrap cleanup tasks, and append-only audit records share this local store; `export-openapi` never opens it.
- When detection operations are live (or when internal business services exercise the same transactional flow), `createRun` validates before scoring and returns `202 Accepted` only after transactionally persisting the accepted run record, manifest summary, immutable accepted context, batch inputs needed for results/evidence verification, pending state, and queue entry. The immutable accepted context binds the trusted deployment schema/policy and version inputs, validated manifest mode and candidate policy, single-batch scope `assignment_id = cohort_id = run_id`, author grouping/`author_key`, declared languages, batch shared sources, and the Core-prepared input snapshot/analysis context; it is stored at acceptance and every result ingestion compares the handoff against this stored accepted context and rejects drift as `core_output_invalid` with no partial commit. Validation-before-acceptance covers the limit, validation, identifier-length, and duplicate rules above; per-file defects remain in the redacted exclusion ledger. Run processing uses one worker and a bounded waiting queue of eight jobs; accepted runs wait in deterministic acceptance order (acceptance sequence with `run_id` tie-break) and only one run executes at a time. Starting a background worker or execution loop is not part of the pre-M4 early implementation scope.
- Single-instance worker guarantee for live promotion: the SQLite queue adds no lock file, lease file, or other instance-coordination file. Single-instance execution is guaranteed externally by the caller/integrator, who MUST hold exclusive scheduler ownership of the queue database continuously across startup recovery (including interrupted-running detection and transition), claim, and the entire execution of each run, not merely for individual SQLite transactions. SQLite transactions alone do not provide single-instance worker exclusion. Runtime enforcement and verification of this external exclusive-scheduler-ownership precondition are left to later integration and are a future blocker for live/promoted queue execution; isolated queue units MUST NOT introduce an additional coordination file.
- Restart recovery resumes `accepted` runs only: queued accepted runs remain accepted and resume in order, and any run found in `running` state at startup transitions deterministically to `failed` with a redacted `ErrorResponse` (`error.code` `internal_error`) rather than resuming. Durably accepted runs MUST NOT be lost. Completed results, including pairs, evidence metadata, coverage ledger, run state, and audit entries, are committed atomically in one transaction after invariant validation; result ingestion MUST reconcile the handoff pair set and coverage against the Core-prepared run using native Core canonical pair/coverage checks (Core canonical pair IDs, canonical endpoint orientation/membership in the full eligible pair set, and Core coverage reconciliation), not merely unique IDs or total counts. A failure or invalid core output (`core_output_invalid`) leaves no partial fabricated result set and marks the run failed with a redacted `ErrorResponse`. Pending coverage remains null; completed coverage satisfies all ledger invariants; failed runs report null or a valid earlier atomic snapshot.
- A worker that claims a persisted accepted job whose stored payload or immutable accepted context is malformed/invalid in a nonrecoverable way MUST roll back any partial work and perform an audited terminal transition of that run to `failed` with a persisted redacted `ErrorResponse` (and a redacted correlation/audit record), rather than leaving the job `running` or stalling subsequent queue claims. The queue remains claimable for later accepted jobs; no content, secrets, paths, or raw payloads appear in the failure/audit records.
- Persisted state MUST include run lifecycle state and timestamps, `ManifestSummary` (including trusted deployment `schema_version`/`policy_version`), the immutable accepted context (trusted deployment inputs, mode/candidate policy, batch scope, author grouping/languages, shared sources, Core-prepared snapshot/analysis context), the Core-prepared `VersionManifest` with `replay_provenance` null while pending, the submitted raw file bytes and submitted `content_sha256` used for Core validation and excerpt verification, redacted `ExclusionLedger`, completed `CoverageLedger`, pair records and evidence metadata including Core-computed pair/evidence IDs, completed handoff `VersionManifest` with verified `replay_provenance` (and optional runtime), recorded reviews, pending bootstrap cleanup tasks, and audit records. Excerpt bytes are not base64-encoded or held as encoded excerpts before an authorized `PairDetail` request. Essential content-free job/run lifecycle logs (state transitions, failure codes, correlation IDs) are retained as internal operational metadata with no required public DTO field; review history is retained chronologically as specified. Resource measurements (for example queue wait and processing resource usage) may be recorded as internal operational metadata with no DTO field and no performance guarantee; no such metadata or log may contain content, secrets, or excerpts.
- Raw content MUST NOT be sent to third-party services, telemetry, or external processing without explicit authorization, and no plaintext content, excerpts, passwords, or raw session tokens may appear in logs, telemetry, temporary files, or error messages.

### Privacy, redaction, and evidence safety

- Evidence excerpts MUST be emitted only in authorized `getRunPair` `PairDetail` responses after the exact immutable byte range, length, and SHA-256 verification; mismatches or unauthorized access MUST NOT emit excerpts. No excerpt bytes are base64-encoded or constructed in memory during result ingestion, storage, coverage, run, or pair-list processing; encoding occurs only while projecting an authorized `PairDetail` response after verification. Errors, logs, telemetry, run, coverage, pair-list, manifest, and exclusion responses MUST NOT contain excerpts or raw content bytes.
- Access, ownership denial, evidence-read, and review actions MUST be audited; loopback-only serving, no-third-party-data, no-telemetry, and no-external-leakage obligations of [architecture.spec.md](../architecture.spec.md) (REQ-040, REQ-046, REQ-047, REQ-048, REQ-049) MUST hold in the promoted live service.
- No password, session token, token digest, account secret, SQL, file path, or database path may be committed, logged, returned in any DTO or error, or exposed through internal diagnostics.

### Audit, human review, and review correctness

- Audit records are append-only in the local store, written in the same transaction as the state change they describe, and include authentication failures, authorization/ownership denials, account and session lifecycle changes, run acceptance and lifecycle transitions, failures, evidence access, and review actions. Each record carries an event code, timestamp, `request_id` equal to the originating request or run-failure correlation ID, `principal_id`/actor account `user_id` (nullable only when no authenticated account can be resolved, such as a missing, malformed, expired, or unrecognized token; a recognized revoked token records its resolved account, and the event code distinguishes missing, invalid, expired, and revoked), role/ownership outcome, and relevant run or pair identifier without content, excerpts, content hashes, offsets, raw passwords, raw session tokens, token digests, or Authorization header values. Authentication-failure records always record a null or resolved principal and never fail for lack of a principal. Failure audit records match the error code and `request_id` of the persisted `ErrorResponse`. No API modifies or deletes audit records, and review audit records retain reviewer `user_id`, `reviewed_at`, disposition, rationale, `supporting_evidence_ids`, and `definition_version`.
- The promoted review operations satisfy REQ-040 live: queue ordering by calibrated review priority with `pair_id` tie-break, capacity `limit`, coverage caveats on every page, ontology dispositions with rationale, authenticated-account reviewer identity, and `201` `PairReview` with `advisory_only` value `true`.
- Review correctness on `createPairReview`: the run must exist and be owned by the caller or the caller must be an administrator else concealed `404` `not_found`; the run must have ready results else `409` `run_not_ready`; once ready, the pair must exist in the run within the same access rule else concealed `404` `not_found`; the disposition must be in the active REQ-027 ontology; the rationale must be 1 through 4000 characters; `supporting_evidence_ids` must be unique and each must reference stored evidence on that pair else `422` `validation_failed`; `definition_version` must equal the active label-definition version `homework-ontology/1` stored locally in the trusted store else `422` with `definition_version_mismatch`; field and evidence validation precedes the definition-version check when both fail. The server generates `review_id` and `reviewed_at`, derives `reviewer_id` from the authenticated account's `user_id`, stores the review append-only alongside its audit entry in one transaction, and retains multiple reviews as chronological history; `PairRecord.review_status` becomes `reviewed` once any review is stored. The active label-definition authority is fixed to `homework-ontology/1` and stored locally with the trusted server state, not inferred from request data or a run handoff.
- Human review remains advisory only. No promoted operation attaches an automatic sanction, grade change, disciplinary record, or verdict to a score, and no single review or unreviewed case triggers an immediate online model update or changes model artifacts. Feedback remains authorized, versioned, and adjudicated before use; conflicting reviews are not auto-resolved or weighted by the API. Fully explained or `not_evaluated` pairs are never presented as copying-positive risk.

### Evidence and DTO mapping

- Canonical pair orientation and identity are owned by Core: for the unordered pair of distinct submission identifiers, Core outputs the lexicographically smaller identifier in UTF-8 byte order as `left_submission_id` and the other as `right_submission_id`, and computes `pair_id` with its frozen domain-separated unordered-pair identity over the internal batch scope (`assignment_id = cohort_id = run_id`, included cohort IDs `[run_id]`) and sorted submission identifiers. The server copies Core `pair_id` and `evidence_id` values unchanged and MUST NOT perform a second identity derivation, recompute hashes, truncate or rewrite visible output identifiers, or invent metrics; it validates non-empty IDs, unique pairs/evidence, canonical orientation, full eligible pair-set membership, and Core output invariants. Result ingestion MUST bind the handoff to the immutable accepted context stored at acceptance (trusted deployment versions, manifest mode/candidate policy, batch scope, author grouping/languages, shared sources, Core-prepared snapshot/analysis context) and reconcile pairs/coverage using native Core canonical pair and coverage checks rather than unique IDs or counts alone; mismatch fails `core_output_invalid` with no partial commit. Query filters and pagination never alter pair identity, left/right labels, or ordering. One run is one comparison batch; no cross-run comparison exists.
- Core evidence is mapped without resegmentation into the DTO evidence fields: `evidence_id`, side, `provenance`, `file_id`, `content_sha256`, `start_byte`, `end_byte`, `byte_length`, `excerpt_sha256`, `excerpt_length`, `location_status`, line/column fields, `view_id`, `chunk_id`, and `annotations` are mapped field-by-field from the frozen Core output according to the mapping table below and validated against span, hash, length, location, and uniqueness invariants; no other evidence metric field is defined without a Core source. Storage uses `EvidenceMatch`/`EvidenceSpan` metadata without emitting or base64-encoding excerpt bytes; no excerpt encoding happens during result ingestion, storage, queries, lists, coverage, or run detail. `PairDetail` encodes and projects `VerifiedEvidenceSpan`/`VerifiedEvidenceMatch` only after on-read authorization and exact immutable-byte verification. Evidence lists preserve frozen Core order and pair lists use deterministic ordering from the frozen core output with `pair_id` tie-breaks, never storage iteration order.
- `ManifestSummary` and `SharedSourceSummary` are built from the stored manifest and trusted deployment version inputs with counts only and no files or content bytes; `CoverageLedger`, `ExclusionLedger`, the trimmed `RiskAssessment` variants, `RawSimilarity`, `CohortRelative`, and `AlternativeExplanation` are mapped from the frozen core/model handoff and validated against all DTO invariants before atomic commit. If the handoff violates any invariant, the run fails with `core_output_invalid` instead of fabricating, downcasting, or emitting invalid values; uncalibrated assessments remain ordinal-only with no numeric probability, fully explained pairs carry no risk score or risk variant, and no output is a verdict. Matching normalization, overlap, baseline, candidate, and scoring rules remain owned by [core](../core/core.spec.md) (REQ-067) and [model](../model/model.spec.md), and label ontology by [architecture.spec.md](../architecture.spec.md) (REQ-027); this section maps their frozen outputs only.

#### Core-to-server typed field mapping

This table is the single mapping authority from the frozen Core/model `PipelineHandoff`, declared request, and server-stored validation results to server DTOs. Core owns matching, evidence, risk, and coverage semantics; server DTO names and shapes stay server-owned. Missing required source values, incompatible nullability, unknown enums, orientation or ordering mismatches, and violated DTO invariants fail the run with `500` `core_output_invalid` (or a persisted failed-run `ErrorResponse`); the server MUST NOT fabricate, downcast, reorder ambiguously, or emit invalid partial results.

| Server DTO / field | Core or stored source | Conversion, nullability, and ordering | Invariant failure |
|---|---|---|---|
| `RunCreateRequest` → Core `RunInput` (`RunManifest`, `Submission`, `RawFile`, `TrustedRunContext`) | Wire request plus server batch mapping and trusted deployment version inputs | `manifest.run_id` is the batch identity; the server maps it unchanged to Core `RunManifest.assignment_id = run_id` and `RunManifest.cohort_id = run_id`, with `comparison_scope.cohort_ids = [run_id]` and no cross-cohort authorization; `TrustedRunContext.submission_cohorts` maps every submission identifier to `run_id` and `cross_cohort_authorization` is null. The server supplies Core `RunManifest.schema_version`, `policy_version`, and Core `VersionManifest` seed fields from its trusted deployment version inputs and validated request mode/`candidate_policy` (never from client-declared versions, never fabricated; missing or invalid deployment inputs fail closed). `mode` and `candidate_policy` are copied with the same nullable rule (non-null in `candidate`, null in `exhaustive`); `shared_sources` are batch-local caller-supplied reference/template entries mapped to Core `SharedSource` entries preserving `registry_id`, `provenance`, and `files` with `assignment_id` and `cohort_id` set to `run_id`; duplicate `registry_id` values in the request are rejected as `422` `validation_failed`. `languages` is retained in the stored server manifest summary; `collaboration_groups` is empty. `SubmissionInput`/`SubmissionFile` → `Submission`/`RawFile` with `path` → `filename` after `SafePath` validation and exact media type; the submitted `content_sha256` is passed through unchanged (never recomputed or replaced) so Core's own preparation validates decoded content and isolates `HashMismatch`; `content_base64` bytes are handed to Core and stored immutably for excerpt verification. Core computes pair IDs and evidence IDs during preparation/pipeline; the server never derives a second pair or evidence identifier. Request failures are `4xx`; per-file defects become exclusion entries; no cohort, assignment, cross-cohort, membership, collaboration, or shared-source registry approval is read from request data or trusted stores. | Request-level validation uses `422` `validation_failed` or `run_limits_exceeded`; per-file defects map through `ExclusionLedger`. |
| `ManifestSummary`, `SharedSourceSummary` | Validated stored request manifest and trusted deployment version inputs | Response-only summary built from stored manifest, never from Core output bytes; `schema_version` and `policy_version` are copied from the server's trusted deployment version inputs (required non-empty identifiers, never client-supplied), while `run_id`, `mode`, `candidate_policy`, and `languages` are copied from the stored validated manifest; each `SharedSource` collapsed to `SharedSourceSummary` with `file_count` equal to its declared batch reference file count and no files, content, or hashes; manifest-derived arrays preserve validated declaration order. If Core manifest schema version, policy version, run ID, mode, or candidate policy disagrees with the stored validated inputs, fail. | `manifest_summary_invalid` |
| `ExclusionLedger` / `ExclusionEntry` | Core `Exclusion` and server validation | `owner_kind` and `owner_id`: Core `Submission` → `submission` with submission ID; Core `SharedSource` → `shared_source` with `registry_id` as owner ID, never requiring a submission ID; `file_id` copied or null; `path` copied only when it is a valid `SafePath` and stored declared path, otherwise null (never echo an unsafe path). `reason`: `UnsupportedMedia` → `unsupported_media`; `Unreadable`, `UnsafePath`, `Undecodable`, `HashMismatch`, `DuplicateSubmissionId`, `DuplicateFileId` → `invalid_content`; `MissingScope`, `UnauthorizedCrossCohort` → `excluded_scope` if Core emits them; `Oversized`, `Other` → `other`. `code` mapped from the same Core variant: `unreadable`, `unsafe_path`, `undecodable`, `hash_mismatch`, `duplicate_submission_id`, `duplicate_file_id`, `unsupported_media`, `missing_scope`, `unauthorized_cross_cohort`, `file_too_large`, `other`; Core redacted message is never copied. `total` equals item count; items sorted by `owner_kind`, `owner_id`, `file_id` ascending with null last, `path` with null last, `reason`, `code`. | `exclusion_invalid` |
| `CoverageLedger` (mode, counts, completeness) | Core `CoverageLedger` | `mode` exact; `eligible_pairs`, `candidate_pairs`, `evaluated_pairs`, `partial_pairs`, `not_evaluated_pairs` copied exact; `coverage_complete` ← Core `complete`; `incomplete_coverage` is `!complete`; validate `partial_pairs <= evaluated_pairs`, `eligible_pairs == evaluated_pairs + not_evaluated_pairs`, and exhaustive `candidate_pairs == eligible_pairs`. | `coverage_mismatch` |
| `CoverageBreakdown` | Core `not_evaluated_by_reason` | Each `ReasonCount.reason` maps to its exact field; duplicate or unknown reasons fail; omitted reasons are `0`; the six counts sum to `not_evaluated_pairs` and partial pairs are not counted. | `coverage_mismatch` |
| `CoverageInclusion` | Handoff manifest policy version and Core inclusion rule | `rule_version` is `handoff.manifest.policy_version` (must equal the server trusted deployment policy version and be non-empty); `rules` is a one-element list containing the exact non-empty Core `coverage.inclusion_rules` string (empty fails); `enumeration` is the server-owned authorized constant `endpoint: /api/v1/runs/{run_id}/pairs`, `query: {status: not_evaluated}`, valid only when Core inclusion/enumeration semantics permit that enumeration. | `version_incomplete`, `coverage_mismatch` |
| `CandidateRecall` | Core `CandidateRecall` | Core `Validated {estimate, lower, upper, confidence_level, reference}` → `status: estimated`, `estimate` copied as `Unit`, `uncertainty: {lower, upper, level: confidence_level}` with valid `Unit` bounds and `lower <= estimate <= upper`, `method_version` null, `blind_spots` null; `reference` is retained internal only. Core `Unknown {method_version, blind_spots}` → `status: unknown`, `estimate` and `uncertainty` null, `method_version` copied non-empty, `blind_spots` copied as-is (possibly empty). Exhaustive complete enumeration is Core `Validated` and therefore maps to `estimated` with estimate 1.0; there is no `not_applicable` variant. `estimate`/`uncertainty` are non-null exactly for `estimated`; `method_version`/`blind_spots` are non-null exactly for `unknown`; other combinations fail. | `coverage_mismatch` |
| `CoverageLedger.approximate_index` | Core `Approximation` or null | `index_version` → `version`; `parameters` (`NamedParameter` list) → `ScalarMap` of string/number/integer/boolean values; duplicate keys or non-scalar values fail; absent → null; exhaustive mode requires null; candidate mode may be null. | `coverage_mismatch` |
| `PairRecord` identity, mode, status, reason codes | Core `PairRecord` | `pair_id` is copied unchanged from Core `PairRecord.pair_id`; the server MUST NOT recompute or derive a second pair identifier. Core computes the frozen domain-separated unordered pair ID from its internal batch scope (`assignment_id = cohort_id = run_id`, included cohort IDs `[run_id]`) and sorted submission IDs; validate non-empty, unique per run, canonical endpoint membership in the full Core canonical eligible pair set, and orientation using Core canonical pair/coverage checks only. Output identifier values preserve Core's emitted values without truncation or rewriting. `mode` exact; `left_submission_id`/`right_submission_id` must be distinct and ascending in UTF-8 byte order (reversed or self-pairs fail; no silent swap); `status` maps `Evaluated`/`Partial`/`NotEvaluated` to exact wire literals; `reason_codes` map `CoverageReason` exact, unique, non-empty for `not_evaluated` and `partial`; `rank` and `tie_breaker` are internal only and never emitted. | `pair_identity`, `pair_orientation`, `duplicate_pair`, `ordering_invalid` |
| `PairRecord` nullability and pair invariants | Core risk/explanation status | `not_evaluated`: `raw_similarity`, `cohort_relative`, and `calibrated_risk` null, `alternative_explanations` empty, `fully_explained` false, `evidence_count` 0, evidence empty; `evaluated`/`partial`: `raw_similarity` and `cohort_relative` non-null, while `calibrated_risk` maps Core `PairRecord.risk` and is null when Core produces no risk estimate (missing required scoring signal or fully explained); `partial`: `reason_codes` non-empty; `fully_explained` equals Core `ExplanationStatus::FullyExplained`, and when true `calibrated_risk` is null because Core emits no risk assessment; `evidence_count` equals stored evidence entry count; `review_status` is server-derived (`unreviewed` until a stored review, then `reviewed`) and `reviews` retain chronological order. | `payload_invariant_invalid`, `fully_explained_invalid` |
| `PairRecord.raw_similarity` | Core `RawSimilarity` | `localized_strength` ← `localized_match_strength` (`Unit`); `matched_coverage_left` ← `left_matched_coverage` (`Unit` or null); `matched_coverage_right` ← `right_matched_coverage` (`Unit` or null); `spatial_distribution`, `matched_chunk_pairs`, and `exact_match` remain internal/validated and are not emitted. No `overall` or `measure_version` exists or is fabricated. Nullability follows pair status (`raw_similarity` null when `not_evaluated`; coverage values null when Core reports them unavailable); no value is derived or defaulted. | `raw_similarity_invalid` |
| `PairRecord.cohort_relative` | Core `CohortRelative` and `CohortBaseline` | `baseline_id` ← `baseline.version` (non-empty); `baseline_kind` maps `Empirical` → `cohort_empirical`, `PooledPrior` → `pooled_prior`, `TemplateAware` → `template_aware_prior`; `robust_z` ← `anomaly_score` nullable; `percentile` ← `percentile` nullable and must be null when `small_cohort_caveat` is true; `small_cohort_caveat` ← baseline flag; `contaminated_fallback` is true iff `baseline.contaminated` is true or `baseline.fallback` is present; `leave_cluster_out`, `estimator`, and `independent_peer_pairs` are internal only; no `caveats` field exists or is fabricated. Nullability follows pair status. | `cohort_relative_invalid` |
| `PairRecord.calibrated_risk` (`RiskAssessment` variants) | Core `PairRecord.risk` (`RiskAssessment`/`RiskEstimate`), `PairHandoff` (`pair_handoffs` by pair ID), and `ExplanationStatus` | The public `RiskAssessment` has exactly two variants matching Core `RiskEstimate`. When Core `PairRecord.risk` is null, `calibrated_risk` is null (fully explained or unscored missing-required-signal pair) and no band exists. Core calibrated estimate: `status: calibrated`; `ordinal_score` ← the same pair's `PairHandoff.raw_score` (must be present and finite; never fabricated from calibrated value); `review_priority_band` optional/nullable ← `band.label` when `band` is present; `calibration_version` required non-null ← `assessment.calibration_version` (must be present and non-empty); `threshold_version` required non-null ← `assessment.threshold_policy_version`; `copying_positive_likelihood` ← `estimate.value`; `uncertainty` ← `Interval` as `UncertaintyInterval` or `Band` as `UncertaintyBand` (`Undefined` fails); `target` must equal `copying_positive`; `reference_population` and `base_rate` copied; `support_scope`: `in_domain` ← `applicability == InDomain` (must be true for calibrated), `support_count` copied, `modality` list copied from `modality` labels, `languages` list copied, `length_regime`/`cohort_size_regime`/`assignment_family` nullable copied exactly; no `caveats` field. Core uncalibrated estimate: `status: uncalibrated`; `ordinal_score` ← `estimate.ordinal_score` finite; `review_priority_band` optional/nullable ← `band.label`; `calibration_version` required nullable ← `assessment.calibration_version` (null when absent); `threshold_version` required non-null ← `assessment.threshold_policy_version`; `caveats` is a one-element list containing the exact non-empty `estimate.caveat`. The uncalibrated variant carries no likelihood, uncertainty, target, reference-population, base-rate, or support-scope fields and is never a numeric probability; there is no fully-explained `RiskAssessment` variant because Core emits none. | `risk_variant_invalid`, `fully_explained_invalid`, `version_incomplete` |
| `PairRecord.alternative_explanations` / `fully_explained` | Core `AlternativeExplanation`, `ExplanationKind`, `ExplanationStatus` | `SharedSource` → `shared_source`; `PermittedCollaboration` → `permitted_collaboration`; `CommonBoilerplate` → `boilerplate`; `RepeatedAcrossCohort` → `repeated_across_cohort` (the closed flag set matches these four Core kinds; no template_or_starter/common_library values exist); `confidence` copied `Unit`; `summary` copied non-empty redacted string; `cited_registry_id` ← `registry_id` nullable; Core `evidence_ids` and `collaboration_id` are internal only. `fully_explained` equals `ExplanationStatus::FullyExplained`. Sort by `flag` ascending, then `cited_registry_id` ascending with null last; duplicate entries fail. | `payload_invariant_invalid`, `fully_explained_invalid` |
| `EvidenceMatch` / `EvidenceSpan` (and `VerifiedEvidenceMatch`/`VerifiedEvidenceSpan`) | Core `EvidenceSpanPair`/`RawSpan`/`EvidenceAnnotation`/`LineColumn` | `evidence_id` is copied unchanged from Core and unique per pair; the server never re-derives an evidence identifier. Left span must have `Side::Left`, right span `Side::Right`; `provenance` (`chunk` for Core `SpanProvenance::Chunk`, `exact_file` for `SpanProvenance::RawFile`), `file_id`, `content_sha256`, `start_byte`, `end_byte`, `excerpt_sha256` (← `excerpt_sha256`), `view_id` (← `span.view.view_id`, always non-null; Core always attaches the current view reference), and `chunk_id` (← `ChunkProvenance.chunk_id`, non-null for `chunk`, null for `exact_file`) copied; exact-file spans use full-file half-open offsets and never invent a chunk or view ID; `byte_length = end_byte - start_byte`; `excerpt_length` ← `excerpt_byte_length`; all must satisfy `0 <= start_byte < end_byte <= stored file length`, `byte_length == excerpt_length == end_byte - start_byte`, file hash match, and exact excerpt SHA-256 match; verification resolves the side owner plus `file_id` plus `content_sha256`, never `file_id` alone. `LineColumn::Available` → `location_status: available` with `line_start`←`start_line`, `column_start`←`start_column`, `line_end`←`end_line`, `column_end`←`end_column` (all `>= 1`); `Unavailable` → `location_status: unavailable` with all four null; unavailable reason not exposed. `annotations` maps the Core `EvidenceSpanPair.annotations` list in Core canonical order without loss: `SharedSource{registry_id}` → `{kind: shared_source, registry_id}`, `PermittedCollaboration{collaboration_id}` → `{kind: permitted_collaboration, collaboration_id}`, `Boilerplate` → `{kind: boilerplate}`, `RepeatedAcrossCohort` → `{kind: repeated_across_cohort}`; no `match_strength`, `boilerplate_annotation`, `cited_registry_id`, or `is_top_evidence` field exists or is fabricated. Evidence list preserves frozen Core order and unique evidence IDs. Storage keeps metadata plus immutable raw bytes without base64-encoding excerpts; no excerpt encoding occurs at ingestion or any non-detail query. `excerpt_base64` is encoded and projected only in authorized `PairDetail` after exact byte-range/length/hash verification, and verification failure returns redacted internal error without partial excerpts. | `evidence_span_bounds`, `evidence_span_invalid`, `evidence_hash_mismatch`, `evidence_length_mismatch`, `evidence_location_invalid`, `evidence_uniqueness`, `evidence_match_invalid`, `ordering_invalid` |
| `VersionManifest` | Handoff provenance/versions plus stored pending prepared versions | Flat fields copied exactly from `handoff.manifest.versions`: `pipeline_version`, `normalization_versions`, `chunking_version`, `candidate_index_version` (nullable), `candidate_index_parameters` (`NamedParameter` names/values → `ScalarMap` string values; duplicate names fail), `encoder_artifact_id`, `encoder_artifact_sha256`, `tokenizer_revision`, `calibration_version` (nullable), `threshold_policy_version`, `configuration_version`, `random_seed` (integer ≥ 0), `runtime_version`, and `handoff_version` (must equal `handoff.handoff_version`); `input_snapshot_sha256` is `handoff.input_snapshot_sha256` and must equal `manifest.versions.input_snapshot_sha256`. `replay_provenance` is copied from `handoff.replay_provenance` (required non-null for a completed handoff; `AnalysisContextProvenance {version, sha256}`, `LoadedArtifact {role, artifact_id, artifact_sha256, version}` list with unique roles in canonical order and no invented minimum count, `replay_provenance_sha256`, and optional/nullable `runtime`) and verified with Core's replay rules against the verified snapshot, manifest, and loaded artifacts. A pending run stores `VersionManifest.replay_provenance` as null from Core prepared versions; missing required version fields, parameter conflicts, hash/ID mismatch, or missing replay provenance on a completed handoff fail without fabricating defaults. | `version_incomplete` |
| `PairReview` and `PairRecord.review_status` | Server request, authenticated account, locally stored authority version, audit, and stored reviews | Server-owned, not mapped from Core review records: validate `PairReviewRequest` fields, copy `disposition`, `rationale`, unique `supporting_evidence_ids`, and `definition_version`; `definition_version` must equal the locally stored active authority version `homework-ontology/1`. Server generates `review_id` and `reviewed_at`; `reviewer_id` is the authenticated account's `user_id`; `advisory_only` is `true`; store append-only with audit in one transaction; order multiple reviews by `reviewed_at` ascending then `review_id` ascending; `review_status` becomes `reviewed` after the first stored review. | `payload_invariant_invalid` |

List ordering summary: `PairPage.items` is the requested page slice of the deterministic filtered result set (`review_queue`: Core frozen deterministic total review-priority ranking, with `pair_id` ascending tie-break; other views: `pair_id` ascending) with `PairPage.ordering` reflecting `by` and the `pair_id` tie-breaker; `PairDetail.evidence` preserves the frozen Core evidence order (validated unique evidence IDs) and `reviews` follow chronological ordering above; storage iteration order is never observable.

### Contract evidence and milestone gates

- At contract version `0.2.0`, contract evidence MUST cover eighteen operations with twelve live (two public plus ten account) and six detection contract-only, truthful `x-availability` metadata, fresh export/HTTP parity, pure `export-openapi` with no database side effects, account session/role/session-invalidation/last-admin/bootstrap/CLI rules with login domain `422` versus credential `401`, removal of manual token/role-scope/cursor/roster clauses, simplified Core-faithful batch/pagination/review/ownership DTOs trimmed to real native Core outputs (no invented metrics; pending `replay_provenance` null; Core-computed IDs copied; submitted hash preserved; duplicate registry IDs rejected), absence of `ErrorDiagnostic`/`diagnostic` in the current `0.2.0` wire/schema, and no committed or cached OpenAPI file.
- The superseded `0.1.x` scaffold evidence (two live, six contract-only, manual-token auth, old `token` CLI, old DTO schema) MUST remain separately retained as historical evidence and MUST NOT be presented as current contract evidence or acceptance.
- Internal detection business code may be verified in isolation before M4 with real transactional persistence and real native Core typed preparation/handoff; this evidence is early internal evidence only, not live promotion evidence and not M4 conformance.
- Before availability promotion, contract evidence MUST cover the pre-promotion protocol-delta contract version implemented while detection routes remain unmounted and availability stays twelve live/six contract-only: generated schema adds only the optional closed `ErrorDiagnostic` and detection `500`/persisted-failure `diagnostic` requirement with exact allowlists, internal-failure mapping, response/audit/stored-failure/log `request_id` correlation, omission on all `4xx` and account responses, and redaction controls; current `0.2.0` behavior remains unchanged until that delta is implemented.
- The availability-only promotion change set at M4 MUST include a generated-contract comparison proving that only detection operation availability and contract version metadata changed, that the verified pre-promotion delta DTO schemas (including `ErrorDiagnostic`) and account operation behavior are retained unchanged, that all eighteen operations are live, that the two public operations and ten account operations retain their exact documented behavior, that each detection operation enforces its declared success and `400`/`401`/`404`/`409`/`413`/`422`/`429`/`500` behavior, closed schemas, exact enums and nullable-required rules, owner/administrator access, audit, evidence verification, redaction, and review correctness, and that undeclared routes still refuse.
- Downstream Web contract types MUST be generated from the promoted OpenAPI standard output in memory, not from a committed or cached contract file; documentation API reference generation and presentation are owned by [docs/docs.spec.md](../docs/docs.spec.md) and MUST NOT duplicate the contract; public documentation is status-neutral over the eighteen operations; server usage notes MUST support documentation and demo evidence without duplicating the contract.
- The M4 gate is satisfied only after M3-J1 completion, the implemented and verified `0.2.0` contract, internal detection services, and pre-promotion protocol-delta diagnostic version, the specification-defined server choices recorded with no unresolved default, explicit promotion approval, the draft independent evaluation report from B's post-freeze test evaluation, and recorded contract evidence: the six detection operations become live while both public and ten account operations are retained and the diagnostic delta schema/behavior is retained unchanged. M5 UI implementation enters only after the M4 API gate and explicit UI approval, and exits only with the final independent evaluation report and rehearsal; the documentation draft precedes rehearsal and publication follows it. M6 requires a repeatable two-run local demo with a functional local human-review UI. The M6 demo is not a production deployment and does not weaken the full release gate.

## Server CLI

- The `--bind` flag is required and takes a loopback address and port. The server binds only the specified loopback address and port.
- The `--db <path>` flag is optional and overrides the local SQLite database path; when omitted, the database path is `server.sqlite3` in the server startup directory. There is no migration; an absent or incompatible schema fails closed. `export-openapi` is pure and never creates or opens a database.
- The `--web-dir` flag is optional and takes a path to built static WebUI assets, for example `web/dist`. When omitted, no static WebUI assets are served. Before database initialization or serving, reject configurations where the database path, SQLite sidecars, `<db>.bootstrap`, or bootstrap ownership/pending-cleanup files lie within or overlap the web directory; fail closed. See [Optional same-origin WebUI static serving](#optional-same-origin-webui-static-serving).
- Startup on a new database initializes one bootstrap administrator with the fixed literal username `admin` (distinct from the `admin` role) and a high-entropy generated password, and writes that password only to the exclusive adjacent `<db>.bootstrap` file with mode `0600`, per the rules under [Account operations](#account-operations).
- Local account administration uses the `server user create|list|get|update|reset-password|delete --db <path> [file|-]` subcommands defined under [Account operations](#account-operations). The former `server token provision` and `server token revoke` subcommands and hand-provisioned token store are removed with no backward compatibility. No subcommand accepts passwords, session tokens, or secrets from argv or environment, and none prints secrets.
- Running `cargo run --quiet --bin export-openapi` freshly generates the OpenAPI 3.1 JSON document in memory, emits it to standard output with `x-availability` metadata for all eighteen operations, and exits. It does not start the HTTP server, open or create the database, cache the document, or write any JSON or YAML OpenAPI file into the repository.

## Optional same-origin WebUI static serving

When `--web-dir` is provided, the server MAY serve built static WebUI files from that path same-origin. This is optional deployment convenience only:

- It serves non-API static UI assets only; it MUST NOT add, extend, simulate, or dispatch any `/api/` operation and MUST NOT change the generated OpenAPI contract.
- Static serving MUST NOT follow or serve symlinks or hard links (files with link count greater than one); only regular single-link files resolved inside the configured web directory may be served. It MUST NEVER serve SQLite database/sidecar files or any `.bootstrap`, ownership, or pending-cleanup file.
- Before database initialization or serving, reject configurations where the database path, SQLite sidecars, the adjacent `<db>.bootstrap`, or bootstrap ownership/pending-cleanup files reside in or overlap `--web-dir`; fail closed without initialization or serving.
- It MUST NOT make any undeclared API route respond successfully, and MUST NOT make an operation that remains contract-only respond successfully. At contract version `0.2.0`, API request handling remains limited to the two public live operations and ten live account operations; after approved REQ-063 promotion, it remains limited to the declared live operations.
- If `--web-dir` is omitted or the directory is absent, serving UI assets is not required; requests outside the declared live API operations still MUST NOT return a successful API response.
- WebUI behavior, generated client types, and same-origin live connection requirements are owned by [web/web.spec.md](../web/web.spec.md) (REQ-059). No WebUI activation is part of this contract change.

## Data model (typed DTO schemas)

### Conventions

These definitions are normative for the server's typed DTOs and therefore for the generated OpenAPI 3.1 artifact. Each named DTO and shared type is defined once here; account request/response DTOs (`User`, `LoginRequest`, `LoginResponse`, `ChangePasswordRequest`, `UserCreateRequest`, `UserUpdateRequest`, `UserListResponse`, `ResetPasswordRequest`) are defined once under [Account operations](#account-operations). Routes, payload references, and generated contract schemas reference these definitions by name. Shared definitions such as `VersionManifest` and `Disposition` are reused, not redefined per endpoint. `ErrorDiagnostic` is defined in the data model as a future pre-promotion protocol-delta-only schema and is absent from the current `0.2.0` generated OpenAPI document and emitted payloads.

All objects are closed and reject unknown extra properties, except `OpenApiDocument` and `ScalarMap`, which are open as described below. Every field listed in a DTO table is required and must be present with a non-null value unless its presence column states Optional or Required, nullable. A required nullable field must be present with either a valid value or null. An optional non-null field may be omitted and, when present, must not be null. An optional nullable field may be omitted or present as null. Lists and ranges use inclusive bounds as stated.

### Shared types

There are twelve shared types:

| Shared type | Definition |
|---|---|
| `Id` | Non-empty opaque string. For detection requests, every client-supplied identifier value (`run_id`, `pair_id`, `submission_id`, `author_key`, `file_id`, `registry_id`, query/path identifier values, and other detection request identifiers) is limited to at most 128 UTF-8 bytes measured before any expansion, and longer values return `422` `validation_failed`. Response identifier values, including Core-generated `pair_id` and `evidence_id`, preserve their full emitted values without truncation or rewriting. |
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

Within `error`, `code` is a required non-null `Code` value; `message` is a required non-null redacted string of at most 512 characters; `request_id` is a required non-null `Id`; and `field_errors` is an optional list whose entries are closed objects with required non-null `field` of type `Id`, required non-null `code` of type `Code`, and optional redacted string `message` of at most 256 characters. At contract version `0.2.0`, no `diagnostic` member is present or emitted and the generated schema does not define `ErrorDiagnostic`; the future pre-promotion protocol-delta version adds the optional `diagnostic` member on detection `500`/persisted failed-run responses as defined under [Future pre-promotion protocol-delta: internal error diagnostics](#future-pre-promotion-protocol-delta-internal-error-diagnostics), with account operations and all `4xx` responses unchanged and diagnostic-free. Error messages and field errors MUST NOT contain raw passwords, session tokens, token digests, SQL, exception text, file or database paths, or content.

#### ErrorDiagnostic

Future pre-promotion protocol-delta only; absent from the current `0.2.0` schema and not emitted now; closed object.

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `stage` | one of `configuration`, `request`, `authentication`, `authorization`, `validation`, `queue`, `persistence`, `execution`, `core_execution`, `core_output_validation`, `response_projection`, `server` | Required, non-null | Allowlisted failure phase. |
| `cause` | one of `invalid_configuration`, `storage_unavailable`, `storage_corrupt`, `transaction_failed`, `queue_io_failed`, `worker_interrupted`, `core_execution_failed`, `core_output_invariant_failed`, `serialization_failed`, `evidence_verification_failed`, `unexpected_failure` | Required, non-null | Allowlisted internal cause. |
| `invariant` | one of `pair_identity`, `pair_orientation`, `duplicate_pair`, `raw_similarity_invalid`, `cohort_relative_invalid`, `risk_variant_invalid`, `fully_explained_invalid`, `evidence_span_bounds`, `evidence_span_invalid`, `evidence_hash_mismatch`, `evidence_length_mismatch`, `evidence_location_invalid`, `evidence_uniqueness`, `evidence_match_invalid`, `coverage_mismatch`, `manifest_summary_invalid`, `exclusion_invalid`, `version_incomplete`, `ordering_invalid`, `model_output_invalid`, `payload_invariant_invalid` | Optional, non-null when present | Required when `error.code` is `core_output_invalid`; omitted for `internal_error` and all other errors. |
| `retryable` | boolean | Required, non-null | True only for transient failures with no accepted or committed state change; diagnostic only, never automatic retry. |
| `run_id` | `Id` | Optional, non-null when present | Correlated run identifier when known. |
| `pair_id` | `Id` | Optional, non-null when present | Correlated pair identifier when known. |

In that future version `ErrorDiagnostic` rejects unknown properties and excludes free-form messages, exception/SQL text, stack traces, file paths, content, excerpts, hashes, offsets, passwords, tokens, token digests, authorization headers, and key material. Exact allowlists, correlation, and error/status mapping are fixed under [Future pre-promotion protocol-delta: internal error diagnostics](#future-pre-promotion-protocol-delta-internal-error-diagnostics).

#### ScalarMap

Open map with string keys. Each value is a string, number, integer, or boolean. No object, list, or null values are allowed.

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
| `author_key` | `Id` | Optional, non-null when present | Opaque author key used only for grouping and audit logic, never as a model feature. |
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

Batch-local optional reference/template content; never a trusted external registry entry. Bounded to the run that declares it and never shared across runs.

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `registry_id` | `Id` | Required, non-null | Batch-local opaque identifier for the supplied reference/template content, used by exclusion owners and evidence citations. |
| `provenance` | one of `starter_file`, `template`, `licensed_snippet`, `common_library`, or `approved_prior_example` | Required, non-null | Caller-supplied provenance category for the batch reference/template content. |
| `files` | list of `SubmissionFile` | Required, non-null | At least one reference/template file. |

#### RunManifest

One run is one comparison batch. There are no cohort, assignment, cross-cohort, membership, collaboration-approval, or shared-source registry approval fields.

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `run_id` | `Id` | Required, non-null | Opaque batch/run identifier; a duplicate existing `run_id` returns `409` `duplicate_run_id`. |
| `mode` | `Mode` | Required, non-null | Run comparison mode. |
| `candidate_policy` | `CandidatePolicy`, or null | Required, nullable | Must be a `CandidatePolicy` object when `mode` is `candidate`; must be null when `mode` is `exhaustive`. |
| `languages` | list of non-empty strings | Optional, non-null when present | Declared language tags for stratification and calibration support. |
| `shared_sources` | list of `SharedSource` | Optional, non-null when present | Caller-supplied optional reference/template content bounded to this batch. |

#### SharedSourceSummary

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `registry_id` | `Id` | Required, non-null | Batch-local reference/template identifier. |
| `provenance` | one of `starter_file`, `template`, `licensed_snippet`, `common_library`, or `approved_prior_example` | Required, non-null | Caller-supplied provenance category. |
| `file_count` | integer of at least 1 | Required, non-null | Number of reference/template files; summary only, with no files or content bytes. |

#### ManifestSummary

Response-only; never accepted as a request body.

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `schema_version` | `Id` | Required, non-null | Server trusted deployment manifest schema version; never client-supplied. |
| `policy_version` | `Id` | Required, non-null | Server trusted deployment policy version; never client-supplied. |
| `run_id` | `Id` | Required, non-null | Opaque run identifier. |
| `mode` | `Mode` | Required, non-null | Run comparison mode. |
| `candidate_policy` | `CandidatePolicy`, or null | Required, nullable | Same mode and `candidate_policy` invariants as `RunManifest`: non-null object in `candidate` mode, null in `exhaustive` mode. |
| `languages` | list of non-empty strings | Optional, non-null when present | Declared language tags. |
| `shared_sources` | list of `SharedSourceSummary` | Optional, non-null when present | Reference/template summaries only. |

`ManifestSummary` contains no shared-source files, `content_base64`, content hashes, or other raw bytes.

#### RunCreateRequest

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `manifest` | `RunManifest` | Required, non-null | Batch manifest declaration. |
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
| `owner_kind` | one of `submission` or `shared_source` | Required, non-null | Typed owner of the excluded item. |
| `owner_id` | `Id` | Required, non-null | Submission identifier or batch-local shared-source `registry_id`. |
| `file_id` | `Id`, or null | Required, nullable | Null when the exclusion applies to the whole owner. |
| `path` | `SafePath`, or null | Required, nullable | Null when the exclusion applies to the whole owner. |
| `reason` | `ExclusionReason` | Required, non-null | Exclusion category. |
| `code` | `Code` | Required, non-null | Machine-readable detail code. |

An `ExclusionEntry` carries only the listed closed fields; the Core exclusion message is never copied. Entries are sorted by `owner_kind`, `owner_id`, `file_id` with null last, `path` with null last, `reason`, `code`.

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
| `rule_version` | `Id` | Required, non-null | Handoff manifest policy version (equal to trusted deployment policy version). |
| `rules` | list of strings | Required, non-null | At least one inclusion rule string. |
| `enumeration` | closed object with required fields `endpoint` and `query` | Required, non-null | Authorized way to enumerate missing coverage. |

Within `enumeration`, `endpoint` is the constant literal `/api/v1/runs/{run_id}/pairs`, and `query` is a closed object with required field `status` having the constant literal value `not_evaluated`.

#### CandidateRecall

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `status` | one of `estimated` or `unknown` | Required, non-null | Core recall reporting status; exhaustive complete enumeration is Core `Validated` and therefore `estimated` with estimate 1.0. |
| `method_version` | `Id`, or null | Required, nullable | Core `Unknown.method_version`; null when `status` is `estimated`, non-empty when `unknown`. |
| `estimate` | `Unit`, or null | Required, nullable | Recall estimate; non-null only when `status` is `estimated`. |
| `uncertainty` | `UncertaintyInterval`, or null | Required, nullable | Recall uncertainty; non-null only when `status` is `estimated`. |
| `blind_spots` | list of strings, or null | Required, nullable | Core `Unknown.blind_spots`; null when `status` is `estimated`, copied list (possibly empty) when `unknown`. |

When `status` is `estimated`, `estimate` is a number and `uncertainty` is an object, while `method_version` and `blind_spots` are null. When `status` is `unknown`, `estimate` and `uncertainty` are null while `method_version` is non-empty and `blind_spots` is a list. Any other combination is invalid.

#### CoverageLedger

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `mode` | `Mode` | Required, non-null | Run comparison mode. |
| `coverage_complete` | boolean | Required, non-null | True only when mode is exhaustive, `not_evaluated_pairs` is zero, `partial_pairs` is zero, and `approximate_index` is null. |
| `incomplete_coverage` | boolean | Required, non-null | True when `not_evaluated_pairs` is positive, `partial_pairs` is positive, `approximate_index` is non-null, or mode is `candidate`. |
| `eligible_pairs` | integer of at least 0 | Required, non-null | Count of eligible unordered pairs in the batch. |
| `candidate_pairs` | integer of at least 0 | Required, non-null | Count of nominated candidate pairs; equals `eligible_pairs` in exhaustive mode. |
| `evaluated_pairs` | integer of at least 0 | Required, non-null | Includes `partial_pairs`; counts pairs with status `evaluated` or `partial`. |
| `partial_pairs` | integer of at least 0 | Required, non-null | Subset of `evaluated_pairs` with `PairRecord.status` value `partial`. |
| `not_evaluated_pairs` | integer of at least 0 | Required, non-null | Counts pairs with status `not_evaluated`; `evaluated_pairs` plus `not_evaluated_pairs` equals `eligible_pairs`. |
| `not_evaluated_by_reason` | `CoverageBreakdown` | Required, non-null | Breakdown of not-evaluated pairs; partial pairs are not counted here. |
| `inclusion` | `CoverageInclusion` | Required, non-null | Inclusion rules and missing-coverage enumeration. |
| `candidate_recall` | `CandidateRecall` | Required, non-null | Candidate recall status and disclosure. |
| `approximate_index` | `CandidateIndexSpec`, or null | Required, nullable | Approximate index version and parameters; null for exact exhaustive runs. |

Invariants: `partial_pairs` is at most `evaluated_pairs`; `eligible_pairs` equals `evaluated_pairs` plus `not_evaluated_pairs`; the sum of values in `not_evaluated_by_reason` equals `not_evaluated_pairs`; `coverage_complete` equals Core `complete` and `incomplete_coverage` equals its negation. Partial pairs are evaluated for coverage counting but carry status `partial` and non-empty `reason_codes`, are enumerable via `listRunPairs` with `status` value `partial`, and are not enumerated when `status` is `not_evaluated`. In exhaustive mode `approximate_index` is null and Core `default_recall` is `Validated` mapping to `candidate_recall.status` `estimated` with estimate 1.0; in exhaustive mode `incomplete_coverage` is true when either `not_evaluated_pairs` or `partial_pairs` is positive. In candidate mode `incomplete_coverage` is true and `candidate_recall.status` is `estimated` or `unknown`.

#### AnalysisContextProvenance

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `version` | `Id` | Required, non-null | Effective analysis-context digest domain identifier (v1 `homework-detector/analysis-context/v1`). |
| `sha256` | `Sha256` | Required, non-null | Domain-separated framed SHA-256 over the effective analysis context in canonical field order and UTF-8 byte order, excluding content bytes and itself. |

#### LoadedArtifact

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `role` | one of `encoder`, `scorer`, `calibration`, or `threshold` | Required, non-null | Loaded artifact role. |
| `artifact_id` | `Id` | Required, non-null | Loaded artifact identifier. |
| `artifact_sha256` | `Sha256` | Required, non-null | Loaded artifact SHA-256. |
| `version` | `Id` | Required, non-null | Loaded artifact version. |

#### ReplayProvenance

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `context` | `AnalysisContextProvenance` | Required, non-null | Effective analysis-context provenance. |
| `artifacts` | list of `LoadedArtifact` | Required, non-null | Core loaded artifact list copied as-is (may be empty when no model/calibration/threshold artifact was loaded); unique roles; ordered canonically as `encoder`, `scorer`, `calibration`, `threshold`; presence matches the manifest and actually loaded artifacts. No invented minimum item count. |
| `replay_provenance_sha256` | `Sha256` | Required, non-null | Domain-separated framed SHA-256 over verified snapshot digest, complete VersionManifest, context digest, and sorted loaded artifact identities (with optional runtime binding per Core), excluding itself and distinct from both snapshot and context digests. |
| `runtime` | `Id`, or null | Required, nullable | Core optional bound runtime identity; non-empty when present, null when unbound. |

#### VersionManifest

Flat version provenance mirroring Core's native VersionManifest fields (no invented nested sub-objects).

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `input_snapshot_sha256` | `Sha256` | Required, non-null | Core input snapshot content hash. |
| `pipeline_version` | `Id` | Required, non-null | Pipeline version. |
| `normalization_versions` | list of non-empty `Id` | Required, non-null | At least one normalization version string. |
| `chunking_version` | `Id` | Required, non-null | Chunking version. |
| `candidate_index_version` | `Id`, or null | Required, nullable | Candidate index version, or null when not applicable. |
| `candidate_index_parameters` | `ScalarMap` | Required, non-null | Candidate index parameters; NamedParameter names/values mapped to string entries; duplicate names invalid; empty map allowed. |
| `encoder_artifact_id` | `Id` | Required, non-null | Encoder artifact identifier. |
| `encoder_artifact_sha256` | `Sha256` | Required, non-null | Encoder artifact SHA-256. |
| `tokenizer_revision` | `Id` | Required, non-null | Tokenizer revision. |
| `calibration_version` | `Id`, or null | Required, nullable | Declared calibration version, or null when absent. |
| `threshold_policy_version` | `Id` | Required, non-null | Threshold policy version. |
| `configuration_version` | `Id` | Required, non-null | Configuration version. |
| `random_seed` | integer of at least 0 | Required, non-null | Deterministic random seed (Core `u64`). |
| `runtime_version` | `Id` | Required, non-null | Runtime version. |
| `handoff_version` | `Id` | Required, non-null | Handoff version; must equal Core `PipelineHandoff.handoff_version`. |
| `replay_provenance` | `ReplayProvenance`, or null | Required, nullable | Verified replay provenance for completed handoffs; present as null for pending runs (before a handoff exists) and failed runs before handoff. |

#### SupportScope

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `in_domain` | boolean | Required, non-null | Derived from Core `CalibratedRisk.applicability == InDomain`; must be true for calibrated risk. |
| `support_count` | integer of at least 0 | Required, non-null | Calibration-split support count copied from Core support scope. |
| `modality` | list whose items are one of `text`, `code`, or `mixed` | Required, non-null | Core support-scope modality list copied as-is (may be empty). |
| `languages` | list of non-empty strings | Required, non-null | Core support-scope language list copied as-is (may be empty). |
| `length_regime` | `Id`, or null | Required, nullable | Core optional length regime. |
| `cohort_size_regime` | `Id`, or null | Required, nullable | Core optional cohort-size regime. |
| `assignment_family` | `Id`, or null | Required, nullable | Core optional assignment-family identifier. |

#### RiskAssessment

`RiskAssessment` is a discriminated DTO whose `status` field selects exactly one of the two closed variants Core actually emits: `CalibratedRiskAssessment` for `calibrated` and `UncalibratedRiskAssessment` for `uncalibrated`. There is no `fully_explained` RiskAssessment variant; Core emits no risk assessment for fully explained or unscored pairs and `PairRecord.calibrated_risk` is null for them.

##### CalibratedRiskAssessment

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `status` | constant literal `calibrated` | Required, non-null | Calibrated variant selector. |
| `ordinal_score` | finite number | Required, non-null | Raw ordinal score from the same pair's Core `PairHandoff.raw_score`, not a probability; never fabricated from calibrated value. |
| `review_priority_band` | non-empty `Id` | Optional, nullable | Threshold policy band label (`band.label`); omitted or null when Core band is absent. |
| `calibration_version` | `Id` | Required, non-null | Calibration version from Core assessment (must be present). |
| `threshold_version` | `Id` | Required, non-null | Threshold policy version from Core assessment. |
| `copying_positive_likelihood` | `Unit` | Required, non-null | Calibrated likelihood of the declared `copying_positive` target label. |
| `uncertainty` | `RiskUncertainty`: either `UncertaintyInterval` or `UncertaintyBand` | Required, non-null | Core `Uncertainty::Interval` or `Band`; `Undefined` fails closed. |
| `target` | constant literal `copying_positive` | Required, non-null | Calibration target label; Core target must equal it. |
| `reference_population` | `Id` | Required, non-null | Reference population identifier. |
| `base_rate` | `Unit` | Required, non-null | Base-rate assumption. |
| `support_scope` | `SupportScope` | Required, non-null | Calibration applicability support copied from Core; `in_domain` true from Core applicability. |

##### UncalibratedRiskAssessment

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `status` | constant literal `uncalibrated` | Required, non-null | Uncalibrated variant selector. |
| `ordinal_score` | finite number | Required, non-null | Core uncalibrated ordinal score; never a numeric probability. |
| `review_priority_band` | non-empty `Id` | Optional, nullable | Threshold policy band label (`band.label`); omitted or null when Core band is absent. |
| `calibration_version` | `Id`, or null | Required, nullable | Core assessment calibration version when present, otherwise null. |
| `threshold_version` | `Id` | Required, non-null | Threshold policy version from Core assessment. |
| `caveats` | list of strings | Required, non-null | One-element list containing the exact non-empty Core uncalibrated caveat string. |

Risk variant semantics: calibrated means in-domain support with numeric interval or band uncertainty and a calibrated copying-positive likelihood, plus the same pair's raw ordinal score from `pair_handoffs`; uncalibrated means ordinal score only with no numeric probability and the Core caveat string. Fully explained pairs have `fully_explained` true and `calibrated_risk` null (no risk score or risk variant). Generated OpenAPI enforces the two closed variants with only their Core-sourced fields.

#### RawSimilarity

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `localized_strength` | `Unit` | Required, non-null | Localized match strength observation from Core `localized_match_strength`. |
| `matched_coverage_left` | `Unit`, or null | Required, nullable | Left matched coverage from Core `left_matched_coverage`; null when Core reports it unavailable. |
| `matched_coverage_right` | `Unit`, or null | Required, nullable | Right matched coverage from Core `right_matched_coverage`; null when Core reports it unavailable. |

No `overall` or `measure_version` field exists because Core produces neither; `spatial_distribution`, `matched_chunk_pairs`, and `exact_match` remain internal.

#### CohortRelative

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `baseline_id` | `Id` | Required, non-null | Core `baseline.version`. |
| `baseline_kind` | one of `cohort_empirical`, `pooled_prior`, or `template_aware_prior` | Required, non-null | Baseline category mapped from Core `BaselineKind`. |
| `robust_z` | number, or null | Required, nullable | Core `anomaly_score` when available. |
| `percentile` | number from 0 through 100 inclusive, or null | Required, nullable | Core cohort percentile when available. |
| `small_cohort_caveat` | boolean | Required, non-null | Core baseline small-cohort caveat flag. |
| `contaminated_fallback` | boolean | Required, non-null | True iff Core baseline is contaminated or has a fallback. |

When `small_cohort_caveat` is true, `percentile` must be null. No `caveats` field exists because Core emits no cohort-relative caveat list.

#### AlternativeExplanation

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `flag` | one of `shared_source`, `boilerplate`, `permitted_collaboration`, or `repeated_across_cohort` | Required, non-null | Core explanation category (CommonBoilerplate maps to `boilerplate`); no template_or_starter/common_library values exist. |
| `confidence` | `Unit` | Required, non-null | Confidence in the alternative explanation. |
| `cited_registry_id` | `Id`, or null | Required, nullable | Core `registry_id` when citing batch-local shared-source content. |
| `summary` | `Id` | Required, non-null | Non-empty Core explanation summary. |

#### EvidenceSpan

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `side` | one of `left` or `right` | Required, non-null | Submission side of the evidence span. |
| `provenance` | one of `chunk` or `exact_file` | Required, non-null | Span provenance: normalized chunk evidence (`ChunkProvenance`) or byte-identical full-file evidence (`RawFile`). |
| `file_id` | `Id` | Required, non-null | File identifier within the side. |
| `content_sha256` | `Sha256` | Required, non-null | SHA-256 of the immutable raw file bytes (submitted hash preserved). |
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
| `view_id` | `Id` | Required, non-null | Normalization view identifier from Core `span.view.view_id` (Core always attaches the current view reference, including exact-file spans). |
| `chunk_id` | `Id`, or null | Required, nullable | Core `ChunkProvenance.chunk_id` for `provenance: chunk`; null for `provenance: exact_file`. |

Invariants: `start_byte` must be less than `end_byte`; `end_byte` must be at most the raw file byte length; `byte_length` must equal `end_byte` minus `start_byte`; `excerpt_length` must equal the byte length of the exact raw excerpt. For `provenance: exact_file`, spans cover the entire nonempty file `[0, file byte length)`, `chunk_id` is null, `view_id` remains the Core current view identifier, and an empty byte-identical file emits no span. When `location_status` is `available`, all four line and column fields are non-null integers of at least 1; when `location_status` is `unavailable`, all four are null.

#### EvidenceAnnotation

Closed object mapping one Core `EvidenceAnnotation` losslessly.

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `kind` | one of `shared_source`, `permitted_collaboration`, `boilerplate`, or `repeated_across_cohort` | Required, non-null | Core annotation kind. |
| `registry_id` | `Id` | Optional, non-null when present | Present iff `kind` is `shared_source`; omitted otherwise. |
| `collaboration_id` | `Id` | Optional, non-null when present | Present iff `kind` is `permitted_collaboration`; omitted otherwise. |

#### EvidenceMatch

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `evidence_id` | `Id` | Required, non-null | Evidence identifier copied unchanged from Core; unique per pair. |
| `left` | `EvidenceSpan` | Required, non-null | Left-side raw evidence span. |
| `right` | `EvidenceSpan` | Required, non-null | Right-side raw evidence span. |
| `annotations` | list of `EvidenceAnnotation` | Required, non-null | Core annotations copied in Core canonical order; may be empty. |

No `match_strength`, `boilerplate_annotation`, `cited_registry_id`, or `is_top_evidence` field exists because Core produces none of these as evidence-match fields; annotations are represented exactly by `annotations`.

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
| `definition_version` | `Id` | Required, non-null | Must equal the locally stored active authority version `homework-ontology/1`. |

#### PairReview

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `review_id` | `Id` | Required, non-null | Review identifier. |
| `run_id` | `Id` | Required, non-null | Run identifier. |
| `pair_id` | `Id` | Required, non-null | Pair identifier. |
| `disposition` | `Disposition` | Required, non-null | Reviewer disposition from the REQ-027 ontology. |
| `rationale` | string from 1 through 4000 characters | Required, non-null | Reviewer rationale. |
| `supporting_evidence_ids` | list of `Id` values | Required, non-null | Items must be unique. |
| `definition_version` | `Id` | Required, non-null | Active label definition authority version `homework-ontology/1`. |
| `reviewer_id` | `Id` | Required, non-null | Authenticated account `user_id` of the reviewer, recorded in the audit trail. |
| `reviewed_at` | `Timestamp` | Required, non-null | Review timestamp. |
| `advisory_only` | constant literal `true` | Required, non-null | Review is advisory only and triggers no automatic consequence. |

#### PairRecord

| Field | Value domain | Presence and nullability | Meaning, constraints, and invariants |
|---|---|---|---|
| `pair_id` | `Id` | Required, non-null | Core-computed pair identifier copied unchanged from Core `PairRecord.pair_id`; the server never re-derives it. |
| `left_submission_id` | `Id` | Required, non-null | Left submission identifier (Core canonical ascending order). |
| `right_submission_id` | `Id` | Required, non-null | Right submission identifier. |
| `mode` | `Mode` | Required, non-null | Run mode. |
| `status` | `PairStatus` | Required, non-null | Pair evaluation status. |
| `reason_codes` | list of `ReasonCode` | Required, non-null | Items must be unique. |
| `raw_similarity` | `RawSimilarity`, or null | Required, nullable | Raw similarity observation. |
| `cohort_relative` | `CohortRelative`, or null | Required, nullable | Cohort-relative observation. |
| `calibrated_risk` | `RiskAssessment`, or null | Required, nullable | Calibrated or uncalibrated risk assessment, or null when Core emits none (fully explained or unscored). |
| `alternative_explanations` | list of `AlternativeExplanation` | Required, non-null | Alternative explanation flags. |
| `fully_explained` | boolean | Required, non-null | True iff Core `ExplanationStatus::FullyExplained`. |
| `evidence_count` | integer of at least 0 | Required, non-null | Number of evidence entries. |
| `review_status` | one of `unreviewed` or `reviewed` | Required, non-null | Review state. |
| `versions` | `VersionManifest` | Required, non-null | Version provenance mapped from the Core handoff. |

Invariants: when `status` is `not_evaluated`, `raw_similarity`, `cohort_relative`, and `calibrated_risk` are null; `alternative_explanations` is empty; `fully_explained` is false; `evidence_count` is 0; `reason_codes` is non-empty; and `PairDetail.evidence` is empty. Such pairs are never low risk and carry no fabricated evidence. When `status` is `evaluated` or `partial`, `raw_similarity` and `cohort_relative` are non-null, while `calibrated_risk` maps Core `PairRecord.risk` and may be null when Core produces no risk estimate (missing required scoring signal or fully explained). When `status` is `partial`, `reason_codes` is non-empty; some content was evaluated while excluded files are recorded in the run exclusion ledger and never represented as low risk. `fully_explained` is true iff Core `ExplanationStatus::FullyExplained`; when true, `calibrated_risk` is null and the pair carries no copying-positive risk or band; there is no separate fully-explained RiskAssessment variant. `evidence_count` equals the stored evidence entry count. `review_status` is server-derived: `unreviewed` until a review is stored, then `reviewed`.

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
| `items` | list of `PairRecord` | Required, non-null | Pair list items for the requested page; never include evidence, reviews, or `excerpt_base64`. |
| `page` | integer of at least 1 | Required, non-null | One-based page number echoed from the request. |
| `limit` | integer from 1 through 200 inclusive | Required, non-null | Page size echoed from the request. |
| `total` | integer of at least 0 | Required, non-null | Total number of matching pairs before pagination. |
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

Invariants: when `state` is `accepted` or `running`, `coverage` is null, pending-run coverage is not fabricated, and `versions.replay_provenance` is null because no handoff exists yet; when `state` is `completed`, `coverage` is non-null and `versions.replay_provenance` is non-null mapped from the Core handoff; when `state` is `failed`, `coverage` may be null or partial coverage, `failure` may be present, and `versions.replay_provenance` is null when failure occurred before handoff. `manifest` never echoes submission files or shared-source content bytes and includes `schema_version`/`policy_version` from trusted deployment version inputs.

## Generated OpenAPI schema shape

The generated OpenAPI 3.1 document represents the data model above with this shape:

- Every named DTO and shared type is emitted once under `components.schemas` using its exact name, including `Id`, `Sha256`, `Unit`, `Timestamp`, `Code`, `SafePath`, `Mode`, `PairStatus`, `View`, `UncertaintyInterval`, `UncertaintyBand`, `RiskUncertainty`, `Disposition`, `ReasonCode`, `ExclusionReason`, `EvidenceAnnotation`, `AnalysisContextProvenance`, `LoadedArtifact`, `ReplayProvenance`, every named object defined in this data model, and the account DTOs `User`, `LoginRequest`, `LoginResponse`, `ChangePasswordRequest`, `UserCreateRequest`, `UserUpdateRequest`, `UserListResponse`, `ResetPasswordRequest` defined under [Account operations](#account-operations). Fields reference shared schemas by reference rather than duplicating definitions. At contract version `0.2.0`, `ErrorDiagnostic` is not defined in `components.schemas` and no `diagnostic` property is emitted; the future pre-promotion protocol-delta contract version adds `ErrorDiagnostic` and the optional `diagnostic` property only for detection responses as specified under [Future pre-promotion protocol-delta: internal error diagnostics](#future-pre-promotion-protocol-delta-internal-error-diagnostics), and availability promotion retains that schema unchanged.
- Closed object schemas reject additional properties and list every non-optional property as required, including properties that are required and nullable. Optional properties are not listed as required. Nullable properties allow null in addition to their declared value domain using OpenAPI 3.1 null typing while remaining required when they are not optional.
- At contract version `0.2.0`, `ErrorResponse.error` contains only `code`, `message`, `request_id`, and optional `field_errors`; no `diagnostic` property or `ErrorDiagnostic` schema exists until the pre-promotion protocol-delta version.
- `RiskAssessment` is emitted as a tagged discriminated schema whose discriminator is the `status` field and maps `calibrated` to `CalibratedRiskAssessment` and `uncalibrated` to `UncalibratedRiskAssessment`, each a closed variant schema; there is no `fully_explained` variant. `RiskUncertainty` is represented by the closed schemas `UncertaintyInterval` and `UncertaintyBand`; `PairDetail` and `VerifiedEvidenceSpan` are emitted as closed schemas with explicit properties; no variant is an open map.
- `PairDetail` is emitted as its own closed object schema with the flattened `PairRecord` properties plus required `evidence` containing `VerifiedEvidenceMatch` entries and required `reviews` containing `PairReview` entries; list items use `PairRecord`, which omits `evidence` and `reviews`. `EvidenceMatch` and `VerifiedEvidenceMatch` carry `annotations` containing closed `EvidenceAnnotation` objects (kind plus optional registry_id or collaboration_id constrained by kind); no match_strength, boilerplate_annotation, cited_registry_id, or is_top_evidence property exists.
- `OpenApiDocument` is the only open document schema, allowing additional top-level document keys; `ScalarMap` is an open object whose additional properties permit string, number, or boolean values. All other domain objects reject additional properties.
- Enum values are exact string literals from this specification, including `Mode`, `PairStatus`, `View`, `Disposition`, `ReasonCode`, `ExclusionReason`, `RiskAssessment.status`, policy-defined review priority band labels (optional or null), `ExplanationFlag` (`shared_source`, `boilerplate`, `permitted_collaboration`, `repeated_across_cohort`), `EvidenceAnnotation.kind` (`shared_source`, `permitted_collaboration`, `boilerplate`, `repeated_across_cohort`), account roles `admin` and `member`, and evidence provenance `chunk` and `exact_file`, with no added aliases or case variants.
- Each operation object under its path and HTTP method carries `x-availability` with value `live` or `contract-only`: at contract version `0.2.0` exactly twelve operations have `live` (two public and ten account) and the six detection operations have `contract-only`; after approved REQ-063 promotion all eighteen have `live`. `components.securitySchemes` defines `bearerAuth` as HTTP bearer auth; the six detection operations and all protected account operations declare the `bearerAuth` security requirement, while the two public operations and `login` declare none. Success and error responses reference their named schemas; `createRun` declares the `Location` header on `202`, the six detection operations declare the `WWW-Authenticate` header on `401`, and protected account operations declare `WWW-Authenticate` on `401` as specified under Account operations.
- `getHealth` returns `200` `HealthResponse`; `getOpenApiDocument` returns `200` `OpenApiDocument`; all account and detection operations return the exact success and error responses defined in this specification. No operation or component is added outside this specification and the typed Rust `utoipa` declarations.

## Local acceptance details

### REQ-058 local checks (contract 0.2.0)

- At contract version `0.2.0`, live operations are exactly the two public `GET` operations (`GET /api/v1/health`, `GET /api/v1/openapi.json`) and the ten account operations listed under [Account operations](#account-operations); the six detection operations are contract-only typed declarations not mounted in the Axum router and not served. `GET /api/v1/health` without a session returns `200` JSON whose only field is `status` with value `ok`; `GET /api/v1/openapi.json` without a session returns `200` JSON freshly generated in memory on every request, not cached or read from disk, matching this specification's eighteen routes, schemas, security, and availability, and equal to the JSON emitted on standard output by `cargo run --quiet --bin export-openapi` for the same build.
- `cargo run --quiet --bin export-openapi` emits only the generated OpenAPI 3.1 JSON document on standard output, with all eighteen operations and per-operation `x-availability` metadata, and exits without starting the HTTP server, opening or creating the database, caching the document, or writing any JSON or YAML OpenAPI file into the repository.
- The generated document defines all eighteen operations and marks exactly the two public and ten account operations with `x-availability` value `live` and the six detection operations with `x-availability` value `contract-only`; the six detection operations exist as typed Rust declarations only and are not mounted. After approved REQ-063 promotion, all eighteen operations have `x-availability` value `live` while remaining defined by the same typed declarations and schemas.
- Requests to any contract-only operation or any undeclared route never return a successful response; they do not dispatch, simulate, or present contract-only behavior. Wrong-method requests on live paths return `405 Method Not Allowed`; refusal bodies use the redacted `ErrorResponse` envelope. After approved REQ-063 promotion, requests to undeclared routes still never return a successful response.
- The `--bind` CLI flag binds only loopback; optional `--web-dir` serves static non-API assets only and never changes `/api/` behavior or availability, never serves symlinks or hard-linked files, and never serves SQLite database/sidecars or bootstrap/ownership/pending-cleanup files; DB/sidecar/bootstrap paths overlapping `--web-dir` are rejected before initialization/serving; optional `--db <path>` selects the local SQLite path with default `server.sqlite3` in the startup directory, no migration, and fail-closed missing/incompatible/unowned-schema behavior; `export-openapi` is database-pure.
- Wire payload conformance: UTF-8 JSON, snake_case, closed domain objects rejecting unknown fields, opaque identifiers, lowercase 64-character hexadecimal SHA-256 hash fields, base64 raw file bytes, exact `exhaustive` and `candidate` modes, exact `evaluated`, `partial`, and `not_evaluated` statuses, exact REQ-027 disposition values, exact `admin` and `member` roles, exact `chunk` and `exact_file` evidence provenance, detection request identifier values limited to 128 UTF-8 bytes before expansion with `422` rejection, visible `Id` outputs (including Core-generated `pair_id`/`evidence_id`) preserved unchanged, and no manual token/role-scope/cursor/roster fields or clauses remain in the contract.
- Account operation conformance: the ten account operations enforce session token format and digest-only persistence, 604800-second lifetime, logout current-session-only, immediate all-session invalidation on password change/reset, disable, role change, and physical deletion, Argon2id password hashing, exact case-sensitive username and password scalar rules, login domain violations returning `422` with valid-domain unknown/disabled/deleted/bad-credentials returning indistinguishable `401`, admin-only `/users`, last-admin `409` `last_admin`, `409` `username_taken`, `404` `not_found`, `403` `insufficient_role`, `413` `request_too_large`, `422` `validation_failed`, `500` internal redaction, stable ascending username list order, bootstrap first-startup fixed username `admin` / password-only adjacent `<db>.bootstrap` rules, transactional bootstrap change/reset/delete with pending cleanup recorded atomically, verified original-file-only removal (never same-name replacements) and restart retry, first-start unowned collisions fail closed, required DB tables/columns/triggers validated before serving with no unowned adoption, permanent `user_id` retirement, username reuse after physical deletion, retained historic identifiers/audit, and admin-only access to orphaned tasks.
- Detection contract schema conformance: `ManifestSummary`/`SharedSourceSummary` contain `schema_version`/`policy_version` from trusted deployment version inputs and no shared-source files or content bytes; `ExclusionLedger` carries only typed owner/entries fields; verified authorized `excerpt_base64` appears only in `PairDetail` evidence (`VerifiedEvidenceSpan`/`VerifiedEvidenceMatch`), never in lists or other responses, and no excerpt bytes are base64-encoded/held before authorized detail projection; batch create DTO contains no cohort/assignment/scope/cross-cohort/permitted-collaboration identifiers and rejects duplicate `registry_id` values; pair/page/review DTOs use `page`, `limit`, `total` with no cursor; DTOs contain only real Core-sourced fields (no `overall`, `measure_version`, `match_strength`, `is_top_evidence`, `boilerplate_annotation`, `cited_registry_id` on evidence matches, `CohortRelative.caveats`, invented nested version DTOs, `not_applicable` recall, or `fully_explained` risk variant); `RiskAssessment` two variants and trimmed `SupportScope` constraints, coverage ledger invariants, evidence `provenance` with non-null `view_id`/nullable `chunk_id`, `annotations` list, optional/null policy bands, nullable `calibrated_risk`, replay provenance with optional/null `runtime` and Core-permitted artifact cardinality, and pending `replay_provenance` null are enforced by generated schema and typed serialization/deserialization.
- Public reader documentation is status-neutral over all eighteen operations without live/declared counts or implementation-status claims, while machine `x-availability` metadata is truthful; all human-readable OpenAPI metadata and reader documentation are Simplified Chinese and wire identifiers remain English (REQ-061). At contract version `0.2.0`, `ErrorResponse.error` emits no `diagnostic` and the generated schema contains no `ErrorDiagnostic`. Historical scaffold evidence for the superseded two-live/six-contract-only manual-token contract is retained separately and is not current acceptance evidence.

### REQ-040 local checks

- The declared review queue operation (`listRunPairs` with query `view` set to `review_queue`) specifies calibrated-priority ordering led by review priority with `pair_id` tie-break, page/limit/total pagination with default `page` 1 and `limit` 50, reviewer-capacity `limit`, coverage caveats on every page, and exclusion of `not_evaluated` and fully explained pairs; pair detail provides verified, authorized evidence context with `excerpt_base64` only there and alternative explanations; list items omit evidence, reviews, and excerpt bytes.
- The declared review write operation (`createPairReview`) requires a REQ-027 disposition, non-empty rationale, unique evidence references, and `definition_version` equal to the locally stored active authority `homework-ontology/1`; returns `201` `PairReview` with `reviewer_id` from the authenticated account, `reviewed_at`, and `advisory_only` value `true`; invalid disposition, rationale, or evidence references fail with `422` `validation_failed`; inactive definition version fails with `422` `definition_version_mismatch`; access, review actions, and denials are audited; multiple reviews are retained chronologically and `review_status` becomes `reviewed` after the first stored review.
- No route or workflow attaches an automatic consequence to a score, and review recording specifies no immediate online model update from a single case.
- Internal transactional review persistence/query services may be implemented before promotion under the early internal implementation rules; because the REQ-040 detection operations remain contract-only under REQ-063 at contract version `0.2.0`, they are declared in the generated contract and not served until promoted under REQ-063 at the M4 gate.

### REQ-063 promotion checks (gated; not yet applicable)

- Before promotion: M0 scope/protocol decisions and M0–M3 milestone evidence are recorded, M3-J1 freeze is recorded, the `0.2.0` contract and internal detection business services (including real transactional result ingestion, queries, and reviews using the real local native Core typed preparation/handoff path) are implemented and verified with the six routes unmounted contract-only, the separate pre-promotion protocol-delta diagnostic contract version is implemented and verified while availability stays twelve live/six contract-only and detection routes remain unmounted, and explicit M4 promotion approval is recorded; superseded historical scaffold evidence is retained separately from current and final evidence; promotion is not presented as available; no worker startup, mock output, new model, or WebUI activation has occurred. The current `0.2.0` build emits no wire `diagnostic`.
- Internal implementation evidence: typed preparation and handoff are reused from the local native Rust core path with no Python, SDK, IO/IPC, JSONL, or separate model service; request identifier values are limited to 128 UTF-8 bytes before expansion with `422` rejection and visible output IDs (including Core-generated pair/evidence IDs) are preserved unchanged; submitted `content_sha256` values are passed to Core unchanged (no recomputation/replacement; Core `HashMismatch` isolation works); Core `assignment_id`/`cohort_id` are set to `run_id` within the single-batch scope; duplicate `shared_sources` `registry_id` values are rejected as `422`; pair and evidence IDs are copied from Core without a second derivation; immutable accepted context is persisted at acceptance and result ingestion binds/compares against it, rejecting drift as `core_output_invalid`; pair and coverage results are reconciled with native Core canonical pair/coverage checks against the full eligible set; pending runs store `VersionManifest.replay_provenance` null; no excerpt bytes are base64-encoded before authorized `PairDetail` projection; a nonrecoverable invalid persisted accepted job/context rolls back and performs an audited terminal failed-run transition with a redacted `ErrorResponse` without stalling the queue; transactional run acceptance/state, result ingestion from real Core handoff, coverage and pair queries with page/limit/total stable ordering, evidence projection with verified excerpts and exact annotations, review persistence/history with authority `homework-ontology/1`, audit, and local SQLite account/session rules are exercised in isolation; test-only records/fixtures do not fake execution or model scores; both public and ten account live operations and their contract remain unchanged.
- Diagnostic pre-promotion conformance (future protocol-delta version; absent from current `0.2.0` wire): generated schema adds the optional closed `ErrorDiagnostic` and exact allowlists; every detection `500` `internal_error`/`core_output_invalid` and persisted failed-run `ErrorResponse` carries required `stage`/`cause`/`retryable`, required `invariant` exactly for `core_output_invalid`, and optional `run_id`/`pair_id` correlation; every `4xx` and every account response omits `diagnostic`; `request_id` matches across response, audit, stored failure, and content-free logs; forbidden content/secrets/paths never appear; every internal failure condition map row is exercised; current `0.2.0` schema/tests prove no `ErrorDiagnostic`/`diagnostic` is emitted before that version.
- Promotion evidence: a generated-contract comparison shows only detection operation `x-availability` and contract version metadata changed with the verified pre-promotion delta DTO schema (including `ErrorDiagnostic`) and account operation behavior retained unchanged; all eighteen operations are live; the two public operations and ten account operations keep their exact documented behavior; the six detection operations enforce their declared success and `400`/`401`/`404`/`409`/`413`/`422`/`429`/`500` behaviors, exact `error.code` values, owner/administrator concealed `404` access, closed schemas, and no manual token/role-scope/cursor/roster clauses; no OpenAPI file is cached or committed; undeclared routes still refuse; optional `--web-dir` serving does not add or alter `/api/` behavior.
- Limits and errors: request body over 64 MiB returns `413` `request_too_large` without parsing/truncation before acceptance; simultaneous failures on the six detection operations follow the recorded stage order (body cap, authentication, syntax, detection identifier length bound, concealed resource/ownership, readiness, business validation, duplicate then capacity) with internal failures mapped to redacted `500` `internal_error`/`core_output_invalid` and audited outcomes matching the error/status mapping; more than 500 submissions or 32 MiB total decoded bytes including shared sources returns `422` `run_limits_exceeded` before acceptance; per-file over 1 MiB decoded is isolated in the redacted `ExclusionLedger` (`file_too_large`) without failing the request or fabricating evidence; duplicate `run_id` returns `409` `duplicate_run_id` before queue capacity; full one-worker/eight-job queue returns audited `429` `queue_saturated` without creating a run record.
- Pending, persistence, and queue recovery: pending `getRun` returns coverage null while coverage/pair/review operations return `409` `run_not_ready`; exclusive single-instance scheduler ownership is held externally across startup recovery, claim, and execution with no additional coordination file; `createRun` persists transactionally before `202` with immutable accepted context; one worker resumes `accepted` runs only and marks interrupted `running` runs failed with redacted `internal_error`; completed results, coverage, pairs, evidence metadata, reviews, and audit entries commit atomically after native Core canonical pair/coverage reconciliation and accepted-context binding; invalid nonrecoverable persisted job/context causes audited terminal failed-run transition without stalling the queue; excerpt encoding occurs only for authorized `PairDetail`; persistence uses a local SQLite database without an encryption or key-file requirement and validates required tables/columns/triggers with no unowned adoption; account records, hashed passwords, session digests, transactional pending bootstrap cleanup/verified original-file cleanup/retry, unowned first-start fail-closed rules, and bootstrap rules share the store; `--web-dir` overlap rejection and no-symlink/hardlink/SQLite/bootstrap static serving hold.
- Access, ownership, and privacy: protected operations use server-issued opaque Bearer sessions with only SHA-256 digests persisted; missing/invalid/expired/revoked sessions return `401` `unauthenticated` with `WWW-Authenticate` and audited authentication failure with null or resolved principal; account roles are `admin`/`member`; `/users` operations are admin-only with audited `403` `insufficient_role`; detection runs are owned by their creating account and accessible only to that owner or an administrator, with concealed audited `404` `not_found` for non-owners and orphaned runs admin-only; evidence excerpts emit only after authorized exact byte-range/length/hash verification; no raw passwords, tokens, digests, SQL, paths, or content leak in errors, logs, or telemetry.
- Audit, evidence mapping, and review correctness: append-only audit records are written with state changes and cover authentication failures, denials, account/session lifecycle, run lifecycle, failures, evidence access, and review actions without secrets; Core-computed `pair_id` and `evidence_id` are copied unchanged with canonical ascending-ID left/right orientation (server performs no second derivation); the Core-to-server mapping table is enforced field-by-field against real Core outputs including nested `pair_handoffs` (`raw_score` for calibrated ordinal score), nullability, ordering, evidence provenance/span/hash/length/location invariants, exact annotations list, optional/null bands, typed exclusion owners, flat Core VersionManifest + replay provenance with optional runtime and Core-permitted empty/minimal artifacts, pending null replay provenance, and trimmed risk/coverage variants; invariant violations fail the run with `core_output_invalid`, no fabricated values, and no partial results; review requires ready results, owner/admin access, in-pair evidence, active ontology and locally stored authority `homework-ontology/1`, returns `201` `PairReview` with `advisory_only: true`, retains multiple reviews chronologically, and never triggers automatic consequences or model updates.
- Milestone gates and approval timing: M4 closes only after M3-J1, internal implementation/verification, the specification-defined server choices recorded with no unresolved default, explicit M4 promotion approval, B's post-freeze test evaluation draft, and recorded contract evidence; M5 UI entry requires M4 and explicit UI approval only, and exit requires B's final evaluation report and rehearsal with guide draft before rehearsal and publication after; no test tuning; M6 is a repeatable two-run local demo with functional local human review, does not claim production deployment, and does not replace the full release gate; M4 promotion approval, M5 UI approval, and numerical outcomes remain pending until evidenced.

## External requirement references

- Project layout and Rust scope: [architecture.spec.md](../architecture.spec.md) REQ-053, REQ-055.
- Label ontology and privacy/access requirements enforced at the boundary: [architecture.spec.md](../architecture.spec.md) REQ-027, REQ-046, REQ-047, REQ-048, REQ-049.
- OpenAPI and API-reference language localization: cross-project REQ-061 in [architecture.spec.md](../architecture.spec.md); internal docs remain English.
- Root milestone roadmap (M0–M6), joint demo acceptance, and role ownership: [architecture.spec.md](../architecture.spec.md), [architecture.task.md](../architecture.task.md).
- Typed model/dataset boundaries and web generation: [model/model.spec.md](../model/model.spec.md), [datasets/datasets.spec.md](../datasets/datasets.spec.md), [web/web.spec.md](../web/web.spec.md).
