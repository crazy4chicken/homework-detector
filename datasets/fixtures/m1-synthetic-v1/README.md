# m1-synthetic-v1 —— 纯合成开发夹具

状态：**仅用于开发，全部内容均为合成内容**。本夹具是为离线模型调试而创建的纯合成开发夹具，并非真实数据，也不能作为 M1/M2 验收证据。其中不包含任何真实学生作品。

每一行均为 `synthetic = true` 且 `split = train`。夹具中没有校准行或测试行。不得将本夹具作为有效性的唯一证据，不得将其报告为正式评估结果，也不得用于校准或阈值拟合。本夹具的用途是让 Python 模型项目能够通过 `uv` 独立开发和调试，无需构建 Rust。

## 文件

- `manifest.json` —— 夹具标识、生成来源、计数，以及生成产物的 SHA-256 哈希。
- `exchange.json` —— 仅包含保持不变的六字段 exchange 行：`example_id`、`left_id`、`right_id`、`label`、`split`、`source_group_id`。
- `companion_metadata.json` —— 以 `example_id` 为键的映射，包含 `hard_negative_class`（或 `null`）、`synthetic` 和 `adjudication_id`。
- `adjudications.json` —— 以 `adjudication_id` 为键的合成标注，包含带有原始 UTF-8 字节偏移和内容哈希的支撑片段。裁决者是生成器而非人工；这些记录并非针对真实作品的人工判断。
- `content_manifest.json` —— 列出生成文件及其路径、媒体类型、语言、内容 SHA-256、字节长度和 `synthetic = true`。
- `content/` —— 为本夹具生成的原始合成文本和代码。

## 使用模型 `uv` 工作流加载

在 `model/` 目录下执行 `uv sync --locked` 后运行：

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

## 重新生成与检查

在仓库根目录执行：

```text
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture -- --write
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture -- --check
```

生成器是确定性的：相同的生成器源码和场景表会产生相同的字节。`--check` 会将每个生成文件与已提交的夹具逐一比较，并报告多余或缺失的文件。
