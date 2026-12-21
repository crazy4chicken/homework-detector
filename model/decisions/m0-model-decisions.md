# M0 Model Decision Record (Role A)

Status: recorded by role A on 2026-12-21; joint confirmation by Lead and B is still required before experiments on authorized data. This record contains decisions only; it does not claim any data authorization, custody, approval, or evaluation result.

Scope: role A (`model/`) under [model.spec.md](../model.spec.md) and [architecture.spec.md](../../architecture.spec.md) REQ-062; execution tracking stays in [model.task.md](../model.task.md).

## 1. Candidate encoders and baselines

- Default shared encoder: a deterministic offline hashed n-gram encoder whose weights, tokenizer, preprocessing, pooling, and version live in a hash-pinned JSON artifact. Text, code, and mixed chunks use one encoder path and one artifact; no side-specific or pair-specific path exists. Every output vector component is finite and rounded to binary32 (`f32`).
- Simple/stub baseline: a minimal hashed encoder with pinned parameters that implements the same public boundary and artifact provenance and drives structural acceptance without network access.
- Optional experiments: `Qwen3-Embedding-0.6B` and `Qwen3-Embedding-0.6B + LoRA` are isolated experiment configurations only. They are not dependencies, are not installed in `model/`, and do not change the encoder boundary, lockfile, or core outputs. Any future adapter is versioned as part of the shared encoder.
- Baseline set for REQ-043: exact-hash baseline and lexical/fuzzy baseline are compared with whole-document pooling, chunked shared encoder, and all other registered ablation families under one split, manifest, and label rule.

## 2. Feature and metadata restrictions

- Declared scoring features are content-derived only: whole-document embedding cosine, chunk-pair maximum cosine, and character-trigram lexical Jaccard for the shipped development encoder. Names, domains (finite floats), and weights live in the scoring artifact.
- Identifiers, author keys, protected traits, timestamps, filenames, submission order, assignment IDs, and reviewer identity are never model features. `example_id` and `source_group_id` are used only for lookup, grouping, stratification, provenance, and independent-unit bootstrap.
- Features are evaluated by sorted feature name with compensated summation, so scoring is independent of mapping order.

## 3. Evaluation protocol

- Primary metrics: average precision (PR-AUC), PR-AUC, recall at review-budget K, precision at review capacity, recall at fixed precision, hard-negative false-positive rate per class, calibration quality (Brier, log loss, expected calibration error with bin counts, interval coverage), candidate coverage, evidence span precision/recall/IoU and offset/hash validity, group overmerge/false-high-risk, and deterministic compute-cost counters.
- Uncertainty: cluster bootstrap by independent unit `source_group_id`, fixed recorded seed `20260101`, 200 resamples unless the manifest records otherwise. The seed, resample count, capacity K, capacity budget, and fixed-precision target are part of the evaluation manifest.
- Slices and strata: modality, language, length, cohort-size regime, and assignment family where supplied; missing strata are reported as unavailable rather than guessed.
- Every aggregate metric is reported with its coverage status and slice context. Unknown/insufficient data is reported as `None` with an explicit status, never fabricated.
- No locked-test access: fitting, model selection, calibration, ablation choice, and threshold selection use only `train` and `calibration` splits. The evaluator consumes a declared split without refitting and returns only aggregate outputs and provenance.
- Synthetic pairs are supplementary only and are reported in `synthetic_accounting`; committed fixtures are deterministic synthetic development fixtures, never locked-test content.

## 4. REQ-043 ablation matrix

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

Each supplied ablation configuration reports primary metrics, slices where available, and compute cost under the same split. Missing families are reported in `ablation_matrix_missing`.

## 5. Split access and custody

- A may use `train` and `calibration` only after B records authorization and the split freeze; A never receives `test` content. B holds locked-test custody and supplies the companion metadata map, authorized content resolver, gold spans, strata, split proof, and manifest at evaluation time.
- A delivers frozen, hash-pinned artifacts and evaluator to B; B executes the independent locked-test evaluation. A receives aggregate report outputs only.
- Calibration is fitted on the independent `calibration` split only, with grouped held-out quality measurement by `source_group_id`. Fully explained shared-source and permitted-collaboration pairs receive no copying-positive band; that state is reported as `fully_explained` with no probability.

## 6. Standalone debug entry and embedded surface

- Standalone entry: `uv run python -m homework_model debug` from `model/` (also exposed as the `homework-model` console script). It invokes the same public `homework_model` library functions as production callers, reads the committed synthetic development fixture and local artifact files, requires no Rust build, Rust library, server, or network, and returns deterministic JSON plus a typed error code and numeric tolerance check.
- Embedded surface: the same public Python callables, with typed batches passed from a PyO3 host in memory`; Python declares no Rust dependency or build step. Local artifact and fixture files on disk are permitted.
- Numerical tolerance: binary32 component comparison tolerance `1e-6`; raw score comparison tolerance `1e-6`; probability comparison tolerance `1e-6`. Tolerance is recorded in the fixture/manifest and must be recorded in the M2 integration manifest.
- The fixture bundle carries typed inputs, expected hashes and scores, typed error codes, and the tolerance.

## 7. Artifact freeze

- Every artifact stores a pinned identifier and is addressed by SHA-256 of its canonical JSON bytes.
- Frozen package: encoder artifact, scoring artifact with feature declaration, calibration artifact with stratum support and applicability domain, evaluator version, dependency lock and runtime summary, seeds, formal evaluation protocol, ablation configurations, and report input specification.
- Any change to encoder, preprocessing, chunking, scorer, features, calibration, or thresholds creates a new version and invalidates affected claims; frozen artifacts are not edited in place.

## 8. Explicit open gates

- Joint M0 confirmation by Lead and B; B's authorized data scope, split freeze, custody record, and locked-test rules are still pending.
- No authorized real dataset was available during this recording; all local verification uses deterministic synthetic development fixtures only.
- Lead's in-process PyO3 host, core frozen pipeline evidence, and exhaustive reference are not available in `model/`; handoff and parity checks remain pending those inputs.
