# Web Task Tracker

Tracks implementation of [web.spec.md](web.spec.md), derived from [architecture.spec.md](../architecture.spec.md) and [architecture.task.md](../architecture.task.md).

**Legend:** `[ ]` pending (optional inline `In progress` or `Blocked: <reason>`) · `[x]` verified complete (with short verification evidence)

## 12. Reproducibility and change control

- [x] **REQ-056 — WebUI stack.** Build `web/` as a Vite + React + TypeScript WebUI scaffold rendering a blank page only; do not use Vue.
  - Verification: `pnpm build` (tsc + Vite) passed; browser rendered an empty React root.
  - [x] **Linked local subtask for root [REQ-061](../architecture.spec.md) — Simplified Chinese title and document language.** Blank page sets document language `zh-CN` and uses a Simplified Chinese title; wire identifiers stay unchanged and internal docs remain English.
    - Verification: browser confirmed `lang="zh-CN"`, title `作业检测器`, and empty React root.

## 13. Service contract and component boundaries

- [x] **REQ-059 — Server-defined contract and explicit on-demand type generation.** Keep `web/` on the server-generated OpenAPI 3.1 contract read from `cargo run --quiet --manifest-path ../server/Cargo.toml --bin export-openapi` stdout with no persisted OpenAPI document, exposed only through an explicit on-demand TypeScript type-generation command; normal dev/build/typecheck do not run generation, generated bindings are not imported, and no client, requests, page actions/content, or live integration are implemented.
  - Verification: explicit `pnpm generate` types-only passed; `pnpm build` (tsc + Vite) passed; browser showed empty React root and zero API requests.
