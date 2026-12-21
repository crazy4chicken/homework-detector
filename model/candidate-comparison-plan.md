# Model Candidate Comparison Plan

Status: role A development selection plan, version 1.0.0. Implemented and verified against the deterministic synthetic development fixture only. This is not a real-data model selection or a formal evaluation claim; authorized `train` data from B is still required for any real candidate decision.

Tracking: [model.task.md](model.task.md) M1 candidate comparison task; [evaluation-protocol.md](evaluation-protocol.md); [decisions/m0-model-decisions.md](decisions/m0-model-decisions.md).

## 1. Candidate set

Encoders and baselines compared by `homework_model.selection.compare_candidates`:

| Candidate | Kind | Description |
| --- | --- | --- |
| `exact_hash_baseline` | baseline | Exact raw UTF-8 SHA-256 equality (1.0 equal, 0.0 otherwise). |
| `lexical_fuzzy_baseline` | baseline | `difflib.SequenceMatcher` ratio over NFKC-casefold-whitespace normalized text. |
| `stub_simple_hashing_encoder` | encoder | Pinned simple/stub hashing encoder artifact, whole-document embedding cosine. |
| `hashed_ngram_shared_encoder` | encoder | Frozen offline hashed n-gram shared encoder artifact, whole-document embedding cosine. |
| `hashed_ngram_chunked_encoder` | encoder | Same frozen shared encoder, maximum chunk-pair cosine aggregation. |

Optional candidates `Qwen3-Embedding-0.6B` and `Qwen3-Embedding-0.6B + LoRA` remain isolated experiment configurations and are not downloaded, installed, run, or required by this plan. If run later under authorized development data, they must follow the same split, manifest, seed, and label rules and must not become dependencies; LoRA trains on the development split only.

## 2. Selection data and split isolation

- Candidate comparison reads `split == train` records only and excludes `uncertain` labels.
- Calibration and test records are never scored, read for features, or used to set selection metrics. `tests/test_selection.py` verifies that removing or altering non-train records leaves every candidate metric and the selection unchanged.
- No threshold is tuned; candidate selection only ranks candidates by their train-split ranking metrics. Calibration and formal evaluation remain separate stages.

## 3. Selection metrics, configuration, and rule

- Primary comparison metric: `average_precision` (PR-AUC family) from `ModelEvaluator` on the `train` split with declared strata and companion metadata.
- Reported alongside: `pr_auc`, `recall_at_k`, `precision_at_capacity`, `recall_at_fixed_precision`, with cluster-bootstrap CIs by `source_group_id`.
- Deterministic configuration: `bootstrap_resamples=50`, `bootstrap_seed=20260101`, `review_budget_k=10`, `review_capacity=10`, `fixed_precision=0.8`, `confidence_level=0.95`.
- Selection rule: highest train-split `average_precision`; tie-break by higher `recall_at_k`, then higher `precision_at_capacity`, then lower vector dimension, then candidate name.
- Deterministic compute-cost counters: `pairs_scored`, `vector_dimension`, `bootstrap_resamples`; no wall-clock claims.

## 4. Output and provenance

`schema=homework-model.candidate-comparison/1` records `fixture_id`, `synthetic`, `split=train`, the selection rule, evaluation configuration, and for each candidate: name, kind, description, vector dimension, encoder artifact id/SHA-256 (when applicable), per-metric value/CI/n/status, compute cost, and status. It records the selected candidate and explicit limitations.

Commands:

```bash
cd model
uv run --locked python -m homework_model compare --output reports/candidate-comparison.json
uv run --locked python -m homework_model verify-handoff
```

The committed [reports/candidate-comparison.json](reports/candidate-comparison.json) is synthetic development evidence only. On the current synthetic fixture the exact-hash baseline has the highest train-split average precision; this fixture result is not evidence about real submissions and does not establish any model choice for production.

## 5. Exit evidence and limitations

- Verified: 60 focused `unittest` tests pass, including candidate comparison determinism and train-only isolation; `debug` fixture checks pass.
- Not verified or not run: real authorized `train` data comparison, optional Qwen/LoRA experiments, calibration/test threshold decisions, real-data formal report, B independent locked-test evaluation, and joint sign-off.
