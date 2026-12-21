# Model Task Tracker

Tracks implementation of [model.spec.md](model.spec.md), extracted from the canonical [architecture.spec.md](../architecture.spec.md) and [architecture.task.md](../architecture.task.md).

Requirements use stable `REQ-NNN` IDs; each model-owned requirement is tracked individually below. User-facing README documentation in `model/` follows the root-owned REQ-061 in [architecture.spec.md](../architecture.spec.md) (Simplified Chinese prose with technical identifiers preserved); internal docs remain English.

**Legend:** `[ ]` pending (optional inline `In progress` or `Blocked: <reason>`) · `[x]` verified complete (with short verification evidence)

## 5. Shared encoder, normalization, and chunking

- [ ] **REQ-017 — Shared encoder.** Encode all text/code chunks with identical weights, tokenizer, preprocessing, pooling, and version; encode both sides symmetrically in one vector space; include any adapter (e.g., LoRA) in the versioned encoder applied identically to all content; record a single encoder ID per pair; emit finite `f32` vector components rounded to IEEE 754 binary32 on model output.
- [ ] **REQ-018 — Pluggable, offline encoder; experiment independence.** Depend on an internal encoding interface with pinned artifacts (model/version/hash); keep default deployment free of third-party APIs; treat `Qwen3-Embedding-0.6B` and `+ LoRA` as experiment candidates only so a stub encoder passes structural acceptance and provenance is recorded.

## 7. Labels, confounds, and split hygiene

- [ ] **REQ-029 — Feature and metadata restrictions.** Derive predictive features only from content and declared task context; exclude identity, author key, protected traits, timestamps, filenames, order, submission/assignment IDs, and reviewer identity from features; use identifiers/timestamps only for grouping, stratification, calibration scope, or audit; require documented ablation and leak checks for context features; require unique named scorer features and order-independent scoring.

## 8. Calibration

- [ ] **REQ-033 — Calibration fitting, strata, and quality.** Fit calibration on independent calibration split disjoint from train/test; stratify by modality, language, length, cohort-size regime, assignment family where supported; report support counts and applicability domain; account for common-source/permitted-collaboration explanations; report reliability, Brier/log loss, ECE with bin counts, and interval coverage on held-out data.

## 10. Evaluation and ablations

- [ ] **REQ-041 — Evaluation data.** Use independent, real, human-adjudicated pairs/clusters covering copying positives, hard negatives, text/code, short/long, small/large cohorts, and large/common-source groups; prefer held-out offering/time or cluster-disjoint test split; lock test set before evaluation; use synthetic pairs only as supplement; report composition, labels, exclusions, split provenance; keep the six-field exchange record unchanged and expose companion metadata keyed by `example_id` (`hard_negative_class` optional among exact shared names `StarterFileOrTemplate`, `CommonLibraryOrBoilerplate`, `CitedOrLicensedMaterial`, `PermittedGroupWork`, `PriorYearAuthorizedReuse`, `GeneratedCode`; `synthetic` bool; `adjudication_id` string) to the evaluator.
- [ ] **REQ-042 — Primary metrics and uncertainty.** Report AP/PR-AUC, recall at review-budget K, precision at capacity, recall at fixed precision, hard-negative FPR, calibration quality, candidate coverage, evidence localization/offset validity, group overmerge/false-high-risk, and compute cost; include slices (modality, language, length, cohort size, group size) and cluster-bootstrap CIs by independent unit; never show aggregate metrics without coverage/slice context.
- [ ] **REQ-043 — Required ablations.** Include exact-hash baseline; lexical/fuzzy baseline; whole-document pooling; chunked shared encoder; cohort normalization off/on; normalization-view variants; chunk size/overlap variants; top-1 vs coverage/top-k aggregation; common-source handling off/on; candidate vs exhaustive; small-cohort fallback; calibration off/on — each with primary metrics, relevant slices, and compute cost under the same split.
- [ ] **REQ-044 — Encoder and LoRA experiments.** Evaluate `Qwen3-Embedding-0.6B` and `+ LoRA` only as isolated experiments under the same split/manifest/label rules; train LoRA only on development split and record data version, adapter version, hyperparameters; never make adapter a dependency; if adopted, version it as part of the shared encoder; compare base, LoRA, and simpler baselines.
- [ ] **REQ-045 — Coverage, evidence, and group evaluation.** Evaluate candidate mode against exhaustive reference (missed positives, recall by stratum, false-negative examples; never only candidate-selected pairs); evaluate evidence spans vs adjudicated spans (span P/R/IoU, top-evidence contains copied passage, 100% offset/hash validity); test large common-source cohorts and permitted collaboration for overmerge/false high-risk; report review-capacity yield at realistic budgets.

## 12. Reproducibility and change control

- [x] **REQ-054 — Model Python scope.** Use Python only in `model/` for model definition, training, inference, and model evaluation (including learned classifiers); place other implementation outside `model/`. Manage `model/` as a native `uv` project: `uv_build` backend in `pyproject.toml`, committed `uv.lock`, project-local `.venv`, and `uv sync`/`uv run` workflows; use no alternative package manager. Verified: `uv lock`/`uv sync --locked` and `uv run --locked` public API imports passed with `uv_build` in `model/pyproject.toml` and project-local `.venv`.
