# Model Formal Evaluation Protocol and Report Input Specification

Status: role A protocol definition, version 1.1.0 (revised for the updated upstream spec). Local verification uses deterministic synthetic unit fixtures only. Authorized real-data evaluation is executed by B on the frozen package after the M3-J1 freeze and custody record; this protocol makes no real-data, pilot, effectiveness or sign-off claim.

Tracking: [model.task.md](model.task.md) REQ-041–REQ-045 and REQ-066. Decisions: [decisions/m0-model-decisions.md](decisions/m0-model-decisions.md).

## 1. Inputs

The evaluator consumes, without mutating them:

- Unchanged six-field split exchange records: `example_id`, `left_id`, `right_id`, `label`, `split`, `source_group_id`.
- Companion metadata keyed by `example_id`, separate from the exchange: `hard_negative_class` (optional among the six shared names), `synthetic` (boolean), `adjudication_id` (string). When supplied it must cover every evaluated example; missing or conflicting entries raise typed redacted errors.
- Raw frozen scores keyed by `example_id`, or a frozen scorer plus a content-derived feature provider. The evaluator never fits, calibrates or tunes thresholds.
- Optional `strata` keyed by `example_id` (`modality`, `language`, `length`, `cohort_size`, `assignment_family`, group-size regime), optional `assignments` (assignment identifier per example for top-10 per-assignment metrics), optional `canonical_pair_ids` (stable pair ID tie-breaker fallback `example_id`), optional `fully_explained_ids`.
- Optional evidence inputs: ordered predicted spans `(side, start, end)` as raw-byte half-open offsets, adjudication gold spans with side, content hash and offsets, and an authorized content resolver returning immutable UTF-8 bytes. Resolver errors raise typed redacted codes (`resolver_failed`, `invalid_resolver_content`, `invalid_utf8`, `content_hash_mismatch`); invalid offsets or hashes fail acceptance and are never counted as valid.
- Optional coverage inputs: mode `exhaustive`/`candidate`/`unknown`, coverage ledger, candidate evaluated IDs, exhaustive reference IDs, split proof.
- Optional ablation score maps keyed by `<family>:<variant>`.

Missing optional inputs are reported as `unavailable`, `unknown` or `insufficient_data`; they are never imputed.

## 2. Split lock, exclusions and non-refitting

- `LinearTrainer.train` accepts `train` records only; `fit_calibrator` accepts `calibration` records only (with B's `calibration_part` fit/check assignment); the evaluator targets one declared split per run and raises `split_lock_violation` otherwise.
- The evaluator never fits, selects, calibrates or tunes thresholds. It uses frozen scores or calls a frozen scorer and content-derived feature provider without modifying weights or calibration.
- Training and calibration exclude `uncertain` from fitting and from positive/negative metric denominators; synthetic examples are excluded from calibration and test (development-only). Uncertain counts and synthetic-test exclusion counts are reported separately/typed.
- Duplicate `example_id` is rejected; invalid/missing/conflicting companion metadata and invalid strata raise typed redacted codes. Invalid or unresolvable gold spans/offsets/hashes raise typed errors or are reported as exclusion/failure and can never count as valid.
- A receives no locked-test content. B supplies the resolver inside the evaluator run; the report contains no submission text, excerpts, content hashes or offsets.

## 3. Targets and labels

- Positive ranking target: `copying_positive`. Other adjudicated labels are negatives for ranking; `uncertain` is excluded and counted.
- `shared_source_negative` and `permitted_collaboration_negative` are negative labels; fully explained pairs get no copying-positive band. Risk bands and thresholds are core-owned; model calibration emits no band.

## 4. Metrics, ties, denominators and unavailable cases

Rows are ordered by score descending; equal scores rank by stable canonical pair ID (fallback `example_id`) for top-K metrics. PR curves group equal-score thresholds without splitting ties: AP is the sum of `(recall_i - recall_prev) * precision_i` over distinct thresholds, and PR-AUC is the trapezoidal area over the grouped precision-recall points.

- `average_precision` (AP) and `pr_auc` (PR-AUC).
- `precision_at_k_per_assignment` / `recall_at_k_per_assignment`: per-assignment precision/recall at top K (default 10) pairs; macro-averaged over assignments with a defined denominator. An assignment with fewer than 10 eligible pairs uses all eligible pairs and its denominator is its eligible count; recall is unavailable when an assignment has no eligible positives; precision is unavailable with no eligible pairs. Unavailable values are never zero.
- `recall_at_k` (review budget K), `precision_at_capacity`, `recall_at_fixed_precision` (target precision 90% by default; threshold frozen on held-out calibration/check data only, never test). If the 90% target cannot be achieved with required support and quality on held-out calibration, recall is reported unavailable and the evaluation falls back to AP, top-10 precision/recall and ordinal uncalibrated output; if calibration achieves the target but test precision misses it, the achieved precision/recall are reported and the target is marked unmet without retuning. This is separate from core's calibrated risk output.
- `hard_negative_fpr`: per supplied hard-negative class, negatives at or above the capacity threshold divided by negatives of that class.
- Group section: independent unit `source_group_id`; large groups (`min_group_size` usable records) overmerge/false-high-risk rate of negatives at or above capacity threshold; overall false-high-risk rate; counts.
- Coverage section: `candidate` mode reports `incomplete_coverage` and recall is `unknown` without an exhaustive reference, otherwise `|candidate ∩ reference| / |reference|`; `exhaustive` reports exhaustive status; supplied coverage ledger is retained; unevaluated pairs are never low risk.
- Evidence section: greedy IoU matching in deterministic order; reports `span_precision`, `span_recall`, `mean_iou`, `offset_validity`, `hash_validity`, `offset_hash_validity`, `top_evidence_contains_copied_passage_rate`; every span offset must satisfy `0 <= start < end <= byte_length`, content bytes must be valid UTF-8, and content hashes must match. Any invalid offset or hash makes evidence status `failed`; acceptance requires `offset_hash_validity = 1.0`.
- Synthetic accounting: counts/fraction of synthetic records and adjudication identifier count; synthetic test examples are excluded from metric denominators and reported separately.
- Compute cost: deterministic counters only (`examples_evaluated`, `examples_total`, bootstrap draws and metric evaluations, `ablations_evaluated`); no wall-clock values.

## 5. Uncertainty and slices

- Confidence intervals are 95% percentile cluster-bootstrap intervals by independent unit `source_group_id`, with **1000 draws and seed 42** by default.
- Fewer than 5 independent groups yields an unavailable interval (`status=ci_unavailable`, `ci_low=None`, `ci_high=None`). Each estimate reports `bootstrap_draws` and `valid_draws`; draws lacking metric support are counted and reported.
- Slices are computed per supplied stratum name/value (`modality`, `language`, `length`, `cohort_size`, `assignment_family`, group-size regime); absent tags are reported unavailable rather than guessed. Every aggregate metric is shown with coverage status and slice context.

## 6. Calibration lifecycle and quality rule

- B divides calibration groups independently into `fit` and `check` partitions with no group crossing; `calibration_part` is supplied separately and exchange split remains `calibration`.
- Platt scaling is fitted only on the calibration `fit` partition. A support stratum (each supplied `name=value` cell plus `global`) is supported only when BOTH fit and check partitions have at least 20 adjudicated positives, 20 negatives and 5 independent groups. Otherwise it is ordinal `uncalibrated` only, with the reason recorded in `support_records`.
- Held-out check quality reports reliability bins with counts, Brier, log loss, ECE with bin counts, interval coverage and the constant base-rate predictor reference. The default frozen validation rule requires check Brier and log loss no worse than the constant base-rate predictor and every quality metric to carry bin/support counts; failure demotes the stratum to ordinal `uncalibrated` only.
- `Calibrator.calibrate(raw_score, stratum=..., fully_explained=...)` returns `calibrated` with probability/interval/support only for supported in-domain strata and scores inside the calibration range; unsupported or out-of-range inputs return `uncalibrated` with probability `None`; fully explained pairs return `fully_explained` with no probability, interval or band. Risk bands remain core-owned.

## 7. REQ-043 ablation registry

Configurations are named `<family>:<variant>`:

| Family | Variants |
| --- | --- |
| `exact_hash_baseline` | `default` |
| `lexical_fuzzy_baseline` | `default` |
| `whole_document_pooling` | `default` |
| `chunked_shared_encoder` | `default` |
| `cohort_normalization` | `off`, `on` |
| `normalization_view_variants` | `default`, `alternate` |
| `chunk_size_overlap_variants` | `small`, `large_overlap` |
| `aggregation` | `top_1`, `coverage_top_k` |
| `common_source_handling` | `off`, `on` |
| `evaluation_mode` | `candidate`, `exhaustive` |
| `small_cohort_fallback` | `off`, `on` |
| `calibration` | `off`, `on` |

Each supplied configuration reports primary metrics and compute cost under the same split and label rule; missing families are reported in `ablation_matrix_missing`. Real same-split ablation results require B's evaluation bundle and Lead's frozen pipeline. Synthetic `compare` / `report` stdout is unit/structural output only (generated on demand, not committed), never pilot or effectiveness evidence or a pre-M2 model selection claim. Invalid evaluation inputs can be classified into typed exclusion counts with `validate_evaluation_inputs` (missing/unreadable/non-UTF-8/hash-mismatch content, resolver failure, missing/conflicting metadata, duplicate example_id, invalid strata, split-lock); callers merge these through `EvaluationContext.input_exclusions` and reports carry zero-initialized `exclusions` counts.

## 8. Report input specification and provenance

`ModelEvaluator.evaluate(examples, companion_metadata)` returns `EvaluationReport` with: `evaluator_version`, `split`, `dataset` (composition, usable, uncertain/synthetic exclusion counts), `label_definitions`, `split_provenance`, `metrics` (`MetricEstimate`: value, ci_low, ci_high, n, status, bootstrap_draws, valid_draws), `slices`, `hard_negative_fpr`, `calibration` (target, population, base rate, artifact id/SHA-256, support records, applicability, quality, supported/unsupported strata, outcome counts), `evidence`, `groups`, `coverage`, `synthetic_accounting`, `ablations`, `ablation_matrix_missing`, `compute_cost`, `provenance` (evaluator version, bootstrap settings, artifact ids/SHA-256, fixture id, target precision), `exclusions`, and `precision_target` (target precision, recall at target, `met` / `target_unmet` / `unavailable_on_calibration` / `unavailable` status, `fallback_to` fields, and `fallback_output` = `ordinal_uncalibrated_only` when calibration cannot achieve the target). `to_dict()` is JSON-serializable and content-redacted.

## 9. Frozen handoff procedure and M1 boundary

1. M1 is independent acceptance only: actual Python encoder smoke/inference may run only on B-authorized real same-assignment/cohort pilot data after M0 and pilot approval, recording structural correctness, latency and memory only; no scorer/evaluator outputs, effectiveness metrics, fitting or selection. A's standalone read-only `PilotPackageResolver` validates the datasets v1 package contract (authorization cohort/assignment scope, author_key, digest manifest required artifacts/entries, package identity, path safety, UTF-8, hash/length, grant/retention) with typed redacted errors and is distinct from B's locked evaluation resolver. `homework_model.smoke` / `smoke` CLI performs the standalone structural encoder smoke with 256-scalar/64-overlap/16-chunk batching, structural checks, latency and peak memory only.
2. M2 locks the formal split before fitting; PyO3 integration starts only after A delivers the actual corresponding Python function. CPython 3.12 is pinned for integrated demo/parity fixtures; parity requires atol 1e-6, rtol 1e-5 and exact IDs/statuses/ranks/errors. Core-owned chunks are 256 Unicode scalars with overlap 64, batched 16 at a time, ordered finite f32 vectors.
3. `uv run --locked python -m homework_model freeze` rebuilds synthetic artifacts and records expected hashes/scores in the unit fixture. This is a local reproducibility check only; the real frozen package is built only from authorized `train`/`calibration` data after the M2 lock, and freezes at M3/joint-freeze-J1 with B custody ready.
4. `uv run --locked python -m homework_model debug` validates committed artifact hashes, deterministic recomputation, expected scores, typed error codes (including resolver content/metadata/duplicate/split-lock failures), fully-explained handling and order/symmetry invariants. `verify_frozen_package` validates manifest schema, artifact hashes/ids, evaluator version, tolerances, `uv.lock` SHA-256, evaluation protocol SHA-256, ablation family registry, seeds, evaluation configuration defaults and required provenance fields.
5. B receives the frozen package and runs blinded formal evaluation only after freeze (draft M4, final M5) with B-supplied metadata, resolver, gold spans, strata, split proof and Lead frozen pipeline evidence/coverage/exhaustive reference. Any change creates a new version and requires fresh independent evaluation.

## 10. Current limitations

- Local verification uses only synthetic unit fixtures (`fixtures/development.json`); no authorized real data, locked-test evaluation, pilot, effectiveness evidence or AE-13 evidence is claimed.
- `Qwen3-Embedding-0.6B` first offline experiment and optional `+ LoRA` are not run; optional experiments remain isolated and never dependencies.
- The M2 Rust-led in-process PyO3 host, CPython 3.12 parity record and integrated real pipeline are owned by Lead and pending; `model/` exposes the same public Python functions for that call surface.
- Real calibration support (fit/check 20/20/5) and real formal metrics require B's authorized package; synthetic support counts do not satisfy pilot or effectiveness acceptance.
- Risk bands and threshold policy are core-owned; this protocol emits probabilities, intervals, applicability and review evidence only.
