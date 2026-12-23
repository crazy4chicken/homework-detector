# Model Task Tracker

Tracks implementation of [model.spec.md](model.spec.md). Requirements use stable `REQ-NNN` identifiers and are extended in place, never renumbered or reused. This tracker is a derived checklist and never overrides the specification.

**Legend:** `[x]` verified complete with short evidence · `[ ]` pending or incomplete, optionally annotated `Blocked: <reason>` · `In progress` allowed inline.

## Current implementation status

There is no formal `homework-model train` or `homework-model evaluate` CLI yet, and no real-data training, LoRA adaptation, model selection, or validation report exists. The repository currently contains:

- the native `uv` Python project and `homework_model` library with an optional offline pretrained encoder adapter, optional PEFT LoRA training/loading code, fixed-feature scorer and trainer, evaluator, old artifact-check/package/smoke/debug helpers, and calibration code from the superseded calibration contract;
- an old `train-development-package` path that trains a hashed-encoder linear scorer and writes a calibrator and calibration report; it is not formal training, does not call LoRA, and its calibration outputs are superseded;
- synthetic unit/structural tests and one micro random-initialized snapshot test path; no real `Qwen3-Embedding-0.6B` weights have been trained, evaluated, or selected in-repo.

The target behavior is the compact package contract (`manifest.json`, `train/pairs.jsonl` + `train/content/`, `validation/pairs.jsonl` + `validation/content/`), per-batch projection, paired-region residual-masked LoRA training, validation-only selection with both-class eligibility, raw-score-only artifacts, the four comparison arms, the deployed-model winner loader, frozen comparison evidence plus winner-only `evaluate`, and the Core validation metrics bridge defined in [model.spec.md](model.spec.md).

## Requirement checklist

### Shared encoder and training

- [x] **REQ-017 — Shared encoder.** Synthetic unit/structural tests verified that encoding preserves input order, chunk identifiers, exact dimension, finite binary32 values, and artifact provenance; one shared path covers text, code, and mixed content; LoRA adapter composition applies identically to all content and reloads offline on a micro snapshot. Evidence: prior synthetic run of `uv run --locked python -m unittest discover -s tests` (63 tests, OK, 2026-12-21) and `uv run --locked python -m homework_model debug` (exit 0); relevant modules include `test_encoder.py` and `test_lora_training.py`. Scope is synthetic boundary evidence only; real pretrained shared-package encoding is tracked under REQ-018/REQ-044.

- [ ] **REQ-018 — Pluggable, offline encoder; formal deployment encoder.**
  - [ ] Wire `train`/`evaluate` to load the local offline base snapshot (`data/qwen3-embedding-0.6b` by default) with the pinned `pretrained`/`lora` runtime; fail typed with no fallback when the snapshot or runtime is missing or network access would be required.
  - [ ] Implement the pinned environment contract: `model/.venv` from `uv sync --locked --extra lora` provides the CPython interpreter and installed `homework_model`; the embedded host enables its optional PyO3 feature, starts CPython from that configured `.venv` path, and imports the package offline with no package install, weight download, or alternate environment.
  - [ ] Record pinned base snapshot identity, tokenizer revision, preprocessing, pooling, dimension, and composed adapter identity/hash in `encoder.json` and `manifest.json`; keep resolved device and precision outside artifact hashes.
  - [ ] Verify real offline encoding invariants (order, chunk IDs, finite f32, dimension, provenance) and base/LoRA winner loading through the deployed-model loader; verify no hashing/stub encoder is reachable from formal CLI or artifacts.
  - [ ] Verify standalone-versus-embedded numerical parity within atol 1e-6 and rtol 1e-5 under matched hardware and resolved device, with exact identifiers, statuses, ordering, and error codes.
  - Blocked: local `Qwen3-Embedding-0.6B` snapshot files and pinned offline ML runtime packages must be present locally; no download is performed by the model. Current adapter code has only micro-snapshot structural evidence in `test_pretrained_encoder.py`.

### Features, scoring, and calibration replacement

- [ ] **REQ-029 — Feature and metadata restrictions.**
  - [ ] Align the Python standalone feature implementation exactly with `core/`'s frozen v1 extraction semantics and per-batch feature provider (normalization/chunking version, raw UTF-8 byte coverage, lexical chunk-pair Jaccard, maximum chunk cosine, robust cohort anomaly over per-batch disjoint nonfocal peers, and missingness), without redefining those numeric rules in the model.
  - [ ] Keep `max_cosine` unchanged as the true shared-encoder similarity feature; no semantic threshold, cutoff, or on-demand inspection output may alter model scores, ranking, coverage, or literal quality counts.
  - [ ] Ensure only the v1-compatible scorer accepts unavailable anomaly as the documented 0-plus-flag representation; every other missing required signal yields status `no_score` with a typed reason (never `not_evaluated`, zero, or low risk), and retrieval coverage stays separate from score coverage.
  - [ ] Verify Python-versus-Core feature parity on shared per-batch fixtures within tolerance, plus filename/order/timestamp invariance and missing-signal behavior.
  - Note: current `features.py` and its tests (`test_scoring_training.py`, `test_features_contract.py`) are synthetic; current Python whole-document coverage/Jaccard behavior is not yet aligned with Core's frozen v1 semantics and per-batch peer pool.

- [ ] **REQ-033 — Calibration superseded; raw scores and ordinal priority.**
  - [ ] Remove calibration, calibration reports, probabilities, and calibrator artifacts from formal `train`/`evaluate`, model artifacts, deployed-model loading, validation report, and user-facing README path; emit raw float scores and ordinal ranking only.
  - [ ] Ensure shared-source and permitted-collaboration negatives are never copying positive and fully explained pairs never receive copying-positive priority.
  - [ ] Verify `score` returns a raw float, artifacts contain no calibrator, and report/CLI outputs contain no probability or calibration fields.
  - Note: existing `calibration.py`, `test_calibration.py`, and `train-development-package` still write `calibrator.json`/`calibration_report.json`; these are superseded legacy development paths and must not remain on the formal CLI path or in formal artifacts.

### Evaluation and comparison

- [ ] **REQ-041 — Evaluation data.**
  - [ ] Implement a strict compact dataset reader/validator for `manifest.json`, `train/pairs.jsonl`, `train/content/`, `validation/pairs.jsonl`, and `validation/content/` under `../datasets/packages` using the datasets-owned validation rules; reject missing, extra, unknown, old, or legacy layouts, extra splits, `test`/calibration directories, path escapes, invalid spans, and digest/content mismatches with typed errors.
  - [ ] Require a usable real positive and a usable real negative in each split; reject a package that lacks either class in `train` or `validation` with `insufficient_split_classes` before fitting, matching the packager's pre-publication failure.
  - [ ] Implement the shared per-batch projection for standalone train/validation: one batch at a time with all of that batch's submission content including unlabeled peers and batch reference files; never pool same-assignment batches for features or peers; dataset `pair_id` maps to evaluation `example_id`; compared unordered pair keyed by batch and submission IDs with the Core native pair ID kept separate; resolve scoped file IDs, package-relative content paths, media types, and reference provenance before entering Core; keep labels, hard-negative classes, rationale, exclusions, and gold spans outside Core.
  - [ ] Exclude `uncertain` rows and missing/unreadable/malformed content from fitting and denominators with typed exclusion counts; report dataset composition, labels, exclusions, and split provenance.
  - [ ] Verify `train` fits only on `train` rows and selection/metrics use only `validation` rows; no report claims independent or unseen-data performance.
  - Blocked: a real compact package produced by `datasets/` is required for end-to-end acceptance; current tests target old `full`/`development_subset` schemas (`test_development_package.py`, `test_pilot_package.py`, `test_datasets_fixtures.py`).

- [ ] **REQ-042 — Primary metrics and error analysis.**
  - [ ] Implement the single validation evaluator/report computing AP over scored eligible labeled pairs only (step-wise grouped thresholds), precision and recall at top 10 pairs per assignment over scored eligible labels (macro over defined assignments, ties by ascending stable pair identifier, explicit denominators and `unavailable` reasons), and error analysis (scored false positives with hard-negative class, scored false negatives, separate `no_score`/`fully_explained`/`not_evaluated`/`uncertain`/excluded counts, retrieval coverage separately).
  - [ ] Fail selection with `insufficient_selection_classes` when scored eligible validation labels lack a positive class or a negative class; emit no winner or AP/top-10 claim in that case; report metrics `unavailable` rather than zero when a metric denominator is absent.
  - [ ] Emit raw scores only; remove probability, bootstrap-interval, subgroup-grid, target-precision-search, and calibration-quality obligations from the formal report.
  - [ ] Verify AP tie grouping, top-10 tie ordering, scored-eligible denominators, unscored/retrieval counts, both-class selection failure, and unavailable behavior on deterministic structural fixtures.
  - Note: existing `evaluation.py`, `test_evaluation.py`, and `test_ablation_scorers.py` implement older broader metrics and ablations; they are development leftovers, not the required validation report path.

- [ ] **REQ-043 — Comparison arms (replaces the mandatory ablation matrix).**
  - [ ] Implement the four-arm comparison in `train`: `frozen-base` + five-feature logistic scorer, `lora` + same scorer recipe, `exact-hash` baseline (shared raw UTF-8 file content SHA-256), and `lexical` baseline (maximum file-pair normalized string-similarity ratio, autojunk disabled).
  - [ ] Write all four arms on the same train/validation/per-batch protocol as frozen comparison evidence in `validation_report.json`; treat baselines as references only and fail the run when an arm cannot be evaluated.
  - [ ] Verify no primary claim is emitted without baseline comparison and that the old twelve-family ablation registry is neither required nor exported in formal artifacts.
  - Note: existing `ablations.py` and related tests belong to the superseded ablation matrix; they are not formal report requirements.

- [ ] **REQ-044 — Pretrained encoder, LoRA fine-tuning, and controlled selection.**
  - [ ] Implement per-file chunking with raw byte provenance under the Core-owned normalization/chunking version and paired-region LoRA supervision using the datasets-owned residual rule by reference (it excludes only complete reference-line matches and empty remaining text BEFORE chunking; never drop a whole chunk for partial/tiny lexical overlap): for each positive packaged correspondence, slice its left and right raw regions first, apply the residual mask independently to each slice, exclude the row with `positive_region_empty_residual` if either residual text is empty, then chunk only the remaining text and bind that correspondence's left/right residual chunk sets together with no cross-correspondence or cross-file union; one target-1 BCE term per valid correspondence on its own `10 × max_cosine` logit.
  - [ ] Apply the same datasets-owned residual rule per file to negative rows before chunking; exclude with `negative_empty_residual` if either side has empty residual text/chunk, otherwise chunk remaining text and compute one target-0 BCE term per valid negative row on `10 × max_cosine` over its residual chunk pairs; retain all three negative labels and hard-negative classes without dropping rows for reference-line overlap; mean the loss over all supervised terms; require at least one eligible train term of each class or fail `insufficient_training_classes`.
  - [ ] Use the fixed LoRA settings (PEFT `FEATURE_EXTRACTION` on `q_proj`, `k_proj`, `v_proj`, `o_proj`; rank 8, alpha 16, dropout 0; AdamW learning rate 1e-4, weight decay 0.01, 3 epochs, batch 4 terms, gradient accumulation 1, clip 1.0, similarity scale 10, seed 42, float32, deterministic; left-padded untruncated tokenization with last-valid-token L2 pooling; 16-chunk batches) on the resolved device with the base frozen.
  - [ ] Fit the matched five-feature logistic scorer on `train` features (Core v1 semantics, unchanged `max_cosine`) for each encoder arm; select the winner by `validation` AP over scored eligible labels, resolving exact ties by ascending stable candidate identifier (`frozen-base` before `lora`), failing `insufficient_selection_classes` if either class is unavailable; record data/base/adapter/hyperparameter/seed/runtime provenance. Preserve original unmodified content for all inference and validation feature extraction and scoring; training residual masking never applies at inference.
  - [ ] Verify slice-mask-chunk paired correspondence geometry (no cross-file/cross-correspondence match), no whole-chunk drop for partial lexical overlap, per-file residual masking for negatives, empty-residual exclusions, hard-negative negative supervision, exclusion of `uncertain`, both-class training/selection failures, AP-tie selection, original inference features unchanged, and absence of inner-validation/calibration/test splits.
  - Blocked: real base snapshot, offline runtime, and valid compact `datasets/` package are prerequisites for actual training/selection; current `lora.py`/`test_lora_training.py` only test pair-level all-chunk training on a micro random snapshot and implement neither paired-region residual-masked supervision nor CLI selection.

- [ ] **REQ-045 — Coverage, evidence, and status validation through the metrics API.**
  - [ ] Implement the `evaluate_core_outputs` library metrics operation consuming actual integrated `core/` validation output on the per-batch projection (pair statuses `evaluated`/`partial`/`not_evaluated` with `not_evaluated` unexamined only; score statuses `scored`/`no_score`/`fully_explained`; raw scores; evidence spans; coverage ledger; exhaustive reference) plus validation labels, hard-negative classes, exclusions, and gold spans kept outside Core; no new CLI and no simulated Core output.
  - [ ] Report coverage counts (scored, `no_score`, `fully_explained`, `not_evaluated` never low risk, retrieval coverage), AP over scored eligible labels with unscored counts separate, candidate recall with missed positives and `unknown` for incomplete reference, evidence span precision/recall/IoU with 100% offset/hash validity and top-evidence containment, and hard-negative/component false-positive counts; distinguish empty prediction from unavailable output.
  - [ ] Verify `not_evaluated` is never used for missing scores, compared-but-unscored pairs remain `no_score` and are not scored negatives, offsets/hashes fail closed, fully explained/shared-source pairs are not copying-positive, and the report shares the metric schema.
  - Blocked: an actual integrated Core validation run produced through the in-process PyO3 boundary is required for acceptance; existing evaluator evidence-span/coverage code has synthetic fixtures only.

### Artifacts and deployment

- [ ] **REQ-066 — Model artifacts, deployment loader, and rerunnable winner metrics.**
  - [ ] Implement atomic export of the strict artifacts directory: `manifest.json`, `encoder.json`, `scorer.json`, `adapter/` only for a LoRA winner, and `validation_report.json` as frozen four-arm comparison evidence; record configuration, identifiers/digests, hard hashes of all other files, frozen report digest, canonical winner-metrics digest, actual runtime/config identity (including `uv.lock`, runtime/package versions, feature contract, training/selection configuration, and machine selection protocol identifier/parameters/digest), and runtime/device evidence outside hashes; ship no losing scorers, discarded adapter, calibrator, or human Markdown documentation field; human Markdown docs are never read, required, or hashed at build, export, load, debug, verify, or evaluate time.
  - [ ] Implement the deployed-model loader from the same artifacts directory plus a separately supplied base snapshot, supporting both base and LoRA winners through one call and the embedded CPython surface used by `core/`/`server/` with `--model-dir`, `--base-model`, and `--device`; use the pinned `model/.venv` CPython path offline with the host's optional PyO3 feature, no package install/weight download/alternate environment; enforce strict layout and no base/hashing/device fallback.
  - [ ] Implement `train` and `evaluate` CLI commands with the specified flags/defaults/errors, atomic output, refusal of non-empty artifacts targets, and no partial artifacts; implement `evaluate` reloading ONLY the shipped winner and validation dataset through the single validation evaluator, verifying recomputed winner metrics against the manifest's recorded winner-metrics digest, writing a winner-only report to `--report` atomically, never recomputing losing arms/baselines, refitting, tuning, or mutating artifacts.
  - [ ] Verify export/load for both winner kinds, missing/unexpected/tampered/adapter-mismatch failures, frozen comparison evidence completeness, winner-only evaluate reproducibility under matched hardware/device and mismatch failure, device error non-fallback, pinned-environment offline loading, and Core/Server loading from the same artifacts directory.
  - Blocked: real compact package and Core/Server integration are required for end-to-end acceptance; existing old artifact-check helper and `test_handoff.py` only verify the old artifacts layout with calibrator.

- [x] **Focused task — Remove human Markdown documentation from training artifact identity and checks (REQ-066, REQ-018, REQ-054).** Final evidence from `model/`: `PYTHONPATH=tests uv run --locked --no-sync python -m unittest test_handoff test_debug_entry test_development_package test_formal_selection test_lora_training` passed all 87 in a single run after isolated Markdown-denying subprocess tests and path anchor fix. This verifies current fixture/export paths do not read, require, or hash Markdown docs, reject the legacy Markdown field without compatibility, and retain the current machine-config digest check; it makes no claim about the future formal `train`/`evaluate` artifact manifest or loader.

### Project placement and packaging

- [x] **REQ-054 — Python model subproject.** `model/pyproject.toml` declares `uv_build`; `model/uv.lock` and project-local `model/.venv` exist; `uv sync --locked` and `uv run --locked` public package import passed in prior verification (2026-12-22). All model implementation files remain Python under `model/`.

## Current test coverage and limitations

Existing test modules under `model/tests/` are synthetic structural evidence only and do not satisfy the pending acceptance above:

| Test modules | What they cover | Limitation |
| --- | --- | --- |
| `test_encoder.py`, `test_pretrained_encoder.py`, `test_lora_training.py` | Shared encoding invariants; micro random-initialized snapshot loading; LoRA forward/backward, deterministic run, save/reload offline; device policy checks | No real `Qwen3-Embedding-0.6B` weights or real-data LoRA; no slice-mask-chunk paired-correspondence supervision, per-file residual masking, empty-residual exclusions, or deployed winner loader |
| `test_scoring_training.py`, `test_features_contract.py`, `test_calibration.py`, `test_evaluation.py`, `test_ablation_scorers.py`, `test_exclusion_ledger.py` | Old five-feature/scorer/calibration/evaluator/ablation and exclusion code on synthetic fixtures | No Core v1 feature parity or per-batch peer pool; no scored-eligible AP/top-10 report or both-class selection failure; calibration/ablation expectations superseded |
| `test_debug_entry.py`, `test_selection.py`, `test_formal_selection.py`, `test_embedded_parity.py`, `test_handoff.py`, `test_smoke.py` | Synthetic debug/fixture paths, old selection/cost protocol, old artifact-check checks, old smoke, Python-only synthetic parity | No `train`/`evaluate` CLI, no new artifacts manifest, no frozen comparison vs winner-only evaluate split, no Core bridge metrics, no pinned `.venv` PyO3 import test |
| `test_development_package.py`, `test_pilot_package.py`, `test_datasets_fixtures.py` | Old `full`/`development_subset` package schemas and fixtures | Not the compact `manifest.json` + `train/`/`validation/` package |

No test currently exercises `homework-model train` or `homework-model evaluate`, reads a compact `../datasets/packages` package, applies the per-batch projection, trains paired-region residual-masked LoRA, rejects splits lacking either usable class, selects a base/LoRA winner on validation while reporting unscored/retrieval counts separately, exports/loads a deployed winner directory with frozen comparison evidence, or evaluates actual Core validation output with aligned statuses. No real-data metrics, LoRA run, or validation report exist; numerical outcomes remain pending until actually recorded.

## Prerequisites

- Local offline `Qwen3-Embedding-0.6B` snapshot with weights and tokenizer at `model/data/qwen3-embedding-0.6b` (or passed with `--base-model`), plus the pinned offline ML runtime via `uv sync --locked --extra lora` in `model/.venv`; the model never downloads weights or installs packages at runtime.
- A valid compact dataset package under `datasets/packages` produced by `datasets/` (`manifest.json`, `train/pairs.jsonl` + `train/content/`, `validation/pairs.jsonl` + `validation/content/`), with a usable real positive and a usable real negative in both splits, for end-to-end model runs; synthetic structural fixtures may cover unit paths only.
- Actual integrated Core per-batch validation output through the in-process PyO3 boundary for acceptance of `evaluate_core_outputs` and end-to-end winner loading.
