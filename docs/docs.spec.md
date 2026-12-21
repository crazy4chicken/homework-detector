# Documentation Site Specification

Canonical design: [architecture.spec.md](../architecture.spec.md) · Task tracker: [docs.task.md](docs.task.md)

This document extracts and details the documentation-site requirements owned by the `docs/` subproject. Requirement IDs and their meaning come from the canonical specification; this document defines no new requirement IDs.

## Scope and external owners

- The documentation site is the standalone VitePress site under `docs/`, owning its own manifest, configuration, content, Vue components (internal only), and build output. It holds no application or model logic and is never the home of backend or WebUI code.
- Repository governance remains at the repository root under REQ-053; `docs/` must not duplicate or absorb it.
- The backend HTTP contract, REST standard, routes, payloads, security, and errors are owned by the [server specification](../server/server.spec.md), which requires the server to generate the OpenAPI 3.1 contract from Axum routes and typed DTOs (utoipa).
- The WebUI contract bindings and live connection are owned by the [web specification](../web/web.spec.md). The docs site is documentation only and exposes no API client or runtime service.
- The global goal, proof boundary, cross-cutting requirements, and root-owned REQ-061 language requirement remain defined only in [architecture.spec.md](../architecture.spec.md); documentation content must not contradict them. REQ-061 is referenced here, not redefined.

## Local responsibilities

- **Standalone site.** The site must build as its own VitePress project from configuration and content under `docs/`. Its only cross-project build input is the OpenAPI 3.1 JSON emitted on stdout by the server's `export-openapi` command, consumed directly in memory during docs build/dev; no generated JSON/YAML contract file may be persisted, committed, or read from disk. Build output stays inside `docs/` and is not committed at the repository root.
- **Public language.** All user-visible site pages, navigation, labels, headings, body copy, callouts, availability badges, and API reference prose are written in Simplified Chinese. Technical identifiers remain verbatim: HTTP methods and paths, operationIds, parameter/schema/field names, enum and availability values (`live`, `contract-only`), header names, JSON payload examples, commands (`export-openapi`), file names, and REQ IDs. Any required literal English public wording is replaced by its Simplified Chinese equivalent. Internal docs (`docs.spec.md`, `docs.task.md`), engineering comments, and implementation remain English.
- **Homepage.** `/` is a static homepage in Simplified Chinese that states the product purpose for authorized reviewers, the proof boundary as `相似度不能证明抄袭`, human authority over consequences, and links into the documentation and `公开 API 参考`. It must not claim that scores prove misconduct or make out-of-scope determinations.
- **Navigation.** Top navigation and sidebar use Simplified Chinese labels (for example `首页`, `概览`, `核心概念`, `责任使用与限制`, `公开 API 参考`) and link to the homepage, overview/workflow concepts, responsible-use and limitation concepts, and the Public API reference. Documentation states visible limitations where relevant: candidate-mode incomplete coverage, small-cohort caveats, and uncalibrated domains.
- **Vue boundary.** Vue components and `.vue` sources are permitted only as internal `docs/` implementation and must not appear in other subprojects (REQ-057).
- **Governance exclusion.** Built site routes and assets must exclude repository governance and metadata (`AGENTS.md`, `architecture.spec.md`, `architecture.task.md`, `.gitignore`), local tool metadata (`.omp/`, `.orca/`), and local spec/task governance files (`*.spec.md`, `*.task.md`, including `docs.spec.md` and `docs.task.md`). VitePress source discovery and build configuration must enforce this exclusion so none of those paths is rendered, copied, or publicly reachable.

## Public API reference boundary

The Public API reference is a Simplified Chinese rendering of the server-owned contract, not an independent HTTP definition. Contract identifiers and generated structure are preserved verbatim.

- **Single source.** The reference must be derived read-only, in memory, from the OpenAPI 3.1 JSON that the server's `export-openapi` command writes to stdout, executed at docs build/dev time; the server generates that document from Axum routes and typed DTOs (see [server specification](../server/server.spec.md)). The docs project must not hand-maintain, edit, or extend paths, methods, parameters, request/response schemas, status codes, or security/error definitions.
- **No persisted contract artifact.** No OpenAPI JSON/YAML contract file may be generated, persisted, committed, or read from disk by the docs project; `export-openapi` stdout is parsed directly in memory and never written out. The discarded hand-maintained contract JSON draft is not a docs source and must not be linked or published. The docs build must fail if `export-openapi` fails, emits malformed JSON, or omits required OpenAPI 3.1 structure; it must not fall back to stale hand-authored schema content.
- **Generated coverage.** The reference presents every operation, parameter, request body, response body, status code, security requirement, and error response present in the `export-openapi` stdout document. Labels and explanatory documentation copy are Simplified Chinese and may accompany generated content only when consistent with the canonical specification.
- **Live versus declared presentation.** The reference must visibly separate the two availability classes and never merge them; presentation labels are Simplified Chinese with raw availability identifiers preserved:
  - **Live public operations (2; label `实时（live）`):** `GET /api/v1/health` returning `{"status":"ok"}`, and `GET /api/v1/openapi.json` returning the generated canonical OpenAPI 3.1 document. These are the only live operations.
  - **Declared contract-only operations (6; 8 operations total; label `仅契约声明（contract-only）`):** run submission, run state/results, coverage ledger, pair listing/review queue, pair detail/evidence, and review disposition. These are declared asynchronous operations with request, response, and async status semantics; they must be labeled `仅契约声明（contract-only）` / 非实时 and must not be presented as available or invokable.
- **No runtime coupling.** The docs site makes no live API calls, does not serve or proxy the API, and does not present a client for contract-only operations.

## Requirement

**REQ-057 — Documentation site subproject.** The documentation site MUST live under the repository-root-relative `docs/` subproject as a standalone VitePress site. Vue MUST be used only within `docs/` as internal site implementation and MUST NOT appear in other project subprojects.
*Acceptance:* `docs/` contains a standalone VitePress site configuration and content buildable as its own site; any Vue components or `.vue` source files appear only under `docs/`.

### Local acceptance details for REQ-057

1. `docs/` contains its own VitePress configuration and content that builds into a static homepage with navigation and a Public API reference; Vue usage exists only under `docs/`.
2. The homepage and navigation satisfy the homepage and navigation responsibilities above in Simplified Chinese, without contradicting the canonical specification.
3. The Public API reference is generated in memory from `export-openapi` stdout, covers all eight operations, clearly separates two live operations from six contract-only async operations in Simplified Chinese, persists no JSON/YAML contract file, contains no hand-maintained duplicate schema or link to the discarded draft, and fails the build when the command fails or its stdout is unavailable or invalid.
4. The built site output contains no repository governance files, local tool metadata, or local `*.spec.md`/`*.task.md` files as routes or assets.

## Root language requirement

REQ-061 is owned at the repository root in [architecture.spec.md](../architecture.spec.md) and [architecture.task.md](../architecture.task.md). It is referenced here without redefining it.

### Local acceptance details for REQ-061

1. Every public site page, navigation item, label, heading, callout, badge, and API reference description is written in Simplified Chinese.
2. Technical identifiers remain verbatim: HTTP methods and paths, operationIds, parameter/schema/field names, enum and availability values (`live`, `contract-only`), header names, JSON payload examples, commands (`export-openapi`), file names, and REQ IDs.
3. Required public literal wording uses Simplified Chinese: the homepage proof boundary is `相似度不能证明抄袭`; navigation labels are Simplified Chinese (`首页`, `概览`, `核心概念`, `责任使用与限制`, `公开 API 参考`); availability labels are `实时（live）` and `仅契约声明（contract-only）` / 非实时. No required literal English public wording remains.
4. The API reference renders all eight operations in Simplified Chinese while preserving generated contract identifiers and structure; contract-only operations are clearly labeled `仅契约声明（contract-only）` / 非实时 and never presented as available or invokable.
5. Internal docs (`docs.spec.md`, `docs.task.md`), code comments, and non-public engineering material remain English.
