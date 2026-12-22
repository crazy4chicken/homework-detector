# M0-L1 Lead Decision Record — Contract, Transport, SDK, and Technical Handoff

Status: Lead M0-L1 record, 2026-12-21. Records fixed technical decisions; not an implementation claim. Supersedes the earlier M0-L1 conflict-flag section; technical decisions and sample direction are unchanged. The specification is authoritative. Owner: Lead (user). Refs: REQ-058, REQ-060, REQ-062 in [architecture.spec.md](../../architecture.spec.md); [core/core.spec.md](../core/core.spec.md); [core/core.task.md](../core/core.task.md).

## 1. Fixed contract, transport, SDK, and handoff

| Area | Fixed decision |
| --- | --- |
| HTTP/loopback baseline | Local loopback only; offline default; HTTP contract per [server.spec.md](../../server/server.spec.md). Fresh OpenAPI 3.1 via `utoipa` generated in memory per HTTP request to `GET /api/v1/openapi.json` and on CLI stdout only; no persisted or hand-maintained contract. Baseline: exactly two live operations (`GET /api/v1/health`, `GET /api/v1/openapi.json`) plus six contract-only declarations not mounted/served. Promotion only after M3-J1 freeze + explicit spec/version promotion approval + conformance, with version/mapping changes before availability-only promotion; then eight live retaining both original endpoints; no separate model endpoint. |
| SDK | No SDK selected. |
| Core-to-server handoff | Native Rust typed declarations consumed in memory; no file transport, no serialized IPC bridge; pure Rust domain interfaces standard-library-only, adapters may use needed dependencies. |
| Python model boundary | M0–M1: independently debuggable `uv` Python project, Python 3.11 or newer, no Rust build/binary/service. Rust-led direct in-process CPython embedding via PyO3 inside `core/` outside the pure Rust typed domain may be developed now against the concrete Python functions available in `model/`; M2 integrated smoke/acceptance still requires declared assignment/cohort inputs, matching artifacts, and parity evidence under pinned compatible CPython 3.12 for integrated demo/parity fixtures; interpreter and model loaded once and reused; typed in-memory exchange only; no subprocess, RPC, file, pipe, JSONL, or I/O bridge; local weight/data files allowed; no mock model, substitute evaluator, or substitute scores. |
| Parity | Same immutable revisions; ordered finite `f32` vectors; exact identifiers, statuses, and ranks; numeric/score parity within absolute tolerance `1e-6` and relative tolerance `1e-5`. |
| Integration batch contract | Chunk/call contract is pinned by A's record: 256 Unicode-scalar chunks with 64 overlap, 16 chunks per batch; tolerances above remain Lead-fixed. |

## 2. Hard limits and security baseline

- Hard per-run limits: **500 submissions**, **1 MiB decoded per file**, **32 MiB total decoded including shared sources**, **64 MiB server request**.
- Per-file isolation; aggregate excess rejected before acceptance; explicit secret-redacted failure; **never silent truncation**; excluded files are reported, never scored on a prefix.
- Loopback only; no third-party data; no telemetry; no external content egress; errors/diagnostics redact secrets, tokens, credentials, stack traces, and internal diagnostics; outputs advisory only.

## 3. Sample handling

- All datasets, samples, splits, fixtures, excerpts, and evidence are public data and may be stored in this public Git repository, including history and long-term redistribution, without approval, ledger, grant, custody, retention, or deletion gates; no time-limited internal copies are required.
- No dataset privacy restriction applies to public content, identifiers, hashes, excerpts, or evidence; credentials, tokens, and secrets are never committed.
- M1 uses one assignment and one cohort for same-assignment/cohort independent smoke only, not integrated.
- No implementation change, measured outcome, or delivery evidence is claimed by this record.

## 4. Stage gates (technical)

| Stage | Gate |
| --- | --- |
| M0 | Fixed technical decisions recorded and authoritative; early independent Rust unit work on tiny test bytes may proceed. |
| M1 | Same-assignment/cohort independent smoke only, not integrated; no mock model, substitute evaluator, or scores; real-data acceptance requires declared same-assignment/cohort inputs with exact assignment/cohort grouping keys. |
| M2 | Grouped split fixed before fitting; content resolver, six-field exchange, and companion metadata joined by opaque IDs; Rust-led PyO3 adapter may be developed now against available Python functions, while integrated smoke/acceptance requires declared assignment/cohort inputs, compatible matching artifacts, CPython 3.12 parity, no test tuning, and no claim of unseen data. |
| M3 | M3-J1 freeze of pipeline, thresholds, calibration, versions, and evaluation protocol with no dependency on completed evaluation; B executes independent test evaluation after freeze (draft M4, final M5). |
| M4 | Promotion of the six contract-only operations only after M3 + explicit server promotion approval and conformance; both original live endpoints retained; no separate model endpoint. |
| M5 | UI entry only after M4 promotion gate and explicit UI approval; independent evaluation report and rehearsal required to exit. |
| M6 | Two-run repeatable joint demo from documented commands; not production; evidence-based exit with separate full release gate unchanged. |

## 5. Technical handoff and crosslinks

- **A:** align [m0-model-decisions.md](../../model/decisions/m0-model-decisions.md) with the fixed items above (Python 3.11+ `uv`, pinned CPython 3.12, PyO3/in-memory only, parity `1e-6`/`1e-5`, exact IDs/statuses/ranks, ordered finite `f32`, chunk/batch contract); keep concrete Python functions/artifacts available for adapter development now, with M2 integrated acceptance still needing declared assignment/cohort inputs and parity evidence; no test tuning or claim of unseen data.
- **B:** provide one assignment/cohort for M1, the grouped split fixed before M2 fitting, the six-field split exchange and companion metadata (including the connected-component ID for bootstrap outside the six-field exchange), and independent test evaluation after the M3-J1 freeze (draft M4, final M5); crosslinks: [datasets.spec.md](../../datasets/datasets.spec.md), [datasets.task.md](../../datasets/datasets.task.md).
- **Lead:** owns this record, core/server/web integration, M4 promotion and M5 UI approvals, and the separate full release gate; this record itself makes no data publication or code/spec change.
