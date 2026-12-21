# m1-synthetic-v1 - pure synthetic development fixture

Status: **development-only, all content synthetic**. This fixture was created under the
Lead/user-approved OD-04 decision recorded in
`datasets/decisions/M0-B1-authorized-data-custody-and-evaluation-protocol.md`.
It is not an authorization for real content and it contains no real student work.

Every row is `synthetic = true` and `split = train`. There are no calibration or test
rows. The fixture must never be the sole evidence of effectiveness, must not be
reported as a formal evaluation result, and must not be used for calibration or
threshold fitting. It exists so the Python model project can be developed and
debugged independently through `uv` without building Rust.

## Files

- `manifest.json` - fixture identity, approval, generation provenance, counts, and
  SHA-256 hashes of the generated artifacts.
- `exchange.json` - the unchanged six-field exchange rows only:
  `example_id`, `left_id`, `right_id`, `label`, `split`, `source_group_id`.
- `companion_metadata.json` - map keyed by `example_id` with
  `hard_negative_class` (or `null`), `synthetic`, and `adjudication_id`.
- `adjudications.json` - synthetic annotations keyed by `adjudication_id`,
  including supporting spans with raw UTF-8 byte offsets and content hashes.
  The adjudicator is the generator, not a human; these records are not human
  judgments about real work.
- `content_manifest.json` - generated files with path, media type, language,
  content SHA-256, byte length, and `synthetic = true`.
- `content/` - original synthetic text and code generated for this fixture.

## Loading with the model `uv` workflow

Run from `model/` after `uv sync --locked`:

```python
import json
from pathlib import Path

from homework_model import (
    CompanionMetadata,
    DatasetExample,
    HardNegativeClass,
    Label,
    Split,
)

fixture = Path("../datasets/fixtures/m1-synthetic-v1")
rows = json.loads((fixture / "exchange.json").read_text(encoding="utf-8"))["examples"]
examples = [
    DatasetExample(
        example_id=row["example_id"],
        left_id=row["left_id"],
        right_id=row["right_id"],
        label=Label(row["label"]),
        split=Split(row["split"]),
        source_group_id=row["source_group_id"],
    )
    for row in rows
]
raw_meta = json.loads(
    (fixture / "companion_metadata.json").read_text(encoding="utf-8")
)
companion = {
    example_id: CompanionMetadata(
        hard_negative_class=(
            HardNegativeClass(entry["hard_negative_class"])
            if entry["hard_negative_class"] is not None
            else None
        ),
        synthetic=entry["synthetic"],
        adjudication_id=entry["adjudication_id"],
    )
    for example_id, entry in raw_meta.items()
}
```

## Regenerating and checking

From the repository root:

```text
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture -- --write
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture -- --check
```

The generator is deterministic: the same generator source and scenario table
produce the same bytes. `--check` compares every generated file with the
committed fixture and reports extra or missing files.
