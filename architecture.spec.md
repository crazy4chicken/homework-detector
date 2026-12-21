# Architecture Specification — Copying Risk in Text and Code Homework

This is the root canonical design for a system that helps authorized reviewers find and inspect suspected copying between text and code homework submissions. Requirements use stable `REQ-NNN` identifiers: IDs are never reused or renumbered; a behavioral change adds a requirement or a new version in the owning specification.

This root document owns cross-cutting requirements only: goal and proof boundary, global flow, privacy and security, reproducibility, project placement, implementation scope, typed component boundaries, public language, and cross-cutting execution governance for delivery from the current scaffold to the final joint demo. Domain requirements are defined in the six subproject specifications indexed below; no requirement is duplicated between this root document and a local specification.

## Document authority and ownership

- Each `REQ-NNN` is normative in exactly one owning document, given by the ownership index below. A subproject's local spec is authoritative for its owned requirements; this root spec is authoritative for cross-cutting requirements that apply to every subproject.
- Before changing code, read the owning local spec and its paired task tracker, then update the owning local spec and tracker before implementing. Change this root spec only for cross-cutting requirements; never copy requirement text between root and local documents.
- Local specs pair with local task trackers (`<dir>/<dir>.spec.md` ↔ `<dir>/<dir>.task.md`). Root requirements pair with [architecture.task.md](architecture.task.md). Task files never override specs; IDs are extended in place, never renumbered or reused.
- Every new requirement ID has one canonical definition and one main checkbox in its owning spec and task pair. Staged-delivery requirements are owned as shown below: REQ-063 by `server/`, REQ-064 by `web/`, REQ-065 by `datasets/`, REQ-066 by `model/`, REQ-067 by `core/`, and REQ-068 by `docs/`. Root-owned REQ-062 governs milestone execution and joint demo acceptance. Other requirements reference these IDs without redefining them.
- [architecture.task.md](architecture.task.md) is both the tracker for root-owned requirements and the primary three-person execution dashboard across milestones; canonical local requirement checkboxes remain in their owning task files and are referenced, not duplicated, by the dashboard.
- Implementation languages, project subdirectories, storage, libraries, models, commands, and other choices not fixed by a requirement remain open. Unresolved tool or technology choices MUST remain explicit owned decision gates before dependent work.

### Ownership index

| Owner | Normative spec | Task tracker | Owned requirements |
| --- | --- | --- | --- |
| `core/` | [core/core.spec.md](core/core.spec.md) | [core/core.task.md](core/core.task.md) | REQ-006–REQ-016, REQ-019–REQ-026, REQ-032, REQ-034–REQ-039, REQ-052, REQ-067 |
| `model/` | [model/model.spec.md](model/model.spec.md) | [model/model.task.md](model/model.task.md) | REQ-017–REQ-018, REQ-029, REQ-033, REQ-041–REQ-045, REQ-054, REQ-066 |
| `datasets/` | [datasets/datasets.spec.md](datasets/datasets.spec.md) | [datasets/datasets.task.md](datasets/datasets.task.md) | REQ-027–REQ-028, REQ-030–REQ-031, REQ-065 |
| `server/` | [server/server.spec.md](server/server.spec.md) | [server/server.task.md](server/server.task.md) | REQ-040, REQ-058, REQ-063 |
| `web/` | [web/web.spec.md](web/web.spec.md) | [web/web.task.md](web/web.task.md) | REQ-056, REQ-059, REQ-064 |
| `docs/` | [docs/docs.spec.md](docs/docs.spec.md) | [docs/docs.task.md](docs/docs.task.md) | REQ-057, REQ-068 |
| root | this document | [architecture.task.md](architecture.task.md) | REQ-001–REQ-005, REQ-046–REQ-051, REQ-053, REQ-055, REQ-060, REQ-061, REQ-062 |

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

The service contract is staged. The scaffold baseline described here is the current state; later promotion and reviewer-UI behavior are governed by their owning local specs and milestone gates.

- **Scaffold baseline (current):** [server/server.spec.md](server/server.spec.md) is normative for the REST standard, routes, payloads, security, and errors, including live-versus-declared operation separation. Exactly two operations (`GET /api/v1/health` and `GET /api/v1/openapi.json`) are live, and the other six are contract-only declarations that are not mounted, served, or presented as available. No promotion occurs at scaffold stage.
- Rust Axum routes and typed DTOs annotated with `utoipa` generate a fresh OpenAPI 3.1 document on each HTTP request to `GET /api/v1/openapi.json` and on CLI stdout only; no OpenAPI document is ever stored, committed, or read from disk, and no hand-maintained OpenAPI JSON/YAML contract exists.
- At scaffold stage, `web/` is only a blank Vite + React + TypeScript page: it contains no API client, makes no requests, and presents no content. Optional, explicitly invoked type generation may consume the server's generated OpenAPI 3.1 stdout only and write ignored `/web/src/generated/` types; no OpenAPI document is stored. The docs API reference is parsed in memory from that same stdout. Details for the scaffold boundary are owned by [web/web.spec.md](web/web.spec.md) (REQ-059) and [docs/docs.spec.md](docs/docs.spec.md) (REQ-057).
- **Later stages (not scaffold behavior):** after milestone M3 and an explicit specification/version promotion, the six declared operations may be promoted to live under `server/server.spec.md` (REQ-063) while both existing live endpoints are retained. Reviewer WebUI functionality is owned by [web/web.spec.md](web/web.spec.md) (REQ-064) and may be implemented only at milestone M5 after the M4 API gate and explicit approval. Passing the scaffold baseline does not claim either later stage is implemented.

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

**REQ-060 — Typed component boundaries.** Component boundaries between subprojects MUST be explicit typed declarations rather than untyped maps or implicit conventions. The shared model boundary MUST define `encode(chunks)` taking ordered chunks of `{chunk_id, text, media_type}` and returning ordered embeddings of `{chunk_id, vector}` with `f32` vector components plus `{artifact_id, artifact_sha256}` provenance, and `score(features)` taking named float feature values and returning a raw float score only—never a calibrated probability (REQ-032). The dataset split exchange boundary MUST define examples of `{example_id, left_id, right_id, label, split, source_group_id}` with `split` in `train`, `calibration`, `test` and `label` from the REQ-027 ontology. Rust subprojects (`core/`, `datasets/`, `server/`) MUST expose their pure Rust domain interfaces as standalone Rust 2024 edition library crate boundaries with no dependencies beyond the Rust standard library; the standard-library-only limit applies to those pure Rust domain interfaces, not to HTTP transport, framework adapters, external integrations, or implementation code, and no additional crate is required to isolate them. Model execution across the Rust–Python boundary MUST be direct and in-process from milestone M2: the Rust side MUST embed CPython through PyO3, load the Python interpreter and model once and reuse them across calls, and exchange typed records in memory only—never through a subprocess, RPC, files, or pipes as the exchange boundary—while local model weight and data files remain permitted. During milestones M0–M1, the `model/` uv project MUST remain independently runnable and debuggable via `uv` without requiring a Rust build, Rust binary, or running Rust service, and that independence MUST NOT introduce an I/O bridge. Only `model/` may implement the Python model boundary, and callers MUST consume these typed boundaries rather than duplicating or bypassing them.
*Acceptance:* the model encode/score, dataset split exchange, and Rust crate APIs declare the named fields and value types; `encode` preserves input order and chunk IDs and carries artifact provenance; `score` emits a raw float with no probability or calibration field; the dataset exchange validates split and label values against the closed sets and keeps `source_group_id` so splits can be formed by independent group (REQ-030); the pure Rust domain-interface boundary crates exist as standalone edition 2024 library crates without third-party dependencies, while HTTP/framework adapters and implementation code may use their owning stacks (for example Axum and utoipa in `server/`) without requiring a new crate; the M0–M1 Python model runs independently via its native uv workflow without a Rust build or service dependency; from M2 the Rust–Python boundary executes in process via PyO3 with a single loaded CPython interpreter and model reused across calls and typed in-memory exchange only (no subprocess, RPC, file, or pipe exchange boundary; local weight and data files allowed).

## 6. Public language

**REQ-061 — Simplified Chinese public surfaces.** All public-facing documentation and user-visible interface text MUST be written in Simplified Chinese, including documentation site content, README files, WebUI user-visible text, and generated API descriptions in the OpenAPI document. Internal specifications, task trackers, agent guides, source code, comments, commands, and wire identifiers (routes, JSON field names, enum values, error codes, and opaque IDs) MUST remain in English; localizing public text MUST NOT translate, rename, or otherwise alter those identifiers or requirement labels.
*Acceptance:* documentation site pages, repository READMEs, generated OpenAPI operation/schema descriptions, and WebUI user-visible strings are in Simplified Chinese; internal specs, task trackers, agent guide, source code, commands, and wire identifiers remain in English; localized public copy preserves routes, JSON field names, enum values, error codes, and other wire identifiers unchanged.

## 7. Execution roles, milestone gates, and joint demo

This section defines cross-cutting governance from the scaffold baseline to the final joint demo. Domain implementation requirements remain owned by local specs; milestone references cite those requirements without restating them.

### Roles

| Role | Person / scope | Delivery responsibilities |
| --- | --- | --- |
| Lead | user; owns `core/`, `server/`, `web/`, integration and demo | Core cross-component pipeline, evidence/coverage, frozen pipeline, and exhaustive reference (`core/`, REQ-067); controlled six-operation promotion (`server/`, REQ-063); later reviewer UI (`web/`, REQ-064) only after M4; Rust-led in-process PyO3 model integration at M2; integration, demo orchestration, and domain usage notes. |
| A | `model/` | Independently debuggable uv Python model at M0–M1 with no Rust build or service dependency; versioned offline shared encoder, scoring/calibration artifacts, trainer, and evaluator (`model/`, REQ-066); model usage notes. |
| B | `datasets/`, locked-test custody, independent evaluation execution and results | Authorized evaluation bundle, locked-test custody, split proof, companion metadata, adjudication and gold spans, strata, and authorized content resolver without giving A test access (`datasets/`, REQ-065); independently executes evaluation on frozen outputs and reports results; coordinates demo evidence with domain owners. |

Documentation (`docs/`, REQ-057 and REQ-068) supports delivery and is not a fourth role; domain owners supply the usage notes that documentation packages, and B coordinates demo evidence. All three roles sign off at M6. The joint demo is a reproducible research demonstration with a functional local review UI, not a production deployment.

### Milestone critical path M0–M6

| Milestone | Gate outcome | Dependencies | Parallel role focus and handoffs |
| --- | --- | --- | --- |
| M0 — Decisions and scope | Record owned decisions and scope before any experiment: SDK/HTTP transport baseline, authorized data and access scope, performance/evaluation protocol, and custody rules. The Rust–Python execution approach is fixed by REQ-060 and supersedes open IPC choices: M0–M1 model work is an independently debuggable uv Python project with no Rust build or service dependency, and M2 uses Rust-led in-process PyO3 embedding with typed in-memory exchange only. Remaining unresolved tool or technology choices are explicit owned decision gates. | None (entry gate). | Lead records contract/transport/SDK and integration scope; A records model artifact, offline encoder, scoring/calibration, and evaluation-protocol inputs without test access; B records authorized data scope, split custody, locked-test rules, and evaluation protocol. Handoff: M0 decision record confirmed by all three before M1. |
| M1 — Text/code exhaustive offline baseline and authorized pilot | Exhaustive offline baseline on text and code over an authorized pilot cohort with validation, exclusions, coverage ledger, and a pinned simple/stub offline encoder; the Python model remains independently runnable and debuggable via uv with no Rust build or service dependency and no IPC bridge. | M0 gate. | Lead builds core exhaustive baseline and coverage/exclusions; A builds the stub/simple offline shared encoder and raw-float score boundary as an independent uv project; B prepares authorized pilot data, adjudication provenance, and hard-negative inputs without exposing locked data. Handoff: offline pilot run uses recorded versions. |
| M2 — Split freeze, versioned handoffs, real offline shared encoder, in-process integration, end-to-end offline replay | Leakage-safe split freeze with split proof and versioned evaluation bundle/custody; real offline shared encoder artifact; Rust-led direct in-process PyO3 embedding of CPython, loaded once and reused, exchanging typed records in memory only with no subprocess, RPC, file, or pipe boundary (local weight and data files allowed); deterministic end-to-end offline replay. | M1 baseline and pilot. | Lead implements core cross-component pipeline, versioned handoffs, the Rust-side PyO3 host, and offline replay; A delivers versioned real offline encoder/scoring artifacts and evaluator consumable in memory; B freezes splits, split proof, companion metadata, adjudication/gold spans, strata, and authorized content resolver without giving A test access. Handoff: replay reproduces pair ordering and evidence offsets with versions matched. |
| M3 — Cohort, evidence and candidate comparison, training and independent calibration, freeze pipeline and thresholds | Cohort-aware baselines, explanations, evidence packaging, exhaustive-versus-candidate comparison with coverage/recall; training on the development split and calibration on the calibration split only (never the locked test); pipeline and threshold policy frozen. | M2 split and replay. | Lead completes core cohort/evidence/candidate comparison and freezes pipeline/thresholds; A trains and fits calibration on allowed splits, delivering versioned scoring/calibration artifacts and evaluator; B holds the locked test, prepares the evaluation bundle, and begins independent evaluation on frozen outputs in parallel from M3 without tuning on the locked test. Handoff: frozen pipeline/threshold record. |
| M4 — Integrated protected API after M3 and explicit spec/version promotion | After M3 and explicit specification/version promotion, the six contract-only server operations become live under [server/server.spec.md](server/server.spec.md) (REQ-063) while both existing live endpoints are retained; protected scope, audit, redaction, privacy, and advisory review workflow are integrated; in-process model execution is retained. | M3 freeze and explicit specification/version promotion approval. | Lead prepares and implements the server promotion and API integration; A supports versioned artifact handoff; B continues independent evaluation on frozen outputs and validates data/provenance/privacy. Handoff: M4 gate evidence and approval to start M5. |
| M5 — Reviewer WebUI after M4 gate, evaluation report, and rehearsal | Only after the M4 API gate and explicit approval, implement the local reviewer WebUI under [web/web.spec.md](web/web.spec.md) (REQ-064) against the live local API; complete the independent evaluation report and rehearse the demo; prepare the docs demo guide and generated reference lifecycle with domain usage notes. | M4 gate and explicit approval; evaluation report and demo-guide inputs. | Lead implements the reviewer UI and integrates docs/demo-guide support; A provides model/calibration report sections and usage notes; B completes the independent evaluation report and coordinates demo evidence. Handoff: M5 gate review. |
| M6 — Repeatable final demo and joint sign-off | Repeatable final demo from documented steps: reproducible research run (offline encoder, in-process PyO3 model execution, frozen versions, deterministic replay, verified evidence/coverage) and functional local review UI, plus docs guide and generated reference; defined outcomes and visible limitations demonstrated; all three roles sign off. The full release gate remains separate and is not weakened. | M0–M5 complete; AE-13 evidence assembled. | Lead runs the repeatable demo and UI/docs integration; A confirms encoder/calibration/evaluation reproducibility and usage notes; B confirms independent evaluation, locked-test custody, demo evidence, privacy, and AE-01–AE-13 mapping. Handoff: joint sign-off record. |

### REQ-062

**REQ-062 — Milestone gates and joint demo acceptance.** Delivery MUST follow the three-person role assignments and the M0–M6 critical path in this document, with concrete parallel tasks by role, dependencies, handoffs, and exit evidence tracked in the root execution dashboard [architecture.task.md](architecture.task.md). Unresolved decisions (including SDK/HTTP transport, authorized data, and performance/evaluation protocol) MUST be resolved and recorded at M0 before dependent experiments; the Rust–Python execution approach in REQ-060 supersedes open IPC choices. Independent evaluation by B on frozen outputs MUST preserve locked-test custody and MUST NOT tune on the locked test. Promotion of the six declared server operations (REQ-063) MUST occur only after M3 and explicit specification/version promotion while retaining both existing live endpoints; WebUI implementation (REQ-064) MUST start only after the M4 API gate and explicit approval. The M6 joint demo MUST be a repeatable reproducible research demonstration with a functional local review UI against the staged local API, not a production deployment, MUST demonstrate the defined outcomes and visible limitations below, and MUST end with all three roles signing off. Passing the demo MUST NOT be presented as satisfying the separate full release gate.
*Acceptance:* the root dashboard tracks concrete parallel tasks for every milestone M0–M6 by role with dependencies, handoffs, exit evidence mapped to AE-01–AE-13 and privacy controls, blockers, and joint sign-off; M0 decisions are recorded before experiments; the M0–M1 Python model runs independently via uv with no Rust build or service dependency and no IPC bridge; M2 demonstrates Rust-led in-process PyO3 embedding loaded once and reused with typed in-memory exchange only (no subprocess, RPC, file, or pipe boundary; local weights/data files allowed); M3 freezes pipeline and thresholds before M4; the six operations are promoted only with explicit specification/version promotion and both existing endpoints remain live; M5 UI starts only after M4 approval; M6 demonstrates the defined outcomes with all limitations visible and three-person sign-off; AE-12 scaffold evidence is retained separately and not reused as AE-13.

### Defined outcomes and limitations for the joint demo (AE-13)

**Defined outcomes:**

1. Reproducible research run: authorized cohort from validation/exclusion and immutable snapshot through versioned normalization/chunking, real offline shared encoder (Qwen/LoRA remain optional experiments only), pair comparison in exhaustive and candidate modes with coverage ledger and candidate recall, cohort context and common-source/permitted-collaboration explanations, calibrated or uncalibrated risk with uncertainty, verified raw-offset evidence, version manifest, and deterministic offline replay.
2. In-process model boundary: Rust-led direct in-process embedding of CPython via PyO3, loaded once and reused across calls, exchanging typed records in memory only with no subprocess, RPC, file, or pipe boundary (local model weight and data files allowed); the Python model remains independently runnable and debuggable via uv without a Rust build or service.
3. Integrated protected API: after M4 promotion, all eight server operations live on loopback under the server contract with both `GET /api/v1/health` and `GET /api/v1/openapi.json` retained, scoped Bearer authorization, audit, redaction, privacy controls, advisory review workflow, and fresh OpenAPI 3.1 generation in memory/stdout with no persisted contract.
4. Functional local reviewer UI: after M5 approval, a same-origin WebUI showing the review queue ordered by calibrated priority within capacity with coverage caveats, pair detail with verified evidence excerpts and raw-offset resolution, alternative explanations, uncertainty/uncalibrated indicators, and recorded human dispositions; no automated consequence path.
5. Independent evaluation: B executes formal evaluation on frozen outputs and the locked test with custody separation, reporting required metrics, uncertainty, subgroup slices, hard-negative false-positive behavior, evidence localization and 100% offset validity, candidate coverage/recall, group overmerge/false-high-risk, ablations, and data/split provenance.
6. Documentation and demo guide: Simplified Chinese public documentation and in-memory generated API reference consistent with the live contract, plus a reproducible demo guide with versions, local steps, outcomes, and limitations.

**Visible limitations:**

- Similarity is not proof of copying, intent, or collusion; outputs are review evidence only and require human disposition; no automated sanction, grade change, or disciplinary record exists.
- Candidate-mode coverage is incomplete and explicit: unevaluated pairs are `not_evaluated` with reasons, recall is a validated estimate or `unknown`, and no "no copying found" claim covers skipped pairs.
- Small cohorts omit unsupported empirical percentiles and display the small-cohort caveat, pooled prior, or uncalibrated ordinal rank.
- Out-of-support languages or modalities show `uncalibrated` ordinal output without a numeric probability.
- Shared-source, starter/template, common-library/boilerplate, cited/licensed, permitted-collaboration, prior-year-reuse, and generated-code hard negatives are not treated as copying positives; no external source is named without registry or equivalent evidence.
- Evidence is actual matched raw content with verified offsets; unevaluated or no-match pairs emit no fabricated evidence.
- Data authorization and provenance limits apply; synthetic examples are supplementary/development-only and never sole effectiveness evidence; no fabricated datasets, approvals, benchmarks, or deadlines.
- The demo is a local reproducible research and reviewer demonstration, not production deployment; no production scale, availability, or security-certification claim is made.
- `Qwen3-Embedding-0.6B` and LoRA remain optional isolated experiments; core outputs function without them.

## 8. Acceptance examples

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
The pipeline passes structural acceptance with a simple encoder. Enabling `Qwen3-Embedding-0.6B` or `Qwen3-Embedding-0.6B + LoRA` adds a versioned experiment configuration only; removing the adapter leaves all core outputs and requirements functioning and traceable. At M0–M1 the Python model runs independently via uv without a Rust build or service, and from M2 its in-process boundary remains valid with the adapter removed.

**AE-12 — Scaffold-stage generated contract, web boundary, and typed boundaries (REQ-058, REQ-059, REQ-060).**
At the scaffold stage (the current baseline, before the M2 integration, M4 promotion, and M5 reviewer UI), with [server/server.spec.md](server/server.spec.md) as the normative REST standard, the server's Rust Axum routes and typed DTOs generate a fresh OpenAPI 3.1 document via `utoipa` in memory for each HTTP request to `GET /api/v1/openapi.json` and as CLI stdout only; the generated document covers all eight operations with exactly two live (health and contract document) and six contract-only async operations not served or presented as available. No OpenAPI document is stored, committed, or read from disk, and no hand-maintained OpenAPI JSON/YAML contract exists. `web/` is only a blank Vite + React + TypeScript page with no API client, no requests, and no content; optional explicit type generation may consume only the server's generated OpenAPI 3.1 stdout into ignored `/web/src/generated/` files, and the docs API reference is parsed in memory from that same stdout. The model `encode`/`score` declarations use the specified fields and types and `score` returns only a raw float; the dataset split exchange uses the specified fields and closed sets; the pure Rust domain-interface boundary crates remain standalone Rust 2024 edition libraries without third-party dependencies as required by REQ-060, while HTTP/framework adapters and implementation code are outside that standard-library-only limit. Scaffold-stage AE-12 evidence is retained separately from final AE-13: passing AE-12 does not claim the M2 in-process PyO3 integration, M4 promotion, or M5 reviewer UI, which are verified under their local requirements and AE-13.

**AE-13 — Final joint demo and milestone acceptance (REQ-062, REQ-063, REQ-064, REQ-065, REQ-066, REQ-067, REQ-068).**
After milestones M0–M5 complete and with three-person sign-off, a repeatable demo run starts from documented steps and recorded M0 decisions and demonstrates the defined outcomes in section 7: the frozen core pipeline (REQ-067) with exhaustive reference, coverage ledger, verified raw-offset evidence, version manifest, and deterministic offline replay; the versioned offline encoder, scoring/calibration artifacts, and evaluator (REQ-066); the authorized evaluation bundle, locked-test custody, zero-leak split proof, companion metadata and adjudication provenance (REQ-065), and B's independent evaluation report on frozen outputs without locked-test tuning; the promoted server (REQ-063) serving all eight operations with both original endpoints retained under scoped authorization, audit, redaction, and privacy; the local reviewer WebUI (REQ-064) working same-origin against it with review queue, pair detail, verified evidence, explanations, coverage caveats, and advisory dispositions; and the docs demo guide and in-memory generated Simplified Chinese reference reflecting the live contract (REQ-068). The demo also demonstrates the in-process model boundary (Rust-led PyO3 embedding of CPython loaded once and reused, typed in-memory exchange only, no subprocess/RPC/files/pipes as boundary, local weights/data files allowed; Python model independently runnable via uv) and makes every visible limitation in section 7 explicit, including non-proof of copying, human-only authority, candidate coverage honesty, small-cohort and uncalibrated behavior, hard-negative explanations, synthetic-only exclusion, data-authorization limits, and the local research/review scope rather than production deployment. `Qwen3-Embedding-0.6B` and LoRA remain optional experiments. AE-12 scaffold evidence is retained separately and is not accepted as AE-13; the full release gate remains separate and is not weakened.

## 9. Release gate

The full release gate below is distinct from the M6 joint demo acceptance (AE-13): the demo does not replace, weaken, or satisfy it.

A release is acceptable only when: all `REQ` requirements are implemented and traceable in outputs; the acceptance examples pass; the evaluation report covers required metrics, hard negatives, subgroup slices, coverage honesty, and ablations; and no workflow can turn a score into an automated sanction. Any limitation—especially candidate-mode missing coverage, small-cohort uncertainty, or uncalibrated domains—must be visible to reviewers rather than hidden behind a single risk label.
