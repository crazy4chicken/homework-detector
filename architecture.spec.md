# Architecture Specification — Copying Risk in Text and Code Homework

This is the root canonical design for a system that helps authorized reviewers find and inspect suspected copying between text and code homework submissions. Requirements use stable `REQ-NNN` identifiers: IDs are never reused or renumbered; a behavioral change adds a requirement or a new version in the owning specification.

This root document owns cross-cutting requirements only: goal and proof boundary, global flow, privacy and security, reproducibility, project placement, implementation scope, typed component boundaries, and public language. Domain requirements are defined in the six subproject specifications indexed below; no requirement is duplicated between this root document and a local specification.

## Document authority and ownership

- Each `REQ-NNN` is normative in exactly one owning document, given by the ownership index below. A subproject's local spec is authoritative for its owned requirements; this root spec is authoritative for cross-cutting requirements that apply to every subproject.
- Before changing code, read the owning local spec and its paired task tracker, then update the owning local spec and tracker before implementing. Change this root spec only for cross-cutting requirements; never copy requirement text between root and local documents.
- Local specs pair with local task trackers (`<dir>/<dir>.spec.md` ↔ `<dir>/<dir>.task.md`). Root requirements pair with [architecture.task.md](architecture.task.md). Task files never override specs; IDs are extended in place, never renumbered or reused.
- Implementation languages, project subdirectories, storage, libraries, models, commands, and other choices not fixed by a requirement remain open.

### Ownership index

| Owner | Normative spec | Task tracker | Owned requirements |
| --- | --- | --- | --- |
| `core/` | [core/core.spec.md](core/core.spec.md) | [core/core.task.md](core/core.task.md) | REQ-006–REQ-016, REQ-019–REQ-026, REQ-032, REQ-034–REQ-039, REQ-052 |
| `model/` | [model/model.spec.md](model/model.spec.md) | [model/model.task.md](model/model.task.md) | REQ-017–REQ-018, REQ-029, REQ-033, REQ-041–REQ-045, REQ-054 |
| `datasets/` | [datasets/datasets.spec.md](datasets/datasets.spec.md) | [datasets/datasets.task.md](datasets/datasets.task.md) | REQ-027–REQ-028, REQ-030–REQ-031 |
| `server/` | [server/server.spec.md](server/server.spec.md) | [server/server.task.md](server/server.task.md) | REQ-040, REQ-058 |
| `web/` | [web/web.spec.md](web/web.spec.md) | [web/web.task.md](web/web.task.md) | REQ-056, REQ-059 |
| `docs/` | [docs/docs.spec.md](docs/docs.spec.md) | [docs/docs.task.md](docs/docs.task.md) | REQ-057 |
| root | this document | [architecture.task.md](architecture.task.md) | REQ-001–REQ-005, REQ-046–REQ-051, REQ-053, REQ-055, REQ-060, REQ-061 |

## 1. Goal and proof boundary

**Goal.** Given an authorized cohort of submissions, identify unordered submission pairs whose shared content is unusual enough to merit human review, and provide localized evidence on both sides. A shared encoder puts text and code chunks into one comparison space; cohort context separates genuinely distinctive matches from material that is common across the assignment.

**Proof boundary.** Similarity is not proof of copying, intent, authorship, or collusion. High similarity can come from starter code, templates, libraries, citations, permitted collaboration, shared notes, or independently produced boilerplate. The system produces *review priorities and evidence*, not findings of misconduct. A human reviewer decides whether evidence is explained by an allowed source or requires action. No automated sanction, grade change, or disciplinary record may be produced.

**REQ-001 — Objective.** The system MUST evaluate unordered pairs of submissions within the declared scope and MUST rank them for review using content evidence, cohort context, and calibrated risk.
*Acceptance:* an exhaustive run over a valid cohort emits pair-level review records with localized evidence; no record is labeled as proven misconduct.

**REQ-002 — Human authority.** Similarity, risk bands, group membership, and metadata MUST NOT be represented as proof of cheating, intent, or collusion. Any consequence-bearing decision MUST require an explicit human disposition.
*Acceptance:* no workflow path imposes a penalty from a score; high-priority records are routed to review and can be closed as explained or inconclusive.

**REQ-003 — Separate output concepts.** Raw similarity, matched-span evidence, cohort-relative anomaly, alternative explanations (including common source), and calibrated risk MUST remain distinguishable in outputs and interfaces.
*Acceptance:* a consumer can tell which values are direct observations, which are peer-relative, and which are model estimates with uncertainty.

**REQ-004 — Scope and non-goals.** In scope: content comparison of text, code, or mixed submissions in an authorized cohort; optional explicitly authorized cross-cohort comparison; reviewer prioritization. Out of scope: proving intent, open-web plagiarism search, authorship attribution, grading, and autonomous discipline.
*Acceptance:* documentation and outputs do not claim out-of-scope determinations.

**REQ-005 — Success measures.** Success MUST be judged on held-out recovery, evidence accuracy, calibration, coverage honesty, subgroup error, and reviewer utility—not on the number of flagged submissions.
*Acceptance:* evaluation reports the evaluation metrics and ablations owned by `model/` (REQ-041–REQ-045) with coverage and limitations; no review-count quota is an acceptance target.

## 2. System overview and global flow

```text
Run manifest + raw submissions
  -> validation / exclusion ledger
  -> immutable content snapshot
  -> versioned normalization views + chunks with raw-span provenance
  -> shared encoder (one vector space for text and code)
  -> pair engine: exhaustive or candidate generation + coverage ledger
  -> cohort baseline + common-source diagnosis
  -> calibrated risk + explanation flags
  -> evidence packager + reviewer queue -> human dispositions
```

Core invariants:

- The **submission pair** is the unit of comparison; the **raw span pair** is the unit of evidence.
- Raw content is immutable. Every displayed excerpt resolves to exact raw offsets; normalization never becomes the evidence of record.
- Comparison is symmetric: swapping submission order must not change the pair identity, score, ranking, or evidence, except for side labels.
- Coverage is explicit: a pair that was not evaluated is never reported as low risk.
- Risk is contextual and calibrated: raw similarity is reported separately, and common-source explanations are evaluated before copying risk.

### Global service contract flow

- [server/server.spec.md](server/server.spec.md) is normative for the REST standard, routes, payloads, security, and errors, including live-versus-declared operation separation (all eight operations: two live, six contract-only).
- Rust Axum routes and typed DTOs annotated with `utoipa` generate a fresh OpenAPI 3.1 document on each HTTP request to `GET /api/v1/openapi.json` and on CLI stdout only; no OpenAPI document is ever stored, committed, or read from disk, and no hand-maintained OpenAPI JSON/YAML contract exists.
- The `web/` subproject is only a blank Vite + React + TypeScript page: it contains no API client, makes no requests, and presents no content. Optional, explicitly invoked type generation may consume the server's generated OpenAPI 3.1 stdout only and write ignored `/web/src/generated/` types; no OpenAPI document is stored. The docs API reference is parsed in memory from that same stdout. Details are owned by [web/web.spec.md](web/web.spec.md) (REQ-059) and [docs/docs.spec.md](docs/docs.spec.md) (REQ-057).

## 3. Privacy, security, and responsible use

**REQ-046 — Data minimization and pseudonymization.** Collect only content and metadata required for comparison and review. Use opaque submission IDs and pseudonymous author keys; keep any identity mapping separate and access-restricted. Do not infer protected attributes or use demographics. Enforce the declared cohort and comparison scope on every query.
*Acceptance:* a standard reviewer sees pseudonymous identifiers only; an unauthorized cross-cohort query is refused and logged.

**REQ-047 — Access control and sensitive derived data.** Role-based access, encryption in transit and at rest, and access audits are required. Embeddings, retrieval indexes, chunk maps, similarity graphs, calibration artifacts, and reviewer notes are as sensitive as source content and inherit access and retention controls. Deleting or withdrawing a submission MUST remove or invalidate its derived artifacts, or mark them unrecoverable, according to retention policy, including caches and indexes.
*Acceptance:* unauthorized access is denied; a deletion test confirms raw content and referenced derived data are removed or invalidated and recorded.

**REQ-048 — No external leakage.** Submission content, excerpts, offsets, embeddings, and derived features MUST NOT be sent to third-party services or written to logs/telemetry without explicit authorization. Error messages MUST redact content. The default encoder operates offline; any approved external processing is recorded in the manifest and policy.
*Acceptance:* logs and network configuration show no content egress by default; an authorized external configuration is explicitly policy-gated and audited.

**REQ-049 — Oversight, bias monitoring, and retention.** Outcomes are advisory. Reviewers must be able to inspect alternative explanations and record corrections; an appeal/correction path must exist. Retention and deletion schedules apply to raw and derived data. Error rates and review outcomes MUST be monitored by modality, language, cohort size, and group size (without protected attributes), and disparities must be reviewed before continued use.
*Acceptance:* documentation defines retention and appeal handling; bias/error monitoring reports slices; no automated sanction path exists.

## 4. Reproducibility, change control, and project placement

**REQ-050 — Version manifest.** Every run MUST record: input snapshot content hashes, code/pipeline version, encoder weights and tokenizer revision (or stub ID), normalization and chunking versions, candidate index and parameters, calibration and threshold versions, configuration, random seeds, and runtime environment summary.
*Acceptance:* any emitted score or evidence span traces to all version fields; a missing required version fails run validation.

**REQ-051 — Deterministic outputs.** Given the same input snapshot, configuration, and pipeline versions, the run MUST reproduce the same pair set, ranking, scores within a documented tolerance, and evidence offsets. Tie-breaking and sampling MUST be deterministic/seeded. If a retrieval index is nondeterministic, its bounds must be documented and its version recorded.
*Acceptance:* a replay test reproduces pair ordering and evidence spans exactly and scores within tolerance; tie order is stable.

**REQ-053 — Dedicated project subdirectories.** Every project or component, including documentation sites, MUST have its own dedicated subdirectory below the repository root. Application or library logic, scripts, tests, project manifests, lockfiles, project configuration, site content, and build output MUST NOT sit directly in the root. Project-specific files MUST remain in the subtree that owns them. Repository governance and repo-wide metadata (existing `AGENTS.md`, `architecture.spec.md`, `architecture.task.md`, `.gitignore`) and local tool metadata (`.orca/`) are allowed at the root, but MUST NOT contain project payload. Subdirectory names fixed by REQ-054 through REQ-057 are required for those projects; all other projects choose their own names under this requirement.
*Acceptance:* a root audit finds only the allowed governance, metadata, and tool-metadata entries beside subdirectories; every project artifact (logic, scripts, tests, manifests, lockfiles, configuration, site content, build output) resolves inside its owning project's dedicated subdirectory; allowed root metadata locations contain no project payload.

**REQ-055 — Rust implementation subprojects.** All implementation that is neither model work (REQ-054), WebUI (REQ-056), nor documentation (REQ-057) MUST be Rust and MUST live in dedicated repository-root-relative subprojects: `core/` for the main detection engine (orchestration, cohort analysis, evidence), `datasets/` for dataset preparation, `server/` for the backend, and other dedicated subprojects for remaining application tooling.
*Acceptance:* a path audit shows non-UI, non-doc, non-model implementation sources are Rust; orchestration, cohort analysis, and evidence logic resolve under `core/`; dataset preparation resolves under `datasets/`; backend logic resolves under `server/`; no remaining application tooling is implemented in another language or outside a dedicated subproject.

## 5. Typed component boundaries

**REQ-060 — Typed component boundaries.** Component boundaries between subprojects MUST be explicit typed declarations rather than untyped maps or implicit conventions. The shared model boundary MUST define `encode(chunks)` taking ordered chunks of `{chunk_id, text, media_type}` and returning ordered embeddings of `{chunk_id, vector}` with `f32` vector components plus `{artifact_id, artifact_sha256}` provenance, and `score(features)` taking named float feature values and returning a raw float score only—never a calibrated probability (REQ-032). The dataset split exchange boundary MUST define examples of `{example_id, left_id, right_id, label, split, source_group_id}` with `split` in `train`, `calibration`, `test` and `label` from the REQ-027 ontology. Rust subprojects (`core/`, `datasets/`, `server/`) MUST expose their boundaries as standalone Rust 2024 edition library crates with no dependencies beyond the Rust standard library; only `model/` may implement the Python model boundary, and callers MUST consume these typed boundaries rather than duplicating or bypassing them.
*Acceptance:* the model encode/score, dataset split exchange, and Rust crate APIs declare the named fields and value types; `encode` preserves input order and chunk IDs and carries artifact provenance; `score` emits a raw float with no probability or calibration field; the dataset exchange validates split and label values against the closed sets and keeps `source_group_id` so splits can be formed by independent group (REQ-030); the Rust boundary crates exist as standalone edition 2024 library crates without third-party dependencies.

## 6. Public language

**REQ-061 — Simplified Chinese public surfaces.** All public-facing documentation and user-visible interface text MUST be written in Simplified Chinese, including documentation site content, README files, WebUI user-visible text, and generated API descriptions in the OpenAPI document. Internal specifications, task trackers, agent guides, source code, comments, commands, and wire identifiers (routes, JSON field names, enum values, error codes, and opaque IDs) MUST remain in English; localizing public text MUST NOT translate, rename, or otherwise alter those identifiers or requirement labels.
*Acceptance:* documentation site pages, repository READMEs, generated OpenAPI operation/schema descriptions, and WebUI user-visible strings are in Simplified Chinese; internal specs, task trackers, agent guide, source code, commands, and wire identifiers remain in English; localized public copy preserves routes, JSON field names, enum values, error codes, and other wire identifiers unchanged.

## 7. Acceptance examples

These examples are end-to-end checks of the requirements above and of the requirements owned by local specs.

**AE-01 — Unordered pair and symmetry (REQ-011, REQ-037).**
Given submissions `S1` and `S2` with identical text, exhaustive mode emits exactly one pair for `{S1, S2}`. Reversing their order in the manifest yields the same pair ID, score, and rank; only the left/right evidence labels swap. No self-pair or duplicate reverse record exists.

**AE-02 — Partial copy in long submissions (REQ-012, REQ-014, REQ-020, REQ-038).**
Two long submissions share one 250-word paragraph while differing elsewhere. Candidate mode nominates the pair through chunk-level signals despite low whole-document similarity. The pair record shows raw offsets for the paragraph in both files, line/column fields resolve, and top evidence covers the copied passage.

**AE-03 — Missing coverage is explicit (REQ-013, REQ-015, REQ-016, REQ-045).**
A candidate run with a budget evaluates 60% of eligible pairs. The coverage ledger accounts for the remaining 40% as `not_evaluated` with reasons, labels the run incomplete, and supplies a recall estimate or `unknown`. An audit against exhaustive truth reports candidate recall and blind spots; no "no copying found" claim covers skipped pairs. In contrast, an exhaustive run reconciles `evaluated + skipped = eligible`.

**AE-04 — Shared starter template (REQ-022, REQ-023, REQ-026, REQ-033).**
Most pairs in a cohort share the provided starter file. The system flags the common-source/template pattern, shows starter spans, uses a non-contaminated fallback baseline, and does not assign mass high risk. A pair with an additional unique copied function can still rank high for that excess evidence with an explanation summary.

**AE-05 — Large group is navigational only (REQ-025, REQ-026, REQ-040).**
A dense component of 12 submissions shares repeated snippets. The group view lists only evaluated edges and their evidence, triggers common-source diagnosis, and does not infer unobserved pairs or label the component a ring. Reviewers see the shared-span summary and can mark edges as explained or needing attention.

**AE-06 — Small cohort honesty (REQ-024, REQ-034).**
A cohort with 4 submissions (6 pairs) falls below the configured minimum independent peer pairs. The output omits empirical percentiles, states the small-cohort caveat, and uses a versioned pooled prior or reports an uncalibrated ordinal rank with widened/undefined uncertainty.

**AE-07 — Hard negatives and calibration (REQ-027, REQ-028, REQ-033).**
Shared library code and permitted group collaboration produce high raw similarity but are labeled `shared_source_negative` and `permitted_collaboration_negative`. Calibration evaluates them separately, reports false-positive behavior on each class, and does not emit a copying-positive risk band when evidence is fully explained.

**AE-08 — Out-of-support input (REQ-034).**
For a language or modality absent from calibration support, the pair shows raw similarity and an ordinal score marked `uncalibrated`; no numeric probability is displayed.

**AE-09 — Validation failure isolation (REQ-007, REQ-008, REQ-015, REQ-038).**
One file is binary/unreadable and another exceeds the size limit. The run completes, both are listed in the exclusion ledger with reasons, affected pairs are partial or not evaluated, and no evidence span points into a truncated or non-existent byte range.

**AE-10 — Privacy, evidence, and replay (REQ-046, REQ-047, REQ-048, REQ-051).**
An unauthorized user cannot open pair evidence. Every displayed excerpt hash-verifies against immutable raw bytes. Deleting a submission removes or invalidates its embeddings/index entries and is logged. Re-running the same manifest reproduces pair ordering and evidence offsets without content egress to external services.

**AE-11 — Experiment independence (REQ-018, REQ-044).**
The pipeline passes structural acceptance with a simple encoder. Enabling `Qwen3-Embedding-0.6B` or `Qwen3-Embedding-0.6B + LoRA` adds a versioned experiment configuration only; removing the adapter leaves all core outputs and requirements functioning and traceable.

**AE-12 — Generated contract, web boundary, and typed boundaries (REQ-058, REQ-059, REQ-060).**
With [server/server.spec.md](server/server.spec.md) as the normative REST standard, the server's Rust Axum routes and typed DTOs generate a fresh OpenAPI 3.1 document via `utoipa` in memory for each HTTP request to `GET /api/v1/openapi.json` and as CLI stdout only; the generated document covers all eight operations with exactly two live (health and contract document) and six contract-only async operations not served or presented as available. No OpenAPI document is stored, committed, or read from disk, and no hand-maintained OpenAPI JSON/YAML contract exists. `web/` is only a blank Vite + React + TypeScript page with no API client, no requests, and no content; optional explicit type generation may consume only the server's generated OpenAPI 3.1 stdout into ignored `/web/src/generated/` files, and the docs API reference is parsed in memory from that same stdout. The model `encode`/`score` and dataset split exchange declarations use the specified fields and types, `score` returns only a raw float, and the Rust boundary crates remain standalone Rust 2024 edition libraries as required by REQ-060.

## 8. Release gate

A release is acceptable only when: all `REQ` requirements are implemented and traceable in outputs; the acceptance examples pass; the evaluation report covers required metrics, hard negatives, subgroup slices, coverage honesty, and ablations; and no workflow can turn a score into an automated sanction. Any limitation—especially candidate-mode missing coverage, small-cohort uncertainty, or uncalibrated domains—must be visible to reviewers rather than hidden behind a single risk label.
