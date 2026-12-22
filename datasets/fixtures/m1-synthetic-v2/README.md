# m1-synthetic-v2 —— 扩展的纯合成开发夹具

状态：**仅用于开发，全部内容均为合成内容**。本补充夹具扩展了纯合成开发夹具，并非真实数据，也不能作为 M1/M2 验收证据。它不会替换或修改 `m1-synthetic-v1`。

每一行均为 `synthetic = true` 且 `split = train`。其中不包含真实提交，没有校准行或测试行，不包含锁定测试内容，也不提供解析器访问权限。不得将其作为有效性的唯一证据，不得报告为正式评估结果，也不得用于校准或阈值拟合。本夹具仅用于通过 `uv` 独立进行模型开发和调试，以及仅限开发阶段的结构检查。

## 相对于 m1-synthetic-v1 的新增内容

- 22 个新示例 / 44 个原创合成内容文件。
- 模态：文本、代码，以及 Markdown 与代码混合的示例。
- 语言：英语（`en`）、西班牙语（`es`）、简体中文（`zh-CN`）和日语（`ja`）。
- 边界情形：共享段落靠近末尾的长文本、长代码文件、极短的单句示例和微型函数示例、全文完全重复的一对示例，以及共享片段中包含多字节 UTF-8 标点或表情符号的示例。
- 为每个示例提供完整的合成 `strata.json` 标签（`modality`、`language`、`length_regime`、`cohort_size_regime`、`group_size_regime`、`assignment_family`）。这些标签是开发者为覆盖不同切片键而选择的，并不代表真实的 cohort 属性。

## 文件

- `manifest.json` —— 标识、生成来源、计数和哈希。
- `exchange.json` —— 仅包含保持不变的六字段 exchange 行：`example_id`、`left_id`、`right_id`、`label`、`split`、`source_group_id`。
- `companion_metadata.json` —— 以 `example_id` 为键的映射，包含 `hard_negative_class`（或 `null`）、`synthetic` 和 `adjudication_id`。
- `adjudications.json` —— 以 `adjudication_id` 为键的合成标注，包含带有原始 UTF-8 字节偏移的 gold 风格支撑片段。裁决者是生成器而非人工。
- `content_manifest.json` —— 列出生成文件及其路径、媒体类型、语言、内容 SHA-256、字节长度和 `synthetic = true`。
- `strata.json` —— 以 `example_id` 为键的逐示例合成切片标签。
- `content/` —— 原始的合成文本、代码和混合 Markdown 文件。

## 使用模型 `uv` 工作流加载

在 `model/` 目录下执行 `uv sync --locked` 后运行：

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

## 重新生成与检查

在仓库根目录执行：

```text
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --write
cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --check
```
