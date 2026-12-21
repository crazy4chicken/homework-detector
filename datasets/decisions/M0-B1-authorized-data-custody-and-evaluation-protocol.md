# M0-B1 Decision Record — Authorized Data Scope, Locked-Test Custody, and Independent Evaluation Protocol

**Status: STALE DRAFT PROTOCOL — NEEDS REVISION AGAINST REMOTE SPEC 5c454f6; ONLY OD-04 IS APPROVED; ALL OTHER DECISIONS PENDING.** The draft below was written before remote commit 5c454f6 (pulled 2026-12-21). It does **not** yet reflect the updated requirements for the authorized standalone UTF-8 data-package schema and independent validation, approved-retention-expiry intake denial and demo purge, the leakage-graph 70/15/15 group split with calibration fit/check partition and strict failure rules, the hardened offline resolver (path safety/UTF-8/revocation), or the M1 independent-acceptance and blinded-evaluation timing. Where this draft differs from [datasets.spec.md](../datasets.spec.md), the spec wins; do not use this stale draft for approval or implementation decisions until revised. On 2026-12-21 the Lead/user approved OD-04 for a pure synthetic development-only fixture and selected option 1 to expand it ([m1-synthetic-v2](../fixtures/m1-synthetic-v2/README.md)); that approval does not authorize acquisition of real data, does not count synthetic fixtures as a real M1 pilot/exit, and does not authorize any effectiveness experiment. This record as a whole is not approved.

Prepared by: Role B (`datasets/`), 2026-12-21.

This is B's written M0 decision input required by [architecture.task.md](../../architecture.task.md) `M0-B1` and [datasets.task.md](../datasets.task.md) `M0.1`. It records B-owned proposals and the decisions other roles must still make. The canonical requirements remain owned by [architecture.spec.md](../../architecture.spec.md) and [datasets.spec.md](../datasets.spec.md); if this draft conflicts with a spec, the spec wins and this draft must be corrected.

**Decision status legend**

- **Fixed** — already mandated by a requirement; this record only records how B will comply and cannot waive it.
- **Proposed** — B's recommendation, awaiting approval by the named decision owner.
- **Open** — not yet decided; no dependent work may assume a value.
- **Approved** — a decision owner's recorded decision; only the named scope is approved.

## 1. Authorized data scope and access rules

**Fixed.** Pilot and evaluation data are acquired only under a recorded `IngestionAuthorization` within its assignment, cohort, cross-cohort, policy-version, and authorizer/date scope. Unauthorized or out-of-scope requests are refused with typed reason codes and never return raw content. No datasets, approvals, deadlines, or benchmarks may be invented.

**Approved (OD-04, 2026-12-21).** Until the M0.2 authorization ledger contains a real record for a source, the set of authorized real data is **empty**. The Lead/user approved OD-04 permitting B to create a pure synthetic development-only fixture. Synthetic data stays development-only, records its generation provenance, is pinned to `train`, and is never the sole evidence of effectiveness. No locked-test content may appear in any development fixture. The fixtures delivered under this approval are [m1-synthetic-v1](../fixtures/m1-synthetic-v1/README.md) and the supplementary expanded fixture [m1-synthetic-v2](../fixtures/m1-synthetic-v2/README.md), both pure synthetic and development-only.

The authorization owner must supply, per source: `authorization_id`, `policy_version`, `assignment_id`, `cohort_ids`, `cross_cohort_authorized`, `authorized_by`, `authorized_on`, the owning assignment and source, allowed purpose, allowed storage, retention period, and withdrawal contact. Cross-cohort ingestion is refused unless the flag is true and every involved cohort is covered. Identity mappings, if any exist, are kept outside B's working data and are not used for scoring, grouping, or reporting.

**Open — see OD-01/OD-03.** Authorized real cohorts, assignments, real sources, and retention periods are still owner decisions. Whether a pure synthetic development-only fixture is approved was decided by OD-04 (approved 2026-12-21).

## 2. Label ontology, annotation, and conflict adjudication

**Fixed.** Only the five canonical labels exist: `copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, `uncertain`. Every accepted example carries an `Adjudication`: `adjudication_id`, `adjudicator`, `adjudicated_on`, `definition_version`, `rationale`, `supporting_spans`, and optional `group_id`; its pair identity is `left_id`/`right_id`. Each `SupportingSpan` carries `side`, `file_id`, `content_sha256`, and zero-based half-open raw byte offsets with `start_byte < end_byte`. Spans must resolve to immutable raw bytes by content hash. Raw similarity, a model score, a risk band, or any automated signal must never create or upgrade a label. `uncertain` is retained as `uncertain` and is excluded from positive/negative metrics or reported separately.

**Proposed annotation procedure.**

1. The annotator/adjudicator sees the authorized pair or group content and the assignment policy definition; similarity scores, risk outputs, and model predictions are not presented as evidence for a label.
2. The adjudicator records exactly one ontology label, the applicable `HardNegativeClass` when one of the six confound classes applies, a rationale, the definition/ontology version, the decision date, and adjudicator identity, plus at least one supporting raw span where the definition calls for shared content.
3. Supporting spans are checked against the immutable content hash and raw byte offsets before acceptance. Spans that do not resolve are rejected with a typed reason code and no raw content in the error.
4. Uncertain or insufficiently supported cases are recorded as `uncertain`, not forced into a positive or negative class.
5. When two records give different labels to the same unordered pair or the same adjudication `group_id`, ingestion refuses the batch with a typed conflict reason code before acceptance or splitting. A new, recorded human adjudication must resolve the conflict; the conflicting decisions and their resolution are retained with the dataset version. This record does not itself create or upgrade any label.
6. Any change to the label definition or ontology version produces a new versioned dataset result rather than mutating an accepted one.

**Six hard-negative classes** retained alongside the label, never merged into `copying_positive`: `StarterFileOrTemplate`, `CommonLibraryOrBoilerplate`, `CitedOrLicensedMaterial`, `PermittedGroupWork`, `PriorYearAuthorizedReuse`, `GeneratedCode`. `shared_source_negative` and `permitted_collaboration_negative` remain distinct labels. Every hard-negative class is reported for false-positive behavior; a class that cannot be populated is recorded as a gap rather than hidden or synthesized with a false authorization.

**Proposed conflict-resolution log fields (approval pending):** conflict identifier; pair or group identity; the competing adjudication IDs, adjudicators, labels, definition versions, and dates; the resolving adjudicator and decision; rationale; supporting spans; resolution date. **Open — OD-02** approves this procedure.

## 3. Pilot sample plan and coverage targets

**Fixed.** The pilot is built only from authorized data and never contains locked-test rows, labels, gold spans, or resolver access. In M1, `datasets/` supplies an authorized pilot fixture, or — only when no real authorized data is available and the owner approves it — an explicitly labeled synthetic development-only fixture with recorded generation provenance. On 2026-12-21 the Lead/user approved OD-04, and B delivered the pure synthetic fixture [m1-synthetic-v1](../fixtures/m1-synthetic-v1/README.md) (19 train-only examples, all `synthetic = true`). The Lead/user then selected option 1 to expand the pure synthetic development fixture, and B delivered the supplementary [m1-synthetic-v2](../fixtures/m1-synthetic-v2/README.md) (22 additional train-only examples, all `synthetic = true`, with per-example synthetic strata tags). Synthetic data is supplementary/development-only and never the sole evidence of effectiveness. The fixture is input to the M1 exhaustive offline baseline and standalone `uv` model debugging and is not an effectiveness claim by itself. No authorized real pilot exists yet.

**Proposed coverage design.**

- Include both text and code examples and all five labels, with `uncertain` kept separate rather than forced into a positive/negative class.
- Include all six hard-negative classes, keeping `shared_source_negative` and `permitted_collaboration_negative` distinct from `copying_positive`; record per-class counts and evidence. Every missing class is documented as a gap before evaluation, never filled with unadjudicated labels or unauthorized data.
- Cover the REQ-041/REQ-042 slices where authorized data allow: modality, language, length regime (short and long submissions), cohort-size regime (small and large cohorts), group-size regime (including large/common-source groups), and assignment family.
- Sampling for coverage may use authorized cohort/assignment metadata and human adjudication only; model similarity, risk scores, or predictions are not selection or label signals.
- M1.2 annotates and adjudicates the accepted pilot; M1.3 records the coverage matrix across labels, six hard-negative classes, and modality and lists gaps; M1.4 packages the versioned pilot evidence only for the recorded baseline/standalone debug use, with fixture version and hash recorded.

**Open — OD-05.** Numeric per-class coverage targets, minimum sample counts, and review-budget/capacity values are Lead/user decisions set from the actually authorized data; this draft invents no counts, deadlines, or benchmarks.

## 4. Leakage-safe splitting and locked-test custody

**Fixed.** `train`, `calibration`, and `test` are separated by all-or-nothing independent units of `LeakageUnitKind`: `Author`, `CopyingCluster`, `NearDuplicateCluster`, and `SharedSourceTemplate`, plus the declared `source_group_id`. Examples sharing a submission, a `source_group_id`, or any `LeakageUnit` must stay in one split. Content-only near-duplicate detection runs before assignment; identifiers, timestamps, filenames, author keys, and submission order are not signals for it. The manifest records the policy version, seed, independent-unit assignment, and verification that zero shared examples, submissions, authors, copying clusters, near-duplicate clusters, or shared-source/template units cross splits, and that near-duplicate crossing edges are zero. Synthetic or augmented examples go to `train` only. The split is reproducible from the accepted dataset and `SplitPolicy { policy_version, seed }`; an infeasible or leaky partition returns `DatasetError::SplitLeakage` instead of splitting a group.

**Fixed.** The locked `test` split is sealed before any fitting, calibration, or threshold selection; it is immutable, versioned, hash-sealed in B's custody, and read-only during evaluation. Any change creates a new bundle version and invalidates affected claims. The model-development handoff contains only development/calibration rows with companion metadata, strata, adjudications/gold spans, and resolver references; it contains no locked-test rows, labels, gold spans, or resolver access.

**Proposed default split geometry (implemented as the starting policy, awaiting approval).** Assignment is by whole independent unit (the connected component of the shared-submission, `source_group_id`, and `LeakageUnit` relation). Units are ordered canonically and deterministically shuffled from the policy seed and version. Of the non-synthetic units, target 70% `train`, 15% `calibration`, 15% `test`, rounded to whole units with at least one calibration unit and one test unit when there are at least three non-synthetic units. Units containing a synthetic example are pinned to `train`. With fewer than three non-synthetic units, all non-synthetic units stay in `train` and no calibration/test claim is made. The exact policy is recorded in the emitted `policy_version` and `seed`; a policy change needs a new version.

**Open — OD-05/OD-07/OD-08.** Whether this geometry is approved; how a time- or offering-held-out test unit is represented where data allow (the current `SplitPolicy` fields carry only version and seed, and no example field carries offering or time, so this SHOULD cannot be claimed without a recorded decision or spec change); the content-only near-duplicate detector, its thresholds, and its version identifier.

**Locked-test custody record.** Before evaluation, B seals the bundle and records: bundle identity/version/hash; policy version and seed; hashes of exchange, metadata, adjudications, and content manifest; lock ID, locker, lock date; access-policy and retention-policy versions; access-log reference. The bundle, split proof, and custody metadata are content-addressed and immutable. `SplitProof` records counts and unit assignments by split, `zero_crossing_verified`, zero crossing near-duplicate edges, `synthetic_train_only_verified`, the optional held-out unit kind, the hashes above, and the lock identity/locker/date/immutable version.

**Proposed canonical digest convention (implementation default, awaiting approval).** The `SplitProof` digest fields are lowercase SHA-256 hex over the deterministic canonical JSON encoding implemented in `datasets/src/canonical.rs` (`homework-datasets/canonical-json/v1`): compact UTF-8 JSON with fixed record field order, `BTreeMap` key order for maps, exchange rows sorted by `example_id`, and content-manifest entries sorted by `example_id`, `side`, `file_id`. Changing this convention requires a new version and invalidates prior proofs. Any change to exchange, companion metadata, adjudications, or content manifest after proof creation is detected as a typed digest mismatch. The same canonical encoding covers the complete `EvaluationBundle`; its SHA-256 is the value recorded in `LockedCustodyRecord.bundle_sha256`, and `validate_for_bundle` recomputes it together with the split-proof digests.

## 5. Independent evaluation protocol and ownership split

**Fixed ownership split.**

- A (`model/`) owns the shared encoder, scoring, calibration, thresholds' scoring inputs, evaluator, metric/ablation computation, and the frozen formal handoff package of REQ-066: immutable model artifacts with identifier and content hash, evaluator version/hash, formal evaluation protocol, primary metrics, slice definitions, independent-unit bootstrap settings, compute-cost accounting, required ablations/baselines, seeds, and runtime environment. A never receives locked-test content.
- Lead supplies the frozen `core/` pipeline, pair evidence and coverage records, exhaustive reference pairs, frozen pipeline/threshold versions, and the local demo surface.
- B holds the locked test and evaluation bundle, supplies the unchanged six-field exchange rows plus companion metadata, adjudication gold spans, strata, split proof, and the authorized content resolver, freezes the run plan, executes the model-owned evaluator read-only inside a B-controlled workspace, and packages the report. `datasets/` must not reimplement model-evaluation metric or ablation logic.

**Fixed report content (REQ-041–REQ-045).** Reports cover dataset composition, label definitions, exclusions, split provenance, primary ranking metrics (including average precision/PR-AUC, recall at review-budget K, precision at review capacity, recall at fixed precision), hard-negative false-positive behavior per class, calibration quality (reliability, Brier or log loss, expected calibration error with bin counts, interval coverage), candidate-mode coverage and recall against exhaustive reference including missed positives by stratum, evidence span precision/recall/IoU, whether top evidence contains the copied passage with 100% offset/hash validity, group overmerge and false-high-risk results for large common-source and permitted-collaboration groups, compute cost, review-capacity yield, subgroup slices (modality, language, length, cohort size, group size), cluster-bootstrap confidence intervals by independent unit, synthetic-supplement accounting, and required ablations under the same split and versioned configuration. An aggregate metric is never shown without coverage and slice context; unsupported strata and missing coverage are reported, not omitted.

**Required ablations (REQ-043):** exact-hash baseline; lexical/fuzzy baseline; whole-document shared-encoder pooling; chunked shared encoder; cohort normalization off versus on; normalization-view variants; chunk size/overlap variants; top-1 versus coverage/top-k aggregation; common-source handling off versus on; candidate versus exhaustive mode; small-cohort fallback; calibration off versus on. Each reports primary metrics, relevant slices, and compute cost.

**Fixed execution rules.** The model-development and calibration phases use only `train` and `calibration`. Independent evaluation by B begins only after the pipeline, encoder, tokenizer, normalization/chunking, raw scorer, calibration, thresholds, and evaluator are frozen; it may then run in parallel with M4 integration. Before execution B freezes an `EvaluationRunPlan` recording bundle identity/version/hash, pipeline version, encoder `artifact_id`/`artifact_sha256`, tokenizer revision, normalization and chunking versions, scorer/calibration/threshold-policy versions, evaluator version/hash, configuration, seeds, and runtime environment summary. The plan contains no observed test results. Execution uses only the locked test split and pinned artifacts with no refitting, threshold change, feature change, selective rerun, or post-result tuning. A rerun or correction creates a new run identity/version with its reason recorded.

**Fixed reporting boundary.** The report is versioned, immutable, and traceable to exact bundle, run, and artifact versions; it includes a reproducibility manifest. Any correction or version change produces a new report version with its reason. Public-facing summary is in Simplified Chinese while identifiers remain unchanged. The report never claims copying proof or production deployment; a synthetic-only effectiveness claim is rejected. A receives only aggregate report outputs needed for review and sign-off.

**Open — OD-05/OD-06.** Review-budget values, capacity numbers, metric formulas, slice/stratum definitions, bootstrap settings, and the concrete baseline/ablation configurations come from Lead/user and A's `M0-A1` inputs; B records them in the run plan rather than inventing them.

## 6. Companion metadata, adjudications, gold spans, strata, and content resolver

**Fixed.** The six-field exchange record `{example_id, left_id, right_id, label, split, source_group_id}` is unchanged in every pilot, split, bundle, handoff, and evaluation; no additional field is added to it. Everything below travels outside it.

| Artifact | Content | Key / access |
| --- | --- | --- |
| Companion metadata `ExampleMetadata` | `hard_negative_class` (optional; one of the six exact `HardNegativeClass` names), `synthetic` (bool), `adjudication_id` | Map keyed by `example_id`; development/calibration handoff and locked evaluation bundle |
| Adjudications and gold spans | `Adjudication` including `supporting_spans` with side, file ID, content SHA-256, raw half-open offsets | Keyed by `adjudication_id`; spans are the gold spans for evidence evaluation |
| `ExampleStratum` | Per-example tags for modality, language, length regime, cohort-size regime, group-size regime, assignment family | Map keyed by `example_id`; absent tags reported as unsupported slices |
| `SplitProof` and `LockedCustodyRecord` | Provenance, hashes, lock and policy metadata | Alongside the exchange; never inside exchange rows |
| `AuthorizedContentResolver` | Verifies active authorization scope, example/side/file reference, expected `content_sha256`, and optional raw byte range; returns only requested immutable bytes/excerpt with verified provenance or a typed denial reason | Logs access with pseudonymous identifiers and never raw content; denies out-of-scope or unauthorized cross-cohort requests; unavailable to model development for locked-test examples |

**Proposed.** Every evaluation bundle row has companion metadata and strata; every `adjudication_id` resolves; authorization covers every represented cohort; bundle assembly and lock metadata are content-addressed and immutable. Development fixtures contain only development/calibration rows with metadata, strata, adjudications, and resolver references and no locked-test content, labels, gold spans, or resolver access. They are loadable by the Python model subproject through `uv` without a Rust build.

## 7. Custody, access, retention, withdrawal, and cleanup

**Fixed.** Access is role-based and audited; only authorized scopes and cohorts are served; content, excerpts, offsets, embeddings, and derived features are not sent to external services or written to logs/telemetry without explicit authorization. Errors carry typed reason codes and never raw content. The default encoder is offline. Derived artifacts inherit source-content access and retention controls. A withdrawn submission must have its derived artifacts removed, invalidated, or made unrecoverable according to policy, including caches and indexes.

**Proposed access plan.**

| Artifact | A / model development | Lead / frozen pipeline | B / evaluation workspace | Public or demo |
| --- | --- | --- | --- | --- |
| `train` / `calibration` exchange rows + companion metadata | Yes, handoff only | As needed for frozen pipeline inputs | Yes | No raw rows |
| Locked `test` rows, labels, gold spans, resolver access | Never | Never | Read-only inside B-controlled workspace only | Only explicitly authorized demo scope |
| Authorized raw content | Only through the authorized resolver within scope | Only authorized inputs through the resolver | Custodian; read-only evaluation access | Only excerpts explicitly in authorized demo scope |
| Frozen report and aggregate results | Aggregate outputs needed for review/sign-off | Review/sign-off | Yes | Simplified Chinese public summary that follows authorization policy |

Evaluation access is read-only inside a B-controlled workspace with an access audit and no external content egress; resolver logs use pseudonymous identifiers and access is denied with typed reason codes. Working copies and caches must not leak into the model-development workspace.

**Proposed retention default (needs approval).** Real data is not acquired until its authorization record states a retention period and cleanup terms. Until then, B retains only the metadata records needed to refuse an unauthorized request and no raw pilot or evaluation content. Raw and private content lives only in approved local custody locations, never in version control; only content hashes and opaque references are recorded in ledgers and proofs.

**Fixed withdrawal behavior and cleanup record.** After evaluation, at retention expiry, or when a submission is withdrawn, B revokes evaluation access and deletes or invalidates working copies, caches, temporary extracts, logs containing content, and derived artifacts according to the authorized policy, retaining only the locked bundle, report, and audit records that the policy permits. `CleanupRecord` names the cleanup ID, affected bundle/run/report versions, and the removed, invalidated, and retained objects with hashes, operator, date, and verification result. Withdrawals also satisfy REQ-047 derived-data invalidation.

**Open — OD-03.** Retention periods, approved storage, access-policy and retention-policy version identifiers, withdrawal contact, and cleanup verification method are user/maintainer decisions recorded in the M0.2 plan.

## 8. Demo evidence scope

**Fixed.** B coordinates a reproducible demo evidence package derived from authorized evaluation artifacts with recorded selection criteria; the evidence must replay from recorded versions/hashes, protect locked-test and raw content within authorized demo scope, keep limitations visible, and support the local review demo without claiming production deployment or copying proof. Domain owners (Lead, A, Docs) supply usage notes; B supplies evaluation-lifecycle notes and a Simplified Chinese guide section on lifecycle, metric interpretation, limitations, custody, and cleanup with identifiers preserved.

**Proposed.** No demo extract is cut from locked-test or raw content unless the authorization and demo scope explicitly allow it; selected examples use opaque identifiers and the minimum excerpt needed for the demo. Selection criteria and authorization scope are recorded before the rehearsal.

## 9. Fixed technology boundary

The Rust–Python execution approach is fixed by REQ-060 and is not an open decision: during M0–M1 the `model/` project is an independently debuggable `uv` Python project with no Rust build, Rust binary, or running Rust service; from M2 the Rust side embeds CPython through PyO3, loads the interpreter and model once and reuses them, and exchanges typed records in memory only — never through a subprocess, RPC, file, or pipe as the exchange boundary. B's development fixtures and evaluation bundles are offline data artifacts, not a runtime bridge between `core/` and `model/`. `Qwen3-Embedding-0.6B` and LoRA remain A's optional isolated experiments; they are not B decisions and do not change B's protocol.

## 10. Open decisions, owners, and approval

| ID | Open decision | Owner | Needed before |
| --- | --- | --- | --- |
| OD-01 | Authorized real cohorts/assignments, sources, availability, and recorded authorizations | Lead/user (authorization owner) | M0.2 ledger and any real-data ingestion |
| OD-02 | Approval of this protocol, including the annotation procedure and default split geometry | Lead/user with A and B | M0 gate confirmation |
| OD-03 | Retention periods, approved storage, access/retention policy versions, withdrawal contact, cleanup verification | Lead/user | M0.2 plan and any real-data acquisition |
| OD-04 | **Approved 2026-12-21 by Lead/user:** a pure synthetic development-only fixture is permitted when no real authorized data exists; scope is development-only, all rows synthetic and `train`-only, never effectiveness evidence. Delivered as [m1-synthetic-v1](../fixtures/m1-synthetic-v1/README.md). **Follow-up 2026-12-21:** Lead/user selected option 1 to expand the pure synthetic development fixture; delivered as supplementary [m1-synthetic-v2](../fixtures/m1-synthetic-v2/README.md) under the same development-only restrictions. | Lead/user | Resolved before M1.1 |
| OD-05 | Numeric pilot coverage targets, review budgets/capacity, review-capacity simulations | Lead/user with A | M0.1 follow-up / before evaluation |
| OD-06 | Slice/stratum definitions, metric formulas, bootstrap settings, baseline and ablation configurations | A (`M0-A1`) | M3 freeze |
| OD-07 | Representation of a time- or offering-held-out test unit where data allow | Lead/user with B; spec change if needed | any held-out-unit claim |
| OD-08 | Content-only near-duplicate detector, threshold, and grouping-input version | B proposes; Lead/user approves | M2.1 |

**Approval state (only OD-04 is recorded; the protocol as a whole is still pending):**

| Role | State |
| --- | --- |
| Lead/user (authorization and M0 gate owner) | OD-04 approved 2026-12-21 for a pure synthetic development-only fixture only; all other protocol decisions pending |
| A (`model/`) | Pending |
| B (`datasets/`) | Draft prepared 2026-12-21; synthetic fixture delivered under OD-04; awaiting review of the remaining protocol |

**Recorded approval.** On 2026-12-21 the Lead/user approved OD-04 in a direct session instruction: “批准 OD-04：允许制作纯合成开发夹具”. The recorded scope is creation of a pure synthetic development-only fixture; no real data, human adjudication, evaluation result, or other decision is approved by it. On 2026-12-21 the Lead/user also selected option 1 from B's response alternatives — to expand the pure synthetic development fixture — which records the follow-up approval for [m1-synthetic-v2](../fixtures/m1-synthetic-v2/README.md) under the same scope and restrictions; it does not authorize real data. When the Lead/user records approval of the remaining protocol and A confirms its handoff inputs, this header is updated to name the approving roles, dates, and any approved changes. Until then, M0.1 remains in progress and the M0 gate is not confirmed.

Handoff: Lead and A for confirmation; B proceeds only with work that the specs already fix and that requires no real data or test access, plus the OD-04-approved synthetic development-only fixture.
