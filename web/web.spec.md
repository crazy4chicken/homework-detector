# Web Specification

Canonical architecture: [architecture.spec.md](../architecture.spec.md) · Task index: [architecture.task.md](../architecture.task.md) · Local tracker: [web.task.md](web.task.md).

This document owns the requirements assigned to the `web/` subproject and preserves their canonical `REQ-NNN` identifiers. External boundaries are referenced by their owning paths.

## Scope

`web/` is a Vite + React + TypeScript scaffold that renders a blank page only. The page has no visible content, controls, actions, data, requests, or client integration. The document language is `zh-CN` and the document title is in Simplified Chinese (REQ-056, REQ-061).

The server-defined contract and an explicit on-demand TypeScript type-generation command are the only contract scope in `web/` (REQ-059). Generated bindings are not imported, no client or live connection is implemented, and normal `dev`, `build`, and `typecheck` do not run generation. Client bindings, live same-origin connection, and any health/contract UI are future pending integration only.

## Responsibilities

- Own `web/` as Vite + React + TypeScript with no Vue (REQ-056).
- Render a blank page only: no visible text, page actions, content, simulated data, requests, or error/status UI.
- Set the document language to `zh-CN` and the document title in Simplified Chinese; keep wire identifiers unchanged and internal documentation in English (REQ-061 in [architecture.spec.md](../architecture.spec.md)).
- Treat [server/server.spec.md](../server/server.spec.md) as normative for the REST standard, routes, payloads, security, and errors. The server generates its OpenAPI 3.1 document on demand from Rust Axum routes and typed DTOs via utoipa and prints it to stdout; no OpenAPI document is persisted.
- Provide explicit on-demand TypeScript contract type generation reading that stdout directly; do not import generated bindings, do not implement client bindings or requests, and do not wire generation into normal `dev`, `build`, or `typecheck` (REQ-059).

## Requirements

### REQ-056 — WebUI stack and subproject

The WebUI MUST live under the repository-root-relative `web/` subproject and MUST be built with Vite, React, and TypeScript. Vue MUST NOT be used in `web/`.

*Acceptance:* `web/` contains the WebUI's Vite configuration and TypeScript React sources; its dependency manifest declares React and Vite; no Vue package, Vue import, or `.vue` source file exists under `web/`.

### REQ-059 — Server-defined contract and explicit on-demand type generation

The HTTP contract MUST be defined by the server subproject (`server/server.spec.md`) and generated on demand as OpenAPI 3.1 from its Rust Axum routes and typed DTOs via utoipa; no OpenAPI document is stored or persisted. The WebUI MUST consume it only through an explicit on-demand TypeScript type-generation command that reads the JSON printed to stdout by `cargo run --quiet --manifest-path ../server/Cargo.toml --bin export-openapi` and writes generated TypeScript contract types without persisting the OpenAPI document. Hand-maintained duplicate contract schemas MUST NOT exist under `web/`. Normal `dev`, `build`, and `typecheck` MUST NOT run generation, and generated bindings MUST NOT be imported. No client implementation, HTTP request, page action, visible page content, or live connection exists in the current scope; client bindings, same-origin live integration, and health/contract inspection UI remain future pending scope.

*Acceptance:* `web/` renders a blank page with no network requests or imported generated bindings; the explicit generation command reads JSON directly from `export-openapi` stdout and never persists an OpenAPI document; normal `dev`, `build`, and `typecheck` never invoke generation; no hand-written duplicate contract schema exists; no client, request, page action, or contract-only invocation is implemented.

### REQ-061 — Simplified Chinese title and document language

Root requirement: [REQ-061 in architecture.spec.md](../architecture.spec.md) and [architecture.task.md](../architecture.task.md).

The blank WebUI document MUST set its language to `zh-CN` and use a document title in Simplified Chinese. Wire identifiers stay unchanged, and internal documentation remains in English. Future visible text, errors, and accessibility surface remain governed by REQ-061 when implemented.

*Local acceptance:* the served HTML sets `lang="zh-CN"` and has a Simplified Chinese `<title>`; no visible text, errors, or controls exist on the blank page; wire identifiers are not translated; `web/web.spec.md` and `web/web.task.md` are English.

## Public API contract

### Server-defined contract

- [server/server.spec.md](../server/server.spec.md) is normative for the REST standard, routes, payloads, security, and errors. All eight operations are generated on demand into the OpenAPI 3.1 document; exactly `GET /api/v1/health` and `GET /api/v1/openapi.json` are live, and the six remaining operations are contract-only and non-live.
- No OpenAPI document is stored or persisted. `web/` does not define, extend, copy, or read a stored contract document.
- The explicit on-demand generation command in `web/` invokes `cargo run --quiet --manifest-path ../server/Cargo.toml --bin export-openapi` and pipes the OpenAPI 3.1 JSON from stdout directly into the local generator, producing ignored generated TypeScript contract types. It is never run automatically by `dev`, `build`, or `typecheck`.
- Generated bindings are not imported. The current WebUI implements no client and makes no HTTP requests.

### Current UI boundary

- The page is blank: no visible content, headings, controls, actions, status/error messages, simulated data, or embedded contract display.
- No contract-only operation is invoked or presented as available.
- Client bindings, same-origin live health/contract calls, error/retry UI, and any presentation of live-versus-declared operations are future pending integration and are not part of the current scaffold.

## Local acceptance details

### REQ-056

- `web/` is a standalone Vite + React + TypeScript project: its dependency manifest declares React and Vite, Vite configuration and TypeScript React sources live under `web/`, and no Vue dependency, Vue import, or `.vue` file exists under `web/`.

### REQ-059

- The only contract work in `web/` is the explicit on-demand generation command reading OpenAPI 3.1 JSON from `cargo run --quiet --manifest-path ../server/Cargo.toml --bin export-openapi` stdout directly, producing ignored TypeScript contract types without persisting OpenAPI.
- Normal `dev`, `build`, and `typecheck` do not run the generator and do not require generated output.
- No generated binding is imported; no client implementation, HTTP request, network transport, IPC, page action, visible content, error/retry UI, or contract-only operation invocation exists.
- The app renders a blank page.

### REQ-061

- The document sets language `zh-CN` and a Simplified Chinese title.
- The blank page renders no visible text, errors, or controls.
- Wire identifiers remain exact; internal docs are English.
