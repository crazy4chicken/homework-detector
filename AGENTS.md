# AGENTS.md

Operating rules for this repository. The product detects copying risk in text and code homework using a shared encoder, cohort-aware comparison, and evidence for human review. Keep this file short; the specs are the authority.

## Canonical specifications and ownership

- `architecture.spec.md` owns cross-cutting requirements only: goal and proof boundary, global flow, public-data scope and security, reproducibility, project placement, implementation scope, and typed component boundaries. It contains the ownership index.
- Each subproject owns its requirements in `<dir>/<dir>.spec.md` paired with `<dir>/<dir>.task.md`: `core/`, `model/`, `datasets/`, `server/`, `web/`, `docs/`. A requirement is normative in the document that owns it per the root ownership index.
- Requirements carry stable `REQ-NNN` IDs and explicit acceptance criteria. IDs are permanent: never renumber or reuse them; supersede in place and note the replacement. Former `REQ-069` is reserved and must not be reused.
- Do not duplicate requirements between root and local specs. The spec mandates stacks and boundaries only where a requirement fixes them; do not prescribe extra packages, versions, or unrelated technology, and keep unspecified choices free. No commands are invented here: use only runtimes, package managers, and commands the repository already configures or documents.

## Paired task files

- Every `<name>.spec.md` pairs with a sibling `<name>.task.md` (for example `architecture.spec.md` ↔ `architecture.task.md`, `core/core.spec.md` ↔ `core/core.task.md`). The task file is a derived execution checklist for tracking work against its spec; it never overrides or redefines the spec.
- Task items reference stable `REQ-NNN` IDs explicitly and are grouped by spec area. Use Markdown checkboxes: `[ ]` for pending or incomplete work and `[x]` only for verified-complete work. Optional inline `In progress` or `Blocked: <reason>` may annotate unchecked entries.
- When a spec gains or amends a requirement, create or sync its paired task file in the same change: add or update the corresponding checkbox entries without renumbering or reusing existing IDs. Root tasks track root-owned requirements; local tasks track local requirements.
- Keep task status current as work proceeds: mark the item `In progress` at implementation start, annotate `Blocked: <reason>` when stuck, and check `[x]` only after verification passes, including a short verification note (what ran and its result). Never claim progress before implementation exists.

## Spec -> code workflow

1. **Locate ownership first.** Use the ownership index in `architecture.spec.md` to find the owning local spec and paired task item for the `REQ-NNN` your change serves. Read and clarify the owning spec before touching code; if the change is cross-cutting, use the root spec. If no requirement covers the work, stop and clarify whether a spec needs a new or amended requirement.
2. **Update the owning spec and tracker before code.** Any change to user-visible or contract-level behavior must first update the owning local spec (or root spec for cross-cutting changes) and its paired task file. Get approval from the user or maintainer, then implement. Never slip behavior changes in under the label of a fix, and never copy requirements into the root spec when a local spec owns them.
3. **Trace to focused tests.** Each acceptance criterion maps to focused, deterministic, isolated tests that fail when the criterion is violated. Test behavior and edge cases, not wiring, source text, or incidental defaults. Do not widen to a full-suite or slow run to answer a local question.
4. **Implement minimally.** Match existing patterns and naming. Delete code your change makes obsolete. Do not add speculative dependencies, frameworks, CI scaffolding, linters, benchmarks, or infrastructure that no requirement asks for.
5. **Verify and update the task.** Run the focused checks for the code you touched and report exactly what ran and what passed, failed, or was not run. Never fabricate verification. Check off the corresponding task item in the owning task file with a short evidence note only when verified; otherwise leave it unchecked with any block note.
6. **Report.** State files changed, the `REQ-NNN` IDs addressed, checks run, task-file status, and any deviation or ambiguity. Keep work-status notes out of committed code and specs; task files are the tracking home.

## File placement and stacks (REQ-053, REQ-055, and local specs)

- Every project or component, including documentation sites, must live in its own dedicated subdirectory below the repository root. Do not put application or library code, scripts, tests, project manifests, lockfiles, project config, site content, or build output directly in the root; keep project-specific files in their owning subtree.
- Repository governance and repo-wide metadata (`AGENTS.md`, `architecture.spec.md`, `architecture.task.md`, `.gitignore`), root CI workflow metadata (`.github/workflows/`, workflow definitions only), and local tool metadata (`.orca/`) are allowed at the root; never place project payload in metadata.
- Required stacks and paths (paths relative to the repo root; each is a dedicated subproject; details in each owning local spec):
  - `core/`, `datasets/`, `server/` — Rust subprojects: main detection engine, dataset preparation, and backend (REQ-055 in root; typed domain boundaries in REQ-060).
  - `model/` — Python only, model definition/training/inference/evaluation; a native `uv` project using `uv_build`, committed `uv.lock`, project-local `.venv`, and `uv sync`/`uv run` with no alternative package managers (REQ-054 in [model/model.spec.md](model/model.spec.md)); model work must be independently debuggable and testable with `uv` without building Rust first.
  - `web/` — only a blank Vite + React + TypeScript page; no Vue, no API client, no requests, no content (REQ-056 and optional explicit type generation from server stdout only, REQ-059, in [web/web.spec.md](web/web.spec.md)); this blank-page requirement remains mandatory until a separately approved M5 web activation.
  - `docs/` — standalone VitePress site; Vue allowed only internally within docs (REQ-057 in [docs/docs.spec.md](docs/docs.spec.md)).
- Before creating any file, check its destination path against the owning spec and the owning subtree; do not create unnecessary new directories.

## CI pinning (.github/workflows)

- GitHub Actions workflow definitions live only under `.github/workflows/` as root repository metadata; no project payload or build output belongs there. CI-only changes live in workflows and need no spec or task update unless product behavior or contracts change.
- Every external GitHub Action MUST be pinned to a full immutable 40-hex commit SHA with an inline comment naming the exact upstream release version; mutable tags, branches, and shortened SHAs are prohibited.
- Node, pnpm, and Rust toolchains MUST be pinned to exact versions (never ranges or `latest`) with installer checksum/integrity verification; dependency installs MUST use frozen lockfiles (`pnpm --frozen-lockfile`, `cargo --locked`, `uv --locked`).
- Workflows MUST use least-privilege permissions and MUST NOT persist generated contracts or auto-enable remote settings.

## Service contract and component boundaries (REQ-058, REQ-059, REQ-060)

- [server/server.spec.md](server/server.spec.md) is normative for the REST standard, routes, payloads, security, and errors, including live-versus-declared operation separation. Rust Axum routes and typed DTOs annotated with `utoipa` generate a fresh OpenAPI 3.1 document on each HTTP request to `GET /api/v1/openapi.json` and on CLI stdout only. The current baseline is mandatory: twelve live operations — the two unauthenticated public GET operations (`GET /api/v1/health` returning `{"status":"ok"}`, and `GET /api/v1/openapi.json`) plus ten account operations using ordinary member/admin accounts and local ownership/role authorization — and six detection operations contract-only, not mounted or served, until a separately approved M4 server promotion. Early internal detection business services (including real transactional result ingestion, queries, and reviews, and public DTO simplification) may proceed without detection execution, worker startup, mock output, new model, or mounting; no WebUI activation occurs before M5 approval. Machine `x-availability` metadata is truthful; the public docs reference is status-neutral across all 18 operations and must not imply that contract-only operations are callable.
- Never store, commit, or read an OpenAPI document from disk; no hand-maintained OpenAPI JSON/YAML contract exists, and any discarded draft is not a source or link target. The `web/` subproject remains only a blank Vite + React + TypeScript page with no API client, requests, or content until a separately approved M5 web activation; optional explicit type generation consumes only the server's OpenAPI 3.1 stdout into ignored `/web/src/generated/` files. The docs API reference is parsed in memory from that stdout.
- Keep cross-subproject boundaries explicitly typed (REQ-060 in root): the model `encode`/`score` interface (raw float score only, never a calibrated probability) and the dataset split exchange schema (`split` in `train`/`calibration`/`test`). REQ-060's standard-library-only constraint applies to pure Rust domain interface declarations, not to HTTP handlers, PyO3 adapters, or implementations, and mandates no separate Rust crate. In M2, `core/` embeds CPython directly through PyO3 using the same model APIs, with no IO transport between languages; callers consume these declarations instead of duplicating or bypassing them.

## Scientific invariants to preserve

Any change must keep these invariants true; update the owning spec and tests if a requirement touches them, never weaken them silently.

- **Shared encoder:** text and code submissions pass through one shared encoder path; equivalent normalized inputs must produce equivalent representations and comparison scores regardless of submission type.
- **Batch- and cohort-aware comparison:** comparisons respect declared cohort boundaries (course, assignment, term, or whatever the owning spec defines), with cross-cohort comparison bounded to declared assignment and cohort grouping scope. Do not replace cohort-scoped comparison with a naive global comparison or leak evidence across cohorts. In the local application server, one run is one comparison batch, comparisons never span runs or batches, optional user-supplied reference/template content is bounded to the batch, and the server does not manage university rosters, collaboration approvals, or cross-cohort declarations; a human reviewer assesses permitted collaboration. Offline dataset and research workflows retain explicit declared assignment and cohort scope; cohorts and assignment are exact grouping keys, not authorization; do not leak evidence across batches in either path.
- **Evidence for human review:** outputs are review evidence, not verdicts. Never present a score as proof of misconduct, never auto-penalize, and always keep the evidence (matched spans, similarity basis, caveats) inspectable by a human reviewer.
- **Determinism:** identical inputs and configuration produce identical results. No hidden randomness, clock dependence, or order-dependent scoring.
- **Thresholds and metrics:** do not tune, reinterpret, or silently change similarity thresholds, normalization, or scoring outside an approved spec update.
- **Public datasets and security:** all datasets, samples, and splits are public data; dataset privacy is out of scope (no mandatory pseudonymization, identifier/record suppression, masking, excerpt hiding, privacy-only authorization, dataset encryption/retention/custody/grant/approval/deletion gate, or aggregate-only reporting). Keep ordinary member/admin account authentication with local ownership/role authorization (members own only their own runs; admins all; unauthorized reads and reviews concealed), write permissions, batch/cohort scope integrity, offline operation, file safety, testing isolation, scientific exclusions, and no product activation outside the existing M4 promotion and M5 UI gates; never commit or log secrets, credentials, passwords, session tokens, SQL, paths, or internal diagnostics, add no unnecessary logging, data, or response fields, and preserve normal pagination/list/detail, error shape, and batch/cohort scope.

## Public language (REQ-061)

- Public-facing documentation, generated OpenAPI descriptions, README content, and WebUI user-visible text must be written in Simplified Chinese.
- Internal specifications, task trackers, agent guides, source code, comments, commands, and wire identifiers (routes, JSON field names, enum values, error codes, opaque IDs) remain in English. Localized public text must not translate or rename those identifiers or change requirement labels.
- Localization does not change requirement semantics: public docs and generated descriptions must still satisfy the owning specs and the contract.

## Specification writing style (interfaces and DTOs)

- In every `*.spec.md`, interface/API and DTO definitions MUST be written as structured natural language: prose, lists, and tables under clear headings. Specs MUST NOT contain code blocks, pseudo-code, type syntax, JSON/YAML/schema dumps, or function/type signatures.
- For each interface or API operation, explain its purpose, method, path, access/security requirements, inputs, outputs, success status, and error behavior. For each DTO field, state its name, meaning, value domain, cardinality, presence versus nullability, constraints, and cross-field invariants.
- Exact identifiers and wire literals (for example `GET /api/v1/health`, `snake_case` field names, enum values, or `{"status":"ok"}`) may appear as inline tokens, but never as code definitions or schema blocks.
- Machine-readable schemas, type declarations, and generated contract artifacts belong in implementation only; specs describe their semantics in natural language and must remain consistent with them.

## Commits

- Commit messages MUST follow Conventional Commits 1.0.0: a type, optional scope, and a colon-space followed by an English summary; mark breaking changes with `!` before the colon or a `BREAKING CHANGE:` footer. Example: `feat(server): add generated OpenAPI export endpoint`.

## Refactors vs. behavior changes

- **Refactor:** no intended change to observable behavior, outputs, thresholds, or data handling. All affected `REQ-NNN` acceptance criteria and invariants must remain satisfied; existing focused tests must still pass. No spec update is needed unless an observable contract actually changes — if you cannot show that it does not, treat it as a behavior change.
- **Behavior change:** any change to outputs, scoring, cohort rules, evidence format, persistence, data handling, or error behavior. Follow step 2 above: update the owning spec (or root spec for cross-cutting changes) and its tracker, obtain approval before code.
- **Bug fix:** if the code violates an existing `REQ-NNN` in its owning spec and the spec is clear, fix the code and add or tighten the focused test. If the spec itself is ambiguous or wrong, use the behavior-change path instead.

## Docs-only work

- Documentation changes do not alter code or behavior and need no tests by themselves.
- Docs must not contradict the owning spec or `architecture.spec.md`. If a doc reveals a spec gap or contradiction, fix the owning spec through the spec-first path before or alongside the doc update; do not document behavior that the spec does not define.
- Do not add docs or changelog entries for internal implementation details, session narratives, or work logs.
