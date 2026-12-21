# Documentation Task Tracker

Tracks implementation of [docs.spec.md](docs.spec.md), derived from [architecture.spec.md](../architecture.spec.md) and [architecture.task.md](../architecture.task.md).

**Legend:** `[ ]` pending (optional inline `In progress` or `Blocked: <reason>`) · `[x]` verified complete (with short verification evidence)

## Documentation site subproject

- [ ] **REQ-057 — Documentation stack.** Build `docs/` as a standalone VitePress site; Vue internal to `docs/` is allowed. Paths are relative to the repository root and each stack is a dedicated subproject; do not prescribe IPC, packages beyond the chosen stack, versions, or unrelated technology, while retaining freedom on unspecified choices. In progress — VitePress build, browser Chinese/navigation/accessibility, and generated 2 live/6 declared/64 schemas checks passed; built-output governance exclusion and API failure-path checks remain.

### Local acceptance checklist (REQ-057)

- [x] Create standalone VitePress project under `docs/` with its own manifest and configuration, no project payload at the repository root, and Vue limited to `docs/`. (VitePress build passed for the standalone `docs/` site.)
- [x] Implement static homepage `/` covering product purpose, Simplified Chinese proof boundary (`相似度不能证明抄袭`), human authority, and links into the site. (Browser Chinese check passed.)
- [x] Implement top navigation/sidebar in Simplified Chinese (`首页`, `概览`, `核心概念`, `责任使用与限制`, `公开 API 参考`) covering overview/concepts and the Public API reference, consistent with the canonical specification and without out-of-scope claims. (Browser Chinese navigation check passed.)
- [ ] Generate the Public API reference in memory from the server's `export-openapi` command stdout during docs build/dev, as described in [server specification](../server/server.spec.md); persist no JSON/YAML contract file; remove any hand-maintained duplicate contract and any link to the discarded draft; fail the build if the command fails or stdout is invalid. In progress — in-memory generation verified (2 live, 6 declared, 64 schemas) and no persisted contract JSON/YAML in the site tree; failure-on-invalid-stdout path not reported as verified.
- [x] Present all eight operations with the two `实时（live）` operations (`GET /api/v1/health`, `GET /api/v1/openapi.json`) separated from the six `仅契约声明（contract-only）` async operations; never present contract-only operations as available or invokable. (Generated reference verified 2 live, 6 declared, 64 schemas; browser `/api/` check passed.)
- [ ] Exclude repository governance files (`AGENTS.md`, `architecture.spec.md`, `architecture.task.md`, `.gitignore`), local tool metadata (`.omp/`, `.orca/`), and local spec/task files (`*.spec.md`, `*.task.md`) from VitePress source discovery and built output. Pending — VitePress config declares source exclusions; built-output exclusion audit not reported.
- [ ] Verify the standalone build, homepage/navigation content, in-memory generated API reference boundary, no persisted OpenAPI JSON/YAML contract file, and built-output exclusions; mark complete only with verification evidence. In progress — VitePress build, browser Chinese/navigation/accessibility, and generated 2 live/6 declared/64 schemas checks passed; built-output governance exclusion and API failure-path verification remain.

## Root language requirement (REQ-061)

REQ-061 top-level requirement and status are owned at the repository root: see [architecture.spec.md](../architecture.spec.md) and [architecture.task.md](../architecture.task.md). The section below tracks only `docs/`-local subtasks supporting it and does not duplicate the top-level REQ entry.

### Local subtasks supporting REQ-061

- [x] Write all public site pages, navigation, labels, headings, callouts, badges, and API reference prose in Simplified Chinese. (Browser Chinese check passed for public pages, navigation, and `/api/`.)
- [x] Preserve technical identifiers verbatim: HTTP methods and paths, operationIds, parameter/schema/field names, enum and availability values (`live`, `contract-only`), header names, JSON payload examples, commands (`export-openapi`), file names, and REQ IDs. (Browser `/api/` check passed; generated reference verified 2 live, 6 declared, 64 schemas with identifiers preserved.)
- [x] Replace required literal English public wording with Simplified Chinese: homepage proof boundary `相似度不能证明抄袭`; navigation labels `首页`, `概览`, `核心概念`, `责任使用与限制`, `公开 API 参考`; availability labels `实时（live）` and `仅契约声明（contract-only）` / 非实时. (Browser Chinese and navigation checks passed.)
- [x] Keep internal docs (`docs.spec.md`, `docs.task.md`), code comments, and non-public engineering material in English. (Internal docs remain English.)
- [x] Verify every public route, navigation item, label, and API reference description is Simplified Chinese with technical identifiers preserved and no required literal English UI wording remains; mark complete only with verification evidence. (Browser Chinese, `/api/`, navigation, and accessibility checks passed.)
