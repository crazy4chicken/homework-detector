# Model Evaluation Protocol (Historical)

Status: historical internal protocol record, version 1.1.0 (amended 2026-12-22). Superseded in place; the original protocol is obsolete.

Current evaluation requirements are owned solely by [model.spec.md](model.spec.md) (REQ-041–REQ-045 and REQ-066). The compact package and its single `train`/`validation` split are owned by [datasets.spec.md](../datasets/datasets.spec.md); feature, evidence, and coverage semantics are owned by [core.spec.md](../core/core.spec.md). Implementation status is tracked in [model.task.md](model.task.md).

Retained historical evidence (synthetic unit fixtures only; no real-data, pilot, or effectiveness claim):

- Local verification used deterministic synthetic unit fixtures (`fixtures/development.json`); no real data was fitted or measured.
- 2026-12-22: `tests/test_formal_selection.py`, 22 passed, covering the then-proposed selection protocol later retired.
