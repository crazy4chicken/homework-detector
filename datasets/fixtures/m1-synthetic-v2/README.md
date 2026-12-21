# m1-synthetic-v2 - expanded pure synthetic development fixture

Status: **development-only, all content synthetic**. This fixture was created for
the Lead/user's OD-04 follow-up selection of option 1: expand the pure synthetic
development fixture. It is a supplementary fixture to `m1-synthetic-v1` and does
not replace or modify it.

Every row is `synthetic = true` and `split = train`. There are no real
submissions, no calibration or test rows, no locked-test content, and no resolver
access. It must never be the sole evidence of effectiveness, must not be reported
as a formal evaluation result, and must not be used for calibration or threshold
fitting. It exists only for standalone `uv` model development/debugging and
development-only structural checks.

## What is new relative to m1-synthetic-v1

- 22 new examples / 44 original generated content files.
- Modalities: text, code, and mixed Markdown-with-code examples.
- Languages: English (`en`), Spanish (`es`), Simplified Chinese (`zh-CN`), and
  Japanese (`ja`).
- Boundary cases: a long text with its shared paragraph near the end, long code
  files, very short single-sentence and tiny-function examples, an exact-duplicate
  full-content pair, and multibyte UTF-8 punctuation/emoji inside a shared span.
- Complete synthetic `strata.json` tags for every example (`modality`, `language`,
  `length_regime`, `cohort_size_regime`, `group_size_regime`, `assignment_family`).
  These tags are developer labels chosen to exercise slice keys; they are not
  real cohort properties.

## Files

- `manifest.json` - identity, approval, generation provenance, counts, hashes.
- `exchange.json` - the unchanged six-field exchange rows only:
  `example_id`, `left_id`, `right_id`, `label`, `split`, `source_group_id`.
- `companion_metadata.json` - map keyed by `example_id` with
  `hard_negative_class` (or `null`), `synthetic`, and `adjudication_id`.
- `adjudications.json` - synthetic annotations keyed by `adjudication_id`,
  including gold-style supporting spans with raw UTF-8 byte offsets. The
  adjudicator is the generator, not a human.
- `content_manifest.json` - generated files with path, media type, language,
  content SHA-256, byte length, and `synthetic = true`.
- `strata.json` - per-example synthetic slice tags keyed by `example_id`.
- `content/` - original synthetic text, code, and mixed Markdown files.

## Loading with the model `uv` workflow

Run from `model/` after `uv sync --locked`:

```python
import json
from pathlib import Path

from homework_model import CompanionMetadata, DatasetExample, HardNegativeClass, Label, Split

fixture = Path("../datasets/fixtures/m1-synthetic-v2")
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
raw_meta = json.loads((fixture / "companion_metadata.json").read_text(encoding="utf-8"))
companion = {
    key: CompanionMetadata(
        hard_negative_class=(
            HardNegativeClass(value["hard_negative_class"])
            if value["hard_negative_class"] is not None
            else None
        ),
        synthetic=value["synthetic"],
        adjudication_id=value["adjudication_id"],
    )
    for key, value in raw_meta.items()
}
strata = json.loads((fixture / "strata.json").read_text(encoding="utf-8"))
```

## Regenerating and checking

From the repository root:

```text
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --write
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --check
```
