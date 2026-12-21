# Model Subproject Specification

Extracted from the canonical [architecture.spec.md](../architecture.spec.md). This document owns the requirements assigned to the `model/` subproject and preserves their canonical `REQ-NNN` identifiers, requirement text, and acceptance criteria. Requirement ownership of other subprojects and repository-wide governance remains in the canonical spec and the paired tracker [architecture.task.md](../architecture.task.md).

Execution tracking for this subproject lives in [model.task.md](model.task.md).

## Scope and responsibilities

`model/` is the Python subproject for model definition, training, inference, and model evaluation, including any learned classifier (REQ-054). It implements the model side of the shared typed boundary (REQ-060 in [architecture.spec.md](../architecture.spec.md)) and provides the public encoding and raw-scoring interfaces, plus the training and evaluation contracts over dataset split exchange records.

Out of scope for this subproject: dataset preparation and split assignment (`../datasets/datasets.spec.md`), orchestration, pair comparison, cohort analysis, evidence packaging (`../core/core.spec.md`), HTTP contract and backend (`../server/server.spec.md`), WebUI (`../web/web.spec.md`), and documentation site (`../docs/docs.spec.md`). Cross-subproject requirements such as REQ-030/REQ-031 split hygiene and the REQ-027 label ontology are defined in the owning subproject specs and consumed through the typed dataset split exchange boundary.

User-facing README documentation in `model/` (including `model/README.md`) follows the root-owned REQ-061 in [architecture.spec.md](../architecture.spec.md): write user-facing README prose in Simplified Chinese while preserving technical identifiers. Internal documents such as this spec and [model.task.md](model.task.md) remain in English.

## Requirements

### Shared encoder and experiments

**REQ-017 — Shared encoder.** All text and code chunks MUST be encoded with the same encoder weights, tokenizer, preprocessing, and pooling version in one comparable vector space. Both sides of a pair MUST be encoded in the same direction; no asymmetric pair-specific or side-specific encoding is permitted. Any adapter (including LoRA) is part of the versioned encoder and applies identically to all content.
*Acceptance:* exchanging the two submissions leaves similarity unchanged within the stated numerical tolerance; a mixed text/code pair records a single encoder identifier.

**Local acceptance (public `encode` boundary).** The public encoder boundary accepts ordered chunks of `{chunk_id, text, media_type}` with media types `text`, `code`, and `mixed`, and returns embeddings in input order with the same `chunk_id` values and `f32` vector components, together with `{artifact_id, artifact_sha256}` provenance (REQ-060). Every vector component MUST be finite and rounded to IEEE 754 binary32 (`f32`) on model output. Encoding of a text chunk and a code chunk uses the same artifact; no submission-side or pair-specific encoding path exists.

**REQ-018 — Pluggable, offline encoder; experiment independence.** The architecture MUST depend on an internal encoding interface with pinned artifacts (model/version/hash), not on a named model, accelerator, or external service. The default deployment MUST operate without third-party API calls. `Qwen3-Embedding-0.6B` and `Qwen3-Embedding-0.6B + LoRA` are **experiment candidates**, not dependencies; no requirement may presuppose either.
*Acceptance:* a simple or stub encoder can drive the full pipeline and pass structural acceptance; disabling or replacing the experiment adapter leaves the system conformant and outputs record encoder provenance.

**Local acceptance (pluggable encoder).** A simple or stub implementation of the public encoder interface, carrying pinned artifact provenance, satisfies this local contract without network access or external API dependencies. Named embedding models and LoRA adapters appear only as isolated experiment configuration, never as required dependencies of the encoder boundary.

### Features and metadata restrictions

**REQ-029 — Feature and metadata restrictions.** Predictive features MUST derive from content and declared task context. Identity, author key, protected traits, submission timestamps, filenames, submission order, submission/assignment identifiers, and reviewer identity MUST NOT be model features. Identifiers and timestamps MAY be used only for grouping, stratification, calibration scope, or audit. Any justified context feature requires documented ablation and leak checking.
*Acceptance:* renaming files, permuting submission order, or removing timestamps leaves scores unchanged; metadata-use is absent from the model specification except declared contextual baselines.

**Local acceptance (public `score` boundary).** The public scoring boundary accepts only named content or declared task-context numeric features and returns a raw float score; it has no fields for identifiers, timestamps, filenames, submission order, or reviewer identity. Feature names MUST be unique, and scoring MUST be independent of the order in which named features are supplied. Score outputs never carry a calibrated probability or calibration claim.

### Calibration

**REQ-033 — Calibration fitting, strata, and quality.** Calibration MUST be fitted on an independent, representative calibration split that is disjoint from training and test. Where sample size supports it, calibration or its strata MUST account for modality, language, length, cohort-size regime, and assignment family, and MUST report support counts and applicability domain. Calibration MUST account for common-source/permitted-collaboration explanations (REQ-026). Reliability, Brier or log loss, expected calibration error with bin counts, and interval coverage MUST be reported on held-out data.
*Acceptance:* calibration report includes support by stratum and quality metrics; calibration is never fitted on training or test; a fully shared-source pair is not assigned a copying-positive risk band.

**Local acceptance (calibration lifecycle).** Calibration fitting consumes only the calibration split of the exchanged dataset records and is disjoint from training and locked test data (REQ-030/REQ-031 in [datasets.spec.md](../datasets/datasets.spec.md)). The calibration report records support counts, applicability domain, and held-out quality metrics, and does not create copying-positive bands for fully explained shared-source or permitted-collaboration pairs.

### Evaluation and ablations

**REQ-041 — Evaluation data.** Evaluation MUST use independent, real, human-adjudicated pairs and clusters, covering copying positives and hard negatives (REQ-028), text and code, short and long submissions, small and large cohorts, and large/common-source groups. A held-out offering/time window or fully cluster-disjoint split SHOULD be used. The test set is locked before evaluation; synthetic pairs are supplementary only.
*Acceptance:* the evaluation report describes dataset composition, label definitions, exclusions, and split provenance; no test examples were used for fitting or threshold selection.

**Local acceptance (companion metadata and hard-negative labels).** The six-field dataset split exchange record is unchanged; supplementary per-example metadata is passed to evaluation as a companion map keyed by `example_id`. Each companion record carries `hard_negative_class` (optional; one of the exact shared names `StarterFileOrTemplate`, `CommonLibraryOrBoilerplate`, `CitedOrLicensedMaterial`, `PermittedGroupWork`, `PriorYearAuthorizedReuse`, `GeneratedCode`), `synthetic` (bool), and `adjudication_id` (string). The evaluator accesses this companion metadata for hard-negative slicing, synthetic-supplement accounting, and adjudication provenance without adding fields to the exchange record (REQ-028 in [datasets.spec.md](../datasets/datasets.spec.md), REQ-060 in [architecture.spec.md](../architecture.spec.md)).

**REQ-042 — Primary metrics and uncertainty.** Reports MUST include pair ranking performance (average precision/PR-AUC, recall at review-budget K, precision at review capacity, recall at fixed precision), hard-negative false-positive rate, calibration quality (REQ-033), coverage metrics for candidate mode, evidence localization and offset validity, group overmerge/false-high-risk, and compute cost. Results MUST include subgroup slices (modality, language, length, cohort size, group size) and cluster-bootstrap confidence intervals by independent unit (author/cluster). An aggregate metric MUST NOT be shown without coverage and slice context.
*Acceptance:* each primary claim has confidence intervals, slice results, coverage status, and data-version provenance.

**REQ-043 — Required ablations.** Evaluation MUST include at least: exact-hash baseline; lexical/fuzzy baseline; whole-document shared-encoder pooling; chunked shared encoder; cohort normalization off versus on; normalization-view variants; chunk size/overlap variants; top-1 versus coverage/top-k aggregation; common-source handling off versus on; candidate versus exhaustive mode; small-cohort fallback; and calibration off versus on. Each ablation reports primary metrics, relevant slices, and compute cost under the same split.
*Acceptance:* every ablation is documented with configuration and result; no primary effectiveness claim is made without the corresponding comparison.

**REQ-044 — Encoder and LoRA experiments.** `Qwen3-Embedding-0.6B` and `Qwen3-Embedding-0.6B + LoRA` MUST be evaluated, if at all, as isolated experiments under the same split, manifest, and label rules as competing encoders. LoRA training uses only the development split and must record training data version, adapter version, and hyperparameters. An experiment result may motivate a future default but MUST NOT make the adapter a dependency. If an adapter is later adopted, it is versioned as part of the shared encoder.
*Acceptance:* the experiment report compares base encoder, LoRA, and simpler baselines; removing the adapter leaves all core requirements satisfied.

**REQ-045 — Coverage, evidence, and group evaluation.** Candidate mode MUST be evaluated against exhaustive reference pairs, including missed positives, with recall by stratum and examples of false negatives; evaluation MUST NOT use only candidate-selected pairs. Evidence evaluation MUST compare returned spans with adjudicated spans (span precision/recall/IoU), check whether top evidence contains the copied passage, and require 100% offset/hash validity. Group evaluation MUST test large common-source cohorts and permitted collaboration for overmerge and false high-risk rates. Review-capacity simulations MUST report yield at realistic budgets.
*Acceptance:* candidate-mode acceptance requires coverage and recall reporting; offset validity is 100%; group false-positive results appear in the report.

### Project placement and packaging

**REQ-054 — Python model subproject.** Model definition, training, inference, and model evaluation, including any learned classifier, MUST be implemented in Python and MUST live under the repository-root-relative `model/` subproject. Implementation source files under `model/` MUST be Python; other subprojects MUST NOT contain model definition, training, inference, or model-evaluation logic. The `model/` project MUST be a native `uv` project: it MUST declare its project metadata and `uv_build` build backend in `model/pyproject.toml`, commit a `model/uv.lock` lockfile, keep its virtual environment project-local in `model/.venv`, and define dependency setup and command execution through `uv sync` and `uv run`. Alternative Python package managers or environment managers MUST NOT be used for `model/`.
*Acceptance:* a path audit shows every implementation source file under `model/` is Python, model definition/training/inference/evaluation entry points resolve under `model/`, and no such logic exists under `core/`, `datasets/`, `server/`, `web/`, or `docs/`; `model/pyproject.toml` declares the `uv_build` build backend, `model/uv.lock` is present, the environment is project-local `model/.venv`, workflows use `uv sync` and `uv run`, and no alternative package-manager configuration, lockfile, or invocation exists for `model/`.

**Local acceptance (native uv project).** `model/pyproject.toml` declares project metadata and the `uv_build` build backend; `model/uv.lock` is present; the environment is project-local at `model/.venv`; dependency setup and command execution use `uv sync` and `uv run` from `model/`; no alternative Python package-manager configuration, lockfile, or invocation exists for `model/`. The public Python package is importable via `uv run` from `model/`.

## Public API contract

The model boundary is defined by the `homework_model` Python package under `model/src/homework_model/` and is grounded in REQ-017, REQ-018, REQ-029, REQ-033, REQ-041 through REQ-045, REQ-054, and the typed component boundary in REQ-060 ([architecture.spec.md](../architecture.spec.md)). Callers consume these typed declarations instead of duplicating or bypassing them.

### Encoding boundary — `encode(chunks)`

- Input: ordered chunks with `{chunk_id, text, media_type}` where `media_type` is one of `text`, `code`, or `mixed`.
- Output: ordered embeddings with `{chunk_id, vector}` with finite `f32` vector components rounded to IEEE 754 binary32 on model output, preserving input order and chunk IDs, plus `{artifact_id, artifact_sha256}` provenance.
- Behavior: one shared encoder artifact applies identically to text and code content; no pair-side-specific encoding; removing or replacing an experimental adapter leaves a conformant encoder and recorded provenance.

### Scoring boundary — `score(features)`

- Input: unique named float feature values derived only from content and declared task context (REQ-029); scoring is order-independent over the supplied feature names.
- Output: a raw float score only. No probability, calibrated-risk field, or calibration claim is emitted (REQ-032 and REQ-060 are defined in [architecture.spec.md](../architecture.spec.md)).
- Behavior: renaming files, permuting submission order, or removing timestamps leaves scores unchanged.

### Training and evaluation contracts

- `Trainer.train(examples)` fits on adjudicated training-split examples only; it does not fit on calibration or locked test examples, keeps synthetic or augmented examples development-only, and returns a model exposing pinned artifact provenance (REQ-031 in [datasets.spec.md](../datasets/datasets.spec.md), REQ-041/REQ-044).
- Calibration fitting uses the independent calibration split and reports stratum support, applicability domain, and held-out calibration quality metrics (REQ-033).
- `Evaluator.evaluate(examples, companion_metadata=None)` evaluates on the declared split without refitting or tuning thresholds, and returns a typed report respecting split locks, coverage and slice context, and independent-unit uncertainty (REQ-041, REQ-042, REQ-045). `companion_metadata` is a companion map keyed by `example_id` carrying `{hard_negative_class, synthetic, adjudication_id}` entries.

### Dataset split exchange input

The training, calibration, and evaluation contracts consume `DatasetExample` records of `{example_id, left_id, right_id, label, split, source_group_id}` with `split` in `train`, `calibration`, `test` and `label` from the REQ-027 ontology (`copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, `uncertain`). `source_group_id` identifies the independent unit used to keep splits disjoint (REQ-030, REQ-031 in [datasets.spec.md](../datasets/datasets.spec.md)).

### Companion metadata

Companion metadata is supplied separately from the unchanged six-field `DatasetExample` exchange record as a map keyed by `example_id`. Each `CompanionMetadata` declares `hard_negative_class: HardNegativeClass | None` with the exact shared hard-negative names `StarterFileOrTemplate`, `CommonLibraryOrBoilerplate`, `CitedOrLicensedMaterial`, `PermittedGroupWork`, `PriorYearAuthorizedReuse`, `GeneratedCode`; `synthetic: bool`; and `adjudication_id: str`. `Evaluator.evaluate` accepts this map and the package publicly exports `HardNegativeClass`, `CompanionMetadata`, and `CompanionMetadataMap` alongside the existing boundary, dataset, trainer, and evaluator declarations.
