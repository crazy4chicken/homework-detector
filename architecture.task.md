# Architecture Task Tracker

Tracks root-owned implementation of [architecture.spec.md](architecture.spec.md).
Requirements use stable `REQ-NNN` IDs; each is tracked once in the task file of the spec that owns it. Subproject requirements are tracked in the paired local task files indexed below; this root tracker tracks only root-owned requirements.

**Legend:** `[ ]` pending (optional inline `In progress` or `Blocked: <reason>`) · `[x]` verified complete (with short verification evidence)

## Ownership index

| Owner | Normative spec | Task tracker | Owned requirements |
| --- | --- | --- | --- |
| `core/` | [core/core.spec.md](core/core.spec.md) | [core/core.task.md](core/core.task.md) | REQ-006–REQ-016, REQ-019–REQ-026, REQ-032, REQ-034–REQ-039, REQ-052 |
| `model/` | [model/model.spec.md](model/model.spec.md) | [model/model.task.md](model/model.task.md) | REQ-017–REQ-018, REQ-029, REQ-033, REQ-041–REQ-045, REQ-054 |
| `datasets/` | [datasets/datasets.spec.md](datasets/datasets.spec.md) | [datasets/datasets.task.md](datasets/datasets.task.md) | REQ-027–REQ-028, REQ-030–REQ-031 |
| `server/` | [server/server.spec.md](server/server.spec.md) | [server/server.task.md](server/server.task.md) | REQ-040, REQ-058 |
| `web/` | [web/web.spec.md](web/web.spec.md) | [web/web.task.md](web/web.task.md) | REQ-056, REQ-059 |
| `docs/` | [docs/docs.spec.md](docs/docs.spec.md) | [docs/docs.task.md](docs/docs.task.md) | REQ-057 |
| root | [architecture.spec.md](architecture.spec.md) | this file | REQ-001–REQ-005, REQ-046–REQ-051, REQ-053, REQ-055, REQ-060, REQ-061 |

Cross-cutting web boundary: `web/` is only a blank Vite + React + TypeScript page with no API client, requests, or content; optional explicit type generation may consume only the server's generated OpenAPI 3.1 stdout into ignored `/web/src/generated/` files. No OpenAPI document is stored.

## 1. Goal and proof boundary

- [ ] **REQ-001 — Objective.** Exhaustively rank unordered submission pairs for review using content evidence, cohort context, and calibrated risk; emit pair-level records with localized evidence and never label anyone as proven misconduct.
- [ ] **REQ-002 — Human authority.** Ensure scores/bands/groups/metadata never imply proof of cheating, intent, or collusion; require explicit human disposition before any consequence-bearing decision.
- [ ] **REQ-003 — Separate output concepts.** Keep raw similarity, matched-span evidence, cohort-relative anomaly, alternative explanations, and calibrated risk distinguishable in outputs/interfaces; mark which are observations, peer-relative, or estimates with uncertainty.
- [ ] **REQ-004 — Scope and non-goals.** Limit documentation and outputs to content comparison, authorized cross-cohort comparison, and reviewer prioritization; make no claims about intent, open-web plagiarism, authorship, grading, or discipline.
- [ ] **REQ-005 — Success measures.** Evaluate held-out recovery, evidence accuracy, calibration, coverage honesty, subgroup error, and reviewer utility per the evaluation requirements owned by `model/` (REQ-041–REQ-045) with coverage/limitations; use no review-count quota.

## 2. Privacy, security, and responsible use

- [ ] **REQ-046 — Data minimization and pseudonymization.** Collect only content/metadata needed for comparison and review; use opaque submission IDs and pseudonymous author keys; keep identity mapping separate and access-restricted; never infer protected attributes or use demographics; enforce cohort and comparison scope on every query and refuse/log unauthorized cross-cohort queries.
- [ ] **REQ-047 — Access control and sensitive derived data.** Enforce role-based access, encryption in transit and at rest, and access audits; protect embeddings, indexes, chunk maps, similarity graphs, calibration artifacts, and reviewer notes as source-content-sensitive; delete or invalidate all derived artifacts/caches/indexes on withdrawal per retention policy and log it.
- [ ] **REQ-048 — No external leakage.** Never send content, excerpts, offsets, embeddings, or derived features to third-party services or logs/telemetry without explicit authorization; redact content in error messages; keep default encoder offline; record any approved external processing in manifest and policy and audit it.
- [ ] **REQ-049 — Oversight, bias monitoring, and retention.** Keep outcomes advisory; allow reviewers to inspect explanations and record corrections; provide appeal/correction path; apply retention/deletion schedules to raw and derived data; monitor error rates and review outcomes by modality, language, cohort size, group size (no protected attributes) and review disparities; have no automated sanction path.

## 3. Reproducibility, change control, and project placement

- [ ] **REQ-050 — Version manifest.** Record input snapshot hashes, code/pipeline version, encoder weights/tokenizer revision (or stub ID), normalization/chunking versions, candidate index/parameters, calibration/threshold versions, configuration, seeds, and runtime environment; trace every score/evidence span to all version fields; fail validation on missing required version.
- [ ] **REQ-051 — Deterministic outputs.** Reproduce the same pair set, ranking, scores within documented tolerance, and evidence offsets from the same snapshot/config/versions; use deterministic/seeded tie-breaking and sampling; document bounds and record version for nondeterministic retrieval indexes.
- [x] **REQ-053 — Project placement.** Keep every project and component (including documentation sites) in its own dedicated subdirectory below the repository root; place no application/library logic, scripts, tests, project manifests, lockfiles, project config, site content, or build output directly in the root; keep project-specific files in their owning subtree while repo-wide governance and metadata remain at the root. Verified: root placement audit confirms six dedicated subproject roots (`core/`, `model/`, `datasets/`, `server/`, `web/`, `docs/`) with project files confined to their owning subtrees and only governance metadata at root.
- [x] **REQ-055 — Rust implementation scope.** Use Rust for all remaining non-UI/non-documentation implementation, including the `core/` main detection engine (orchestration, cohort analysis, evidence), `datasets/` dataset preparation, `server/` backend, and other application tooling. Verified: placement audit confirms non-UI/non-doc/non-model implementation resolves to Rust crates under `core/`, `datasets/`, and `server/`.

## 4. Typed component boundaries

- [ ] **REQ-060 — Typed component boundaries.** Declare typed cross-subproject boundaries: model `encode(chunks)`/`score(features)` (ordered chunk IDs, f32 vectors, artifact provenance; raw float score only, no calibrated probability) and dataset split exchange `{example_id,left_id,right_id,label,split,source_group_id}` with `split` in `train`/`calibration`/`test`; expose `core/`, `datasets/`, `server/` as standalone Rust 2024 edition library crates with no dependencies beyond the standard library. In progress — typed-only interfaces verified (`cargo build` server bins, `cargo check core/datasets --lib`, `uv run --locked` public imports passed); full behavior and crate acceptance still pending.

## 5. Public language

- [x] **REQ-061 — Simplified Chinese public surfaces.** Write all public-facing documentation and user-visible text in Simplified Chinese: documentation site content, README files, WebUI user-visible text, and generated OpenAPI descriptions; keep internal specs, task trackers, agent guide, source code, comments, commands, and wire identifiers (routes, JSON field names, enum values, error codes, opaque IDs) in English without translating or renaming them. Verified: Chinese `model/` README, `zh-CN` title on the blank WebUI, Chinese VitePress Public API reference (accessibility verified in browser), and Chinese OpenAPI operation titles/summaries/descriptions from `export-openapi`; internal specs, trackers, guide, code, commands, and wire identifiers remain English.
