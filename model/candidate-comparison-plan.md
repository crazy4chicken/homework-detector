# Model Candidate Comparison Plan (amended for updated spec)

Status: role A development plan, revised 2026-12-21 for the updated upstream spec. All candidate comparison outputs currently produced from the synthetic unit fixture are **unit/structural tests only**: they are not a pilot, effectiveness evidence, or a real model-selection decision. Real development measurements and model selection start only after the M2 formal split lock.

Tracking: [model.task.md](model.task.md), [evaluation-protocol.md](evaluation-protocol.md), [decisions/m0-model-decisions.md](decisions/m0-model-decisions.md).

## 1. Candidate set (planned experiment order)

Per the updated model and core specs:

| Order | Candidate | Notes |
| --- | --- | --- |
| 1 | `Qwen3-Embedding-0.6B` | First offline experiment; experiment candidate only, never a deployment dependency. Not installed or run in this repository snapshot. |
| 2 | `Qwen3-Embedding-0.6B + LoRA` | Optional isolated experiment; LoRA trains only on the `train`/development split; record data version, adapter version, hyperparameters, seeds and compute cost. Never a dependency. |
| baseline | Regularized logistic regression on fixed symmetric five features | `bilateral_min_coverage`, `max_char5_jaccard`, `max_cosine`, `robust_cohort_anomaly`, `missingness_flag`; missing values are represented by the missingness flag, never silently imputed. |
| simpler baselines | `exact_hash_baseline`, `lexical_fuzzy_baseline` | Exact-hash baseline and lexical/fuzzy baseline for the REQ-043 comparison matrix. |
| structural | `stub_simple_hashing_encoder`, frozen hashed-ngram shared encoder | Offline standalone/unit structural candidates only; not evidence of real effectiveness. |

Optional semantic candidates must follow the same split, manifest, seed and label rules. Core-owned chunks are 256 Unicode scalar values with overlap 64, batched 16 chunks at a time, ordered finite f32 vectors under one artifact for text/code/mixed.

## 2. Phase and split isolation

- No fitting, model selection, scorer/evaluator effectiveness outputs or development measurements occur before the M2 formal split lock and M0 approval. Synthetic unit outputs such as `reports/candidate-comparison.json` are explicitly structural/unit evidence and never pilot or effectiveness evidence.
- Once the M2 split is locked, development selection reads only `train`/development records and excludes `uncertain` and synthetic examples from fitting/selection denominators; calibration and locked `test` are never used for selection or tuning.
- Candidate comparison never reads `calibration` or `test` records; tests use synthetic unit fixtures and assert held-out records do not affect comparison output.

## 3. Metrics, configuration and selection rule

- Primary comparison metric: `average_precision` on the development split; also report `pr_auc`, per-assignment top-10 precision/recall macro-average, `recall_at_k`, `precision_at_capacity`, `recall_at_fixed_precision` (target precision 90% frozen on calibration/check), hard-negative FPR by class, slices, coverage context and deterministic compute cost.
- Uncertainty: cluster-bootstrap by `source_group_id` using 1000 draws and seed 42; fewer than 5 groups yields unavailable intervals and is reported.
- Selection rule: highest development-split `average_precision`; tie-break by recall at target precision, top-10 recall, top-10 precision, lower vector dimension, then candidate name. No threshold is tuned; thresholds/bands remain core-owned and calibration thresholds freeze only on held-out calibration/check.
- Deterministic cost counters: `pairs_scored`, `vector_dimension`, `bootstrap_resamples`; no wall-clock claims.

## 4. Commands and current output

```bash
cd model
uv run --locked python -m homework_model compare --output reports/candidate-comparison.json
uv run --locked python -m homework_model verify-handoff
```

`reports/candidate-comparison.json` is a synthetic unit/structural output only. Its previous `selected_candidate` is an internal unit-test artifact metric, not a real model selection claim. `reports/development-evaluation-report.json` is likewise a synthetic structural report example.

## 5. Exit evidence and limitations

- Verified on synthetic unit fixtures: candidate comparison determinism, train-only isolation, five-feature scorer boundary, typed failures and handoff verification (see model task tracker / 77 focused tests).
- Not verified or not run: M0 human approval, authorized real `train` split, M2 split lock, `Qwen3-Embedding-0.6B`/LoRA experiments, M3 selection, real-data metrics, B independent evaluation, CPython 3.12 embedded parity, and sign-off.
