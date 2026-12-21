# M0 Model Decision Record (Role A) — revised for the updated spec

Status: revised draft recorded by role A on 2026-12-21 against the updated architecture/model specs. Human M0 approval, Lead approval and B authorization/data-rights/split-policy confirmation remain open; this record is not an approval and no authorized-data run has occurred.

Scope: role A (`model/`) under [model.spec.md](../model.spec.md) and [architecture.spec.md](../../architecture.spec.md) REQ-062. Tracking: [model.task.md](../model.task.md).

## 1. Phase boundary and approval gates

- M0 human approval and the recorded decision record are required before any experimental run or authorized pilot. No approval, data right, custody record, effectiveness result or sign-off is claimed here.
- M1 is independent per-owner acceptance only, with no integrated pilot and no mock model, substitute evaluator or substitute scores. A may run only actual encoder smoke/inference on B-authorized real same-assignment/cohort pilot data after M0 and pilot approval, recording structural correctness (chunk IDs/order, expected dimensions, finite f32 values, provenance, typed failures), latency and memory; no scorer/evaluator outputs, effectiveness metrics, fitting or model selection are produced at M1.
- Development measurements, training, calibration fitting, model selection and ablations start only after M2 locks the formal split. The formal split is locked before any fitting or threshold selection; locked `test` never reaches A.
- M2 PyO3 integration starts only after A delivers the actual corresponding Python function and Lead owns the in-process host. It uses the same typed in-memory API with no HTTP, subprocess, file, pipe, JSONL or other IO/IPC bridge, reuses loaded weights, and records parity at atol 1e-6 and rtol 1e-5 with exact identifiers, statuses, ranks and typed error codes.
- M3/joint-freeze-J1 freezes pipeline, protocol, artifacts, ablations and thresholds with B locked-test custody ready and without depending on completed evaluation. Only after that freeze does B run blinded formal evaluation, draft at M4 and final at M5, with no locked-test tuning. M6 is a two-run repeatable demo, not production.

## 2. Candidate encoders, baselines and features

- The first offline experiment is `Qwen3-Embedding-0.6B` (experiment candidate, never a deployment dependency). Optional LoRA remains isolated and development-only, trained only on `train`/development data with data version, adapter version, hyperparameters and seeds recorded. Neither is installed or run here; the default remains a pluggable anonymous encoding interface with pinned artifacts.
- The regression baseline is regularized logistic regression on the fixed symmetric five-feature set: `bilateral_min_coverage`, `max_char5_jaccard` (character 5-gram Jaccard), `max_cosine` (maximum embedding cosine), `robust_cohort_anomaly`, and `missingness_flag`. Unavailable values are represented by the missingness flag, never silently zeroed or imputed. Feature names are unique and scoring is order-independent.
- `model/` ships a deterministic offline hashed-ngram shared encoder artifact for standalone/unit verification, and a simple/stub encoder that satisfies structural acceptance; neither is evidence of real-data effectiveness and no mock model or substitute scores are used in authorized runs.
- Chunk/call contract for integration: core-owned chunks of 256 Unicode scalar values with overlap 64, in deterministic batches of 16 chunks, ordered finite f32 vectors under one artifact for text, code and mixed content. Python is at least 3.11 with uv; integrated demo/parity fixtures pin compatible CPython 3.12.

## 3. Feature and metadata restrictions

- Predictive features derive from content and declared task context only. Identifiers, author keys, protected traits, timestamps, filenames, submission order, assignment IDs and reviewer identity are never model features. Identifiers/timestamps are used only for grouping, stratification, calibration scope and audit.
- Features are accumulated by sorted feature name with compensated summation; the result must be independent of mapping order and must reject unknown, missing, duplicate-declaration and non-finite features with stable typed codes and redacted messages.
- Companion metadata travels separately from the unchanged six-field exchange and is keyed by `example_id`: `hard_negative_class` (optional among the six shared names), `synthetic`, `adjudication_id`, plus supplied strata and `calibration_part` for calibration rows. Conflicting metadata (for example a hard-negative class on a copying-positive or uncertain exchange row) raises `conflicting_companion_metadata`.

## 4. Evaluation protocol defaults

- Primary metrics: average precision (AP/PR-AUC), precision and recall at top 10 pairs per assignment (macro-averaged over assignments with a defined denominator), recall at target precision 90% (threshold frozen on held-out calibration/check data only, never test), precision at capacity, recall at fixed precision, hard-negative false-positive rate by class, calibration quality (Brier, log loss, expected calibration error with bin counts, interval coverage), candidate coverage, evidence span precision/recall/IoU and offset/hash validity, group overmerge/false-high-risk, and deterministic compute-cost counters.
- Tie and denominator rules: equal scores rank by stable canonical pair ID for top-K metrics (fallback to `example_id` where a canonical ID is not supplied); PR curves group equal-score thresholds without splitting ties. An assignment with fewer than 10 eligible pairs uses all eligible pairs and reports its denominator. Recall is unavailable when a group or stratum has no eligible positives and is excluded from the macro-average with contributing counts reported; precision is unavailable with no eligible pairs; unavailable metrics are never shown as zero.
- Uncertainty: 95% cluster-bootstrap percentile intervals over independent groups (`source_group_id`) with 1000 draws and seed 42. Fewer than 5 independent groups yields an unavailable interval; draws lacking metric support are counted and reported per metric (`bootstrap_draws`, `valid_draws`).
- Exclusions: `uncertain` examples are excluded from fitting and from positive/negative metric denominators and reported separately; synthetic examples are excluded from calibration and test (development-only) and accounted separately; `not_evaluated` or candidate-missing pairs are excluded from denominators, reported in coverage and never labelled low risk. Typed exclusion counts cover missing/unreadable/non-UTF-8/hash-mismatched content, resolver failure, missing or conflicting companion metadata, duplicate `example_id`, invalid strata, and split-lock violations. Invalid/unresolvable gold spans, offsets or content hashes are recorded as exclusions or typed errors and can never count as valid; offset/hash validity must be 100%.
- Synthetic fixtures are small inline unit/structural fixtures only; they are never a pilot, effectiveness evidence, or locked-test data.
- Slices and strata: modality, language, length bucket, cohort-size regime, assignment family, group-size regime where supplied; absent tags are reported as unavailable, not guessed. Every aggregate metric is shown with coverage status and slice context.

## 5. Calibration lifecycle

- B divides calibration groups independently into `fit` and `check` partitions with no group crossing; the exchange `split` value remains `calibration`, with `calibration_part` supplied separately.
- Platt scaling is fitted only on the calibration `fit` partition. Each support stratum (modality, language, length bucket, cohort-size regime, assignment family) requires at least 20 adjudicated positives, 20 negatives, and 5 independent groups in EACH of the fit and check partitions before numeric calibrated risk is emitted; otherwise that stratum emits ordinal `uncalibrated` only. Blocked or unsupported strata are recorded honestly.
- A validation quality rule is frozen before fitting. The default minimal rule is that held-out check Brier and log loss must be no worse than a constant base-rate predictor and every quality metric carries bin/support counts (reliability bins, Brier, log loss, ECE with bin counts, interval coverage); failure demotes the stratum to ordinal `uncalibrated` only.
- Fully explained shared-source and permitted-collaboration pairs return `status=fully_explained` with no probability, interval or copying-positive band. Risk bands and thresholds remain core-owned; model calibration emits no band.
- Synthetic examples, uncertain labels and missing/conflicting metadata are excluded from calibration fitting/checking and reported as exclusion counts.

## 6. Ablation matrix

The evaluator registers twelve families; variants are named `<family>:<variant>`:

1. `exact_hash_baseline`
2. `lexical_fuzzy_baseline`
3. `whole_document_pooling`
4. `chunked_shared_encoder`
5. `cohort_normalization` (`off`, `on`)
6. `normalization_view_variants` (`default`, `alternate`)
7. `chunk_size_overlap_variants` (`small`, `large_overlap`)
8. `aggregation` (`top_1`, `coverage_top_k`)
9. `common_source_handling` (`off`, `on`)
10. `evaluation_mode` (`candidate`, `exhaustive`)
11. `small_cohort_fallback` (`off`, `on`)
12. `calibration` (`off`, `on`)

Each supplied configuration reports primary metrics, relevant slices and compute cost under the same split; missing families are reported in `ablation_matrix_missing`. Real same-split ablation runs require B's evaluation bundle and Lead's frozen pipeline; synthetic candidate comparison outputs are unit/structural tests only and do not constitute a pre-M2 model selection.

## 7. M1 read-only pilot resolver and debug entry

- Standalone entry: `uv run python -m homework_model debug` from `model/` (also `homework-model debug`). It reads committed deterministic synthetic unit fixtures and local artifact files, requires no Rust build, Rust library, server or network, and uses the same public `homework_model` library functions as production callers.
- `PilotPackageResolver` is A's standalone read-only Python resolver for B's datasets v1 authorized pilot package. It reads only granted package-relative canonical files, rejects ungranted, missing, path-escaping, malformed, invalid UTF-8, length-mismatched and hash-mismatched inputs with typed redacted codes, honors grant/authorization/retention checks, and never writes or accesses the network. It is distinct from B's locked evaluation resolver.
- Executable fixture failure paths cover invalid media type, duplicate/invalid chunk IDs, unknown/missing/non-finite and duplicate-declared features, calibration split-lock violations, artifact hash mismatch, missing/conflicting companion metadata, duplicate `example_id`, split-lock violation, resolve-time hash mismatch and non-UTF-8 content; unit fixtures also cover ungranted, path-escaping, missing, malformed and oversized pilot files. Messages are redacted and carry no raw content or identifiers.
- Tolerance: binary32 vector comparison 1e-6; score/probability comparison 1e-6; standalone/embedded parity tolerance is atol 1e-6 and rtol 1e-5 with exact IDs/statuses/ranks/error codes. Integrated parity fixtures pin CPython 3.12.

## 8. Artifact freeze and handoff

- Every artifact stores a pinned identifier and is addressed by SHA-256 of its canonical JSON bytes. The frozen package contains encoder, scoring artifact with feature declaration, calibration artifact with support/applicability/quality, evaluator version, dependency lock/environment summary, seeds, formal evaluation protocol and report input specification, and the ablation/baseline configurations.
- Freeze occurs at M3/joint-freeze-J1 with B's custody ready and does not depend on completed evaluation. Only after freeze does B run blinded formal evaluation (draft M4, final M5). Any change to encoder, preprocessing, chunking, candidate policy, scorer, features, calibration or thresholds creates a new version and invalidates affected claims.
- `verify_frozen_package` validates manifest schema, artifact hashes/ids, evaluator version, recorded tolerance and `uv.lock` SHA-256. It verifies package integrity, not B acceptance or real-data evaluation.

## 9. Explicit open gates

- Human M0 approval and Lead/B joint confirmation; B's authorized real data scope, approved retention expiry, split freeze, custody record and locked-test rules are still pending.
- No authorized real dataset was available during this record; all local verification uses deterministic synthetic unit fixtures only and makes no pilot or effectiveness claim.
- Optional `Qwen3-Embedding-0.6B` / LoRA experiments are not run; Lead's PyO3 host, CPython 3.12 parity run, core pipeline/exhaustive reference, real ablations, B independent evaluation and A/B/Lead sign-off remain pending.
