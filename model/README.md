# homework-model

`homework-model` 是作业查重系统中的 Python 模型子项目，定义共享模型边界的 `Protocol` 接口和不可变数据记录。当前范围仅包含接口与类型契约，不包含具体编码器权重、训练流程、推理实现或评估实现。

## 环境与依赖

本项目使用原生 `uv` 管理项目环境，构建后端为 `uv_build`，要求 Python >= 3.11，运行时依赖为空。请先进入 `model/` 目录再执行命令：

```bash
cd model
uv sync --locked
```

## 导入示例

在 `model/` 目录下通过 `uv run` 使用公开接口：

```bash
uv run python -c "import homework_model; print(homework_model.__all__)"
```

也可以在 Python 代码中显式导入：

```python
from homework_model import (
    Chunk,
    DatasetExample,
    Embedding,
    Encoder,
    EncodingResult,
    Evaluator,
    Label,
    MediaType,
    Scorer,
    Split,
    Trainer,
)
```

## 公开接口

- `Encoder.encode(chunks)`：输入有序的 `Chunk` 序列，每个 `Chunk` 包含 `chunk_id`、`text` 和 `media_type`（`text`、`code` 或 `mixed`）；返回 `EncodingResult`，其中按输入顺序给出 `Embedding`（`chunk_id`、`vector`），并附带固定的 `artifact_id` 与 `artifact_sha256`。
- `Scorer.score(features)`：输入 `Mapping[str, float]` 形式的命名特征，返回原始浮点分数，不包含校准概率。
- `Trainer.train(examples)`：仅使用 `DatasetExample` 中 `split` 为 `train` 的样本进行拟合，并返回对应模型。
- `Evaluator.evaluate(examples)`：在不重新拟合或调整阈值的前提下评估给定样本，并返回类型化评估报告。
- `DatasetExample`：数据集划分交换记录，字段为 `example_id`、`left_id`、`right_id`、`label`、`split` 和 `source_group_id`。
- `Label` / `Split`：分别定义规范标签本体与 `train`、`calibration`、`test` 三种数据集划分。

所有接口均为标准库 `Protocol`，调用方可以按结构实现；所有记录均为 `frozen` dataclass，创建后不可修改。
