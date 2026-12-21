# Model Formal Evaluation Protocol and Report Input Specification

Status: role A protocol definition, version 1.0.0. Local verification uses the deterministic synthetic development fixture only. The authorized real-data evaluation is executed by B on the frozen package after the split freeze and custody record; this protocol does not claim those gates are complete. Internal document, English per root REQ-061.

Tracking: [model.task.md](model.task.md) REQ-041–REQ-045 and REQ-066. Model decisions: [decisions/m0-model-decisions.md](decisions/m0-model-decisions.md).

## 1. Inputs

The evaluator consumes, without mutating either structure:

- The unchanged six-field split exchange records: `example_id`, `left_id`, `right_id`, `label`, `split`, `source_group_id`.
- A companion metadata map keyed by `example_id`, separate from the exchange record, with `hard_negative_class` (optional among the six shared names), `synthetic` (boolean), and `adjudication_id` (string). When supplied it must cover every evaluated example.
- Raw model scores for the evaluated examples, either as frozen `raw_scores` keyed by `example_id`, or as a frozen scorer plus a content-derived `feature_provider`. The evaluator never fits or recalibrates.
- Optional strata assignments keyed by `example_id` with any of `modality`, `language`, `length`, `cohort_size`, `assignment_family`.
- Optional evidence inputs from Lead's frozen pipeline: predicted spans keyed by `example_id` as ordered `(side, start, end)` raw-byte half-open spans, adjudication gold spans with side, content hash, and raw offsets, plus an authorized content resolver returning submission bytes. Spans on both sides are zero-based half-open offsets into raw bytes; `content_hash` is the lowercase SHA-256 of those bytes.
- Optional coverage inputs: mode `exhaustive` or `candidate`, a coverage ledger, candidate evaluated pair IDs, exhaustive reference pair IDs, the split proof and manifest, and whether a pair is fully explained by shared-source or permitted-collaboration evidence.
- Optional ablation score maps keyed by `<family>:<variant>`.
- Optional frozen verifier provenance: encoder artifact id/SHA-256, fixture/dataset version, split proof.

Missing optional inputs are reported as `unavailable`, `unknown`, or `insufficient_data`; they are never imputed.

## 2. Split lock and non-refitting

- Training (`LinearTrainer.train`) accepts `train` records only; calibration fitting (`fit_calibrator`) accepts `calibration` records only; the evaluator targets one declared split per run.
- The evaluator never fits, selects, calibrates, or tunes thresholds. It uses frozen scores or calls a frozen scorer plus content-derived feature provider without modifying weights or calibration.
- A receives no locked-test content. B supplies the content resolver inside the evaluator run and receives the aggregate report; the report contains no submission text or identifiers that reveal content.

## 3. Targets and labels

- Positive ranking target: `copying_positive`. Other adjudicated labels are negatives for ranking.
- `uncertain` records are excluded from metric aggregation and counted as excluded.
- `shared_source_negative` and `permitted_collaboration_negative` are existing negative labels; when identified as fully explained, `Calibrator.calibrate(..., fully_explained=True)` returns `status=fully_explained` with no probability, interval, or band. Risk bands and thresholds remain core-owned; model calibration emits none.

## 4. Primary metrics and definitions

Given examples sorted by score descending with deterministic tie-break by `example_id` ascending:

- `average_precision`: mean precision at each positive rank; `pr_auc`: trapezoidal area of the precision-recall curve. Both are reported.
- `recall_at_k`: positives in the top K divided by all positives; default K is `review_budget_k` (10).
- `precision_at_capacity`: positives in the top `review_capacity` (default 10) divided by the number of evaluated slots.
- `recall_at_fixed_precision`: highest recall among ranks whose precision is at least `fixed_precision` (default 0.8); `None` if no such rank.
- `hard_negative_fpr`: per supplied hard-negative class, negatives at or above the capacity threshold divided by negatives of that class. The threshold is the score of the last pair in the top `review_capacity`.
- Group section: independent unit is `source_group_id`; groups with at least `min_group_size` usable records are large groups. `overmerge_false_high_risk_rate` is the fraction of negatives in large groups at or above the capacity threshold; `false_high_risk_rate` is reported for all negatives.
- Coverage section: in `candidate` mode the status is `incomplete_coverage`; recall of evaluated reference pairs is `unknown` without an exhaustive reference, otherwise `|candidate ∩ reference| / |reference|`. In `exhaustive` mode recall is marked `not_applicable`/exhaustive status. The supplied coverage ledger is retained.
- Evidence section: span match is greedy by IoU in descending order with deterministic tie-break; reported values include `span_precision`, `span_recall`, `mean_iou`, `offset_validity`, `hash_validity`, `offset_hash_validity`, and `top_evidence_contains_copied_passage_rate`. Every span offset must satisfy `0 <= start < end <= byte_length`; every supplied content hash must match SHA-256 of the raw bytes. Any invalid offset or hash makes evidence status `failed`; acceptance requires `offset_hash_validity = 1.0`.
- Synthetic accounting: counts and fraction of `synthetic=true` records, plus adjudication identifier count. Synthetic pairs are supplementary only.
- Compute cost: deterministic counters only (`examples_evaluated`, `examples_total`, bootstrap resample and metric evaluation counts, `ablations_evaluated`); no wall-clock or machine-dependent values.

## 5. Uncertainty and slices

- Confidence intervals are percentile cluster-bootstrap intervals by independent unit `source_group_id`: resample groups with replacement `bootstrap_resamples` times (default 200) with seed `20260101`, recompute the metric, and read the 2.5th/97.5th percentiles for a 95% interval (`confidence_level` 0.95).
- The seed, resample count, confidence level, review budget K, review capacity, fixed precision, and minimum group size are recorded in report provenance and configuration.
- Slices are computed for every supplied stratum name and value over `modality`, `language`, `length`, `cohort_size`, and `assignment_family` where present; each slice metric carries the same bootstrap intervals.

## 6. REQ-043 ablation registry

Configurations are named `<family>:<variant>`. Registered families and variants:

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

Each supplied configuration reports primary metrics and compute cost under the same split and label rule. Families absent from the supplied ablations are listed in `ablation_matrix_missing`; a primary effectiveness claim requires the complete matrix.

## 7. Report input specification and provenance

`ModelEvaluator.evaluate(examples, companion_metadata)` returns an `EvaluationReport` with these fields:

- `evaluator_version`, `split`, `dataset` (counts by split, by label, usable and uncertain-excluded counts), `label_definitions`, `split_provenance`.
- `metrics`: each primary metric as `MetricEstimate` with `value`, `ci_low`, `ci_high`, `n`, `status`.
- `slices`: stratum name to value to metric estimates; `hard_negative_fpr` by class.
- `calibration`: `not_configured`, or target, reference population, base rate, artifact id/SHA-256, stratum names, support counts, applicability domain, outcome status counts, and held-out quality (Brier, log loss, ECE with reliability bins and counts, interval coverage); risk band policy is explicitly core-owned.
- `evidence`, `groups`, `coverage`, `synthetic_accounting`, `ablations`, `ablation_matrix_missing`.
- `compute_cost` and `provenance` (evaluator version, bootstrap settings, scorer/calibrator/encoder artifact ids and SHA-256, fixture id, optional supplied provenance strings).

`EvaluationReport.to_dict()` is JSON-serializable and content-redacted.

## 8. Frozen handoff procedure

1. `uv run --locked python -m homework_model freeze` rebuilds artifacts from the synthetic development fixture and records expected hashes/scores in the fixture. This is a local reproducibility check only.
2. For a real authorized bundle, new versions of encoder/scorer/calibration artifacts are built from `train`/`calibration` only, never from `test`, and the manifest records artifact IDs/SHA-256, `uv.lock` SHA-256, Python requirement, seeds, tolerance, and calibration support/applicability.
3. `uv run --locked python -m homework_model debug` validates committed artifact hashes, deterministic recomputation, expected scores/probabilities, typed error codes, evidence validity, fully-explained handling, and order/symmetry invariants.
4. B receives the frozen package and executes the evaluator independently on the locked test bundle with B-supplied metadata, resolver, gold spans, strata, and split proof plus Lead-supplied frozen pipeline evidence/coverage/exhaustive reference.
5. Any change to encoder, preprocessing, chunking, scorer, features, calibration, or thresholds creates a new version and requires fresh independent evaluation.

## 9. Development candidate comparison and handoff verification

- `homework_model.selection.compare_candidates` compares registered `train`-only candidates (exact-hash and lexical-fuzzy baselines, stub/simple hashing encoder, frozen hashed shared encoder, chunked aggregation) using the same evaluator metrics and deterministic configuration. It never reads `calibration` or `test` records; the selection rule and limits are in [candidate-comparison-plan.md](candidate-comparison-plan.md). `reports/candidate-comparison.json` is synthetic development evidence only.
- `homework_model.handoff.verify_frozen_package` (CLI `python -m homework_model verify-handoff`) validates manifest schema, artifact file hashes and ids, evaluator version, numeric tolerance records, and the `uv.lock` SHA-256. Failures raise `ArtifactError` with stable codes; this verifies package integrity, not B's acceptance or a real-data evaluation.

## 10. Current limitations

- Local verification uses only `fixtures/development.json` (synthetic). There is no claim of real authorized data, locked-test evaluation, or final AE-13 evidence.
- Optional `Qwen3-Embedding-0.6B` and `+ LoRA` experiments are not run; they remain isolated optional configurations, never dependencies.
- The M2 Rust-led in-process PyO3 host and embedded parity record are owned by Lead and pending; `model/` exposes the same public Python functions for that call surface.
- Risk bands and threshold policy are core-owned; this protocol reports probabilities, intervals, and applicability only.
