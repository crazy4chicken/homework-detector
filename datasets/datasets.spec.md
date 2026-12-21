# Dataset Preparation Specification — Authorized Ingestion, Grouped Splitting, and Model Exchange

Canonical design: [architecture.spec.md](../architecture.spec.md). Execution tracker: [datasets.task.md](datasets.task.md).

This document extracts the requirements owned by the `datasets/` subproject from the canonical specification and adds local acceptance details for its public API. Requirement IDs and canonical wording are never redefined here; the canonical specification remains authoritative.

## Local responsibilities

- Implement dataset preparation as the Rust subproject `datasets/` under the repository root (REQ-055, defined in [architecture.spec.md](../architecture.spec.md)).
- Accept human-adjudicated labeled pair examples only within an explicit authorization scope, enforcing the exact label ontology and adjudication provenance (REQ-027).
- Preserve separately labeled hard-negative classes and reject unadjudicated label conflicts before use (REQ-028).
- Assign examples to `train`, `calibration`, and `test` splits by independent leakage units so no unit crosses splits, using a versioned deterministic split policy (REQ-030, REQ-031).
- Emit the six-field dataset split exchange consumed by the model subproject (`model/src/homework_model/dataset.py`; see [model/model.spec.md](../model/model.spec.md)), without adding exchange fields: `{example_id, left_id, right_id, label, split, source_group_id}` (REQ-060, defined in [architecture.spec.md](../architecture.spec.md)).
- Keep dataset preparation free of model definition, training, inference, or model-evaluation logic (those belong to `model/` under REQ-054), and free of detection-engine orchestration, cohort analysis, and evidence logic (those belong to `core/` under REQ-055).

## Requirements

### REQ-027 — Label ontology

**REQ-027 — Label ontology.** Supervised components and evaluation MUST use an explicit label ontology tied to assignment policy, at minimum: `copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, and `uncertain`. Each label MUST reference the pair/group, supporting spans, adjudicator, definition version, and date. Raw similarity or a score MUST NEVER automatically create a positive label.
*Acceptance:* every ground-truth label traces to a recorded human adjudication; uncertain cases are excluded from positive/negative metrics or reported separately.

**Local acceptance details.**

- Authorized ingestion accepts only the five canonical label values above; `Label::as_str` returns exactly those snake_case strings, and the exchange carries the same values for the model boundary.
- Every ingested example carries an `Adjudication` with `adjudication_id`, adjudicator, date (`adjudicated_on`), `definition_version`, rationale, and supporting spans; pair/group identity is carried by `left_id`/`right_id` and optional `group_id`.
- Each `SupportingSpan` cites `side`, `file_id`, `content_sha256`, and zero-based half-open raw byte offsets `start_byte < end_byte`, so labels resolve to immutable raw content as required by REQ-038 (defined in [architecture.spec.md](../architecture.spec.md)).
- Examples missing traceable adjudication fields, using a label outside the fixed set, or carrying invalid supporting spans are rejected with a typed reason code; `uncertain` examples are retained as `uncertain` and never converted to a positive or negative metric class.
- Ingestion does not create or upgrade a label from similarity, risk, or any automated score.

### REQ-028 — Common-source and collaboration confounds

**REQ-028 — Common-source and collaboration confounds.** Training, calibration, and evaluation data MUST include hard negatives: starter files and templates, common libraries and boilerplate, cited or licensed material, permitted group work, prior-year authorized reuse, and generated code. Common-source and permitted-collaboration cases MUST be labeled separately and MUST NOT be merged into copying positives. Conflicting labels MUST be adjudicated before use.
*Acceptance:* evaluation reports false-positive behavior on each hard-negative class; shared-source examples are never counted as copying-positive.

**Local acceptance details.**

- `HardNegativeClass` declares exactly the six classes named in the requirement: starter file or template, common library or boilerplate, cited or licensed material, permitted group work, prior-year authorized reuse, and generated code.
- Labeled examples retain their hard-negative class alongside the label ontology; `shared_source_negative` and `permitted_collaboration_negative` remain distinct labels and are never normalized into `copying_positive` during ingestion or splitting.
- A batch containing conflicting labels for the same unordered pair or group is rejected before dataset acceptance or split assignment until adjudicated, with a typed reason code and without emitting raw content in the error.
- Ingestion preserves all six hard-negative classes so downstream calibration and evaluation can report false-positive behavior per class.

### REQ-030 — Split hygiene

**REQ-030 — Split hygiene.** Train, calibration, and test splits MUST be separated by independent units: pseudonymous author/group, copying cluster, near-duplicate cluster, and shared-source/template. No submission, near-duplicate, or cluster may cross splits. Near-duplicate detection for splitting MUST run before assignment using content-only signals. A time- or offering-held-out test split SHOULD be used where data allow.
*Acceptance:* the split manifest shows zero shared submissions, authors, or near-duplicate clusters across splits; near-duplicate edges crossing splits are zero.

**Local acceptance details.**

- Grouping inputs use `LeakageUnitKind` with exactly four kinds: author, copying cluster, near-duplicate cluster, and shared-source/template; every example declares its `source_group_id` and any applicable leakage units.
- Split assignment is all-or-nothing per unit: every example sharing a `source_group_id` or any `LeakageUnit` is assigned to the same split, and the assignment verifies zero shared examples, authors, copying clusters, near-duplicate clusters, or shared-source/template units across `train`, `calibration`, and `test`.
- Near-duplicate cluster units used by assignment are derived from content-only signals before assignment; identifiers, timestamps, filenames, author keys, and submission order are not grouping signals for detection, and near-duplicate edges crossing splits are verified to be zero.
- Where data allow, the split policy can place a time- or offering-held-out unit in `test`; the split manifest records the independent units, the policy version, and the verification result showing zero crossing.
- Assignment is deterministic under `SplitPolicy { policy_version, seed }`: the same accepted dataset and policy reproduce the same split assignment and exchange order. Violations or an infeasible grouped partition return `DatasetError::SplitLeakage` rather than silently splitting a group.

### REQ-031 — Development lifecycle and synthetic data

**REQ-031 — Development lifecycle and synthetic data.** Model fitting and hyperparameter selection use the development split; calibration and thresholds use a separate calibration split; the locked test split is used only for final evaluation. Any change to encoder, normalization, chunking, candidate generation, scorer, calibration, or threshold creates a new version and invalidates affected claims. Synthetic or augmented examples are development-only unless explicitly labeled; their generation must be recorded, and they must not be the sole evidence of effectiveness.
*Acceptance:* artifact history shows the test set untouched until final evaluation; a report relying only on synthetic pairs is rejected.

**Local acceptance details.**

- Dataset preparation emits the three independent splits `train` (development), `calibration`, and `test`; it does not fit models, select thresholds, or evaluate claims, leaving those lifecycle steps to `model/` (see [model/model.spec.md](../model/model.spec.md)).
- Every ingested example records a `synthetic` flag; synthetic or augmented examples are assigned only to `train` and never to `calibration` or `test`, and their generation source is recorded in dataset metadata.
- Split provenance records `policy_version` and `seed`; any change to split policy, label ontology version, or grouping inputs produces a new versioned split result rather than mutating a prior assignment.
- The test split is assigned and recorded before evaluation and remains unchanged for final evaluation; the split manifest preserves the evidence that the test set was not used for fitting or threshold selection.

## Public API contract

The `datasets/` crate is a standalone Rust 2024 edition library crate with no dependencies beyond the standard library (REQ-055, REQ-060; stack and boundary ownership in [architecture.spec.md](../architecture.spec.md)). Its public surface is limited to the typed records, enums, and ports below; implementations and model training live outside this interface crate.

### Authorized ingestion

- `IngestionAuthorization`: `authorization_id`, `policy_version`, `assignment_id`, `cohort_ids`, `cross_cohort_authorized`, `authorized_by`, `authorized_on`. Cross-cohort ingestion is refused unless `cross_cohort_authorized` is true and the example cohorts are covered by `cohort_ids`.
- `Label`: `CopyingPositive` (`copying_positive`), `SharedSourceNegative` (`shared_source_negative`), `PermittedCollaborationNegative` (`permitted_collaboration_negative`), `UnrelatedNegative` (`unrelated_negative`), `Uncertain` (`uncertain`).
- `HardNegativeClass`: `StarterFileOrTemplate`, `CommonLibraryOrBoilerplate`, `CitedOrLicensedMaterial`, `PermittedGroupWork`, `PriorYearAuthorizedReuse`, `GeneratedCode`.
- `LeakageUnitKind`: `Author`, `CopyingCluster`, `NearDuplicateCluster`, `SharedSourceTemplate`; `LeakageUnit { kind, id }`.
- `Side`: `Left`, `Right`. `SupportingSpan { side, file_id, content_sha256, start_byte, end_byte }`.
- `Adjudication { adjudication_id, adjudicator, adjudicated_on, definition_version, rationale, supporting_spans, group_id }`.
- `LabeledExample { example_id, left_id, right_id, left_cohort_id, right_cohort_id, label, hard_negative, adjudication, source_group_id, leakage_units, synthetic }`.
- `IngestionBatch { ontology_version, examples }`; `IngestedDataset { authorization, ontology_version, examples }`.
- `DatasetError { Unauthorized, InvalidInput(&'static str), SplitLeakage }` carries reason codes only and never raw submission content.

### Grouped splitting and model exchange

- `Split`: `Train` (`train`), `Calibration` (`calibration`), `Test` (`test`); `SplitPolicy { policy_version, seed }`.
- Six-field exchange record `SplitExample`: `{example_id, left_id, right_id, label, split, source_group_id}` with no additional fields, matching the model boundary record `DatasetExample` in [model/model.spec.md](../model/model.spec.md) and REQ-060 in [architecture.spec.md](../architecture.spec.md).
- `DatasetSplitExchange { examples }` contains only the `examples` array of `SplitExample` records. Field values for `label` and `split` are validated against the closed sets above, and `source_group_id` is retained so splits are formed by independent group.
- Companion metadata `ExampleMetadata { hard_negative_class: Option<HardNegativeClass>, synthetic: bool, adjudication_id: String }` is carried in a map keyed by `example_id`, outside the six-field exchange record; `hard_negative_class` uses the exact six `HardNegativeClass` values.
- Typed split result `DatasetSplitResult { exchange, policy_version, seed, metadata }` records the split exchange, the applied `SplitPolicy` version and seed, and the companion metadata map keyed by `example_id`; `DatasetSplitResult::metadata_for(&self, example_id: &str) -> Option<&ExampleMetadata>` accesses an example's metadata.
- Ports: `AuthorizedIngestor::ingest(&self, authorization: &IngestionAuthorization, batch: IngestionBatch) -> Result<IngestedDataset, DatasetError>` and `LeakageSafeSplitter::assign_splits(&self, dataset: &IngestedDataset, policy: &SplitPolicy) -> Result<DatasetSplitResult, DatasetError>`.
- Split-manifest and policy-version provenance required by REQ-030/REQ-031 are recorded by the typed split result alongside the exchange; they are not added as fields to the six-field exchange record.

## External ownership

- Global invariants, privacy/security, project placement, typed Rust boundaries, and acceptance examples: [architecture.spec.md](../architecture.spec.md) and [architecture.task.md](../architecture.task.md) (root-owned REQ-001–005, 046–051, 053, 055, 060, AEs).
- Run manifest/validation, coverage, evidence, cohort analysis, and calibration scope: [core/core.spec.md](../core/core.spec.md) and [core/core.task.md](../core/core.task.md) (core-owned REQ-006–016, 019–026, 032, 034–039, 052).
- Model encode/score, feature restrictions, calibration, evaluation, ablations, LoRA experiments, and model lifecycle: [model/model.spec.md](../model/model.spec.md) and [model/model.task.md](../model/model.task.md) (model-owned REQ-017–018, 029, 033, 041–045, 054). The model consumes the six-field split exchange without duplicating or extending it.
