# Model Candidate Comparison Plan (Historical)

Status: historical internal development plan (amended 2026-12-22, clarified 2026-12-23). Superseded in place; the original plan is obsolete.

Current comparison and selection requirements are owned solely by [model.spec.md](model.spec.md) (REQ-043–REQ-044); the compact package and grouped `train`/`validation` split are owned by [datasets.spec.md](../datasets/datasets.spec.md); feature, evidence, and coverage semantics are owned by [core.spec.md](../core/core.spec.md). Implementation status is tracked in [model.task.md](model.task.md).

Retained historical evidence (synthetic unit/structural fixtures only; not a pilot, effectiveness result, or model-selection decision):

- The optional offline `homework_model.pretrained` encoder adapter was merged in PR #23 and locally verified for encoder-only checks on one pinned `Qwen/Qwen3-Embedding-0.6B` snapshot (weights not committed); an exploratory encoder-only pass used the non-canonical development fixture in `datasets/fixtures/real-samples-v1/`.
- 2026-12-21 pre-update synthetic run: 88 focused tests, OK (candidate comparison determinism, train-only isolation, five-feature scorer boundary, typed failures, and handoff verification).
- 2026-12-22: `tests/test_formal_selection.py`, 22 passed (then-proposed selection protocol, later retired); `tests/test_lora_training.py` covered config boundaries and structural training/persistence on a tiny randomly initialized local snapshot plus the offline tokenizer, with no real data.
- The `compare` and `report` CLI stdout remain synthetic unit/structural fixtures generated on demand and not committed.
