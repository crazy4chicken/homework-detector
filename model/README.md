# homework-model

`homework-model` 是作业查重系统中的 Python 模型子项目，提供共享编码器边界、原始浮点打分、训练与校准生命周期、评估器，以及可独立运行的离线调试入口。

当前实现只使用 `fixtures/development.json` 中的**确定性合成开发夹具**进行本地验证，不包含真实学生内容，也不包含锁定测试数据；`test` 划分的合成样例仅用于验证评估器接口，不代表 B 的独立正式评估或任何真实数据结论。`Qwen3-Embedding-0.6B` 与 `+ LoRA` 仅为可选实验方向，当前未运行、未依赖，也不会影响默认编码器。

## 环境与依赖

本项目使用原生 `uv` 管理环境，构建后端为 `uv_build`，要求 Python >= 3.11，运行时依赖为空。请先进入 `model/` 目录再执行命令：

```bash
cd model
uv sync --locked
```

## 快速验证

在 `model/` 目录下运行独立离线调试入口：

```bash
uv run --locked python -m homework_model debug
```

也可以使用安装的脚本名：

```bash
uv run --locked homework-model debug
```

调试入口只读取本地夹具和本地产物文件，不需要 Rust 构建、Rust 库、服务进程或网络；它调用与生产调用方相同的公开 `homework_model` 库函数，返回确定性 JSON，并在全部检查通过时退出码为 `0`。检查内容覆盖：

- 冻结产物的哈希校验与从夹具重新计算的确定性一致性；
- 编码相似度、原始分数、校准概率的期望值与容差；
- 类型化错误码（非法 `media_type`、重复 `chunk_id`、未知/缺失/非有限特征、训练或校准划分越界）；
- 合成测试划分上的评估报告摘要、完全解释对的校准状态、证据偏移与哈希有效性；
- 输入顺序保持、单编码器对称性与可复现性。

运行聚焦测试：

```bash
uv run --locked python -m unittest discover -s tests
```

其他可重复的离线命令：

```bash
uv run --locked python -m homework_model compare --output reports/candidate-comparison.json
uv run --locked python -m homework_model verify-handoff
uv run --locked python -m homework_model report --output reports/development-evaluation-report.json
```

- `compare` 只在 `train` 划分上比较候选编码器与基线，按训练集指标选择候选；不读取 `calibration`/`test` 记录，也不声称真实模型选择结论。详见 `candidate-comparison-plan.md`。
- `verify-handoff` 校验冻结清单、三个产物文件的内容哈希与 ID、评估器版本、容差记录以及 `uv.lock` 摘要是否一致。
- `report` 仅在合成测试划分上生成完整 `EvaluationReport` JSON，用于检查评估器输出字段与可序列化性，不是正式评估报告。

## 目录与冻结产物

- `src/homework_model/`：公开接口与实现
  - `boundary.py`：`Chunk`、`Embedding`、`EncodingResult`、`Encoder`、`Scorer` 等类型化边界
  - `encoders.py`：离线的共享哈希 n-gram 编码器与 `simple_encoder()`
  - `features.py`：仅由内容派生的声明特征
  - `scoring.py`：`LinearScorer` 原始浮点打分
  - `training.py`：只在 `train` 划分上拟合的 `LinearTrainer`
  - `calibration.py`：只在 `calibration` 划分上拟合的 `fit_calibrator` 与 `Calibrator`
  - `evaluation.py`：`ModelEvaluator`、`EvaluationReport`、指标/切片/置信区间/证据与消融注册表
  - `selection.py`：只在 `train` 划分上运行确定性候选编码器/基线对比
  - `handoff.py`：冻结产物清单、哈希、评估器版本、容差与锁文件校验
  - `debug.py`、`__main__.py`：独立离线调试入口与产物重建
- `artifacts/`：冻结产物，均按规范化 JSON 字节的 SHA-256 固定
  - `encoder.json`：共享编码器配置（词/字符 n-gram、归一化、池化、维度、版本）
  - `scorer.json`：线性原始评分器的特征声明、权重与偏置
  - `calibrator.json`：Platt 校准参数、分层支持计数、适用范围
  - `manifest.json`：产物 ID、SHA-256、种子、容差、`uv.lock` 摘要与评估器版本
- `fixtures/development.json`：确定性合成开发夹具，含输入、同伴元数据、分层、证据跨度、类型化错误期望、分数与概率期望
- `reports/candidate-comparison.json`：合成开发夹具上的候选对比输出（仅合成证据，不代表真实模型选择）
- `reports/development-evaluation-report.json`：合成测试划分上的完整评估报告示例（仅用于验证输出结构）
- `decisions/m0-model-decisions.md`：A 侧 M0 决策记录（待 Lead 与 B 联合确认）
- `candidate-comparison-plan.md`：候选对比计划、选择规则、无测试泄露约束与限制
- `evaluation-protocol.md`：正式评估协议与报告输入规范（内部文档，英文）

重新生成冻结产物与夹具期望（仅在确认夹具变化需要新版本时使用）：

```bash
uv run --locked python -m homework_model freeze
```

## 公开接口

- `simple_encoder()`：固定参数的最简离线共享编码器，用于结构性验收；`load_encoder(path)` 加载带哈希的正式编码器产物。`encode(chunks)` 接受有序 `Chunk` 序列（`chunk_id`、`text`、`media_type` 为 `text`/`code`/`mixed`），按输入顺序返回 `EncodingResult`，每个向量分量均为有限 IEEE 754 binary32 值，并附带 `artifact_id` 与 `artifact_sha256`。文本、代码和混合内容使用同一编码路径与同一产物。
- `extract_pair_features(encoder, left_text, right_text, media_type=...)`：只根据内容计算声明的特征；`LinearScorer.score(features)` 接收唯一命名、有限数值的特征映射，返回原始 `float` 分数，不包含概率或校准声明；特征名与评分顺序无关，未知、缺失、非有限特征会被拒绝。
- `LinearTrainer(features_by_example, config=...).train(examples)`：只接受 `train` 划分，拒绝 `calibration`、`test` 与 `uncertain`；返回带产物溯源的冻结 `LinearScorer`。
- `fit_calibrator(examples, scores, strata=..., min_stratum_support=...)`：只接受 `calibration` 划分，返回 `Calibrator` 与 `CalibrationReport`。报告包含分层支持计数、适用范围、分组留出评估的 Brier、log loss、带分箱计数的 ECE 与区间覆盖率。`Calibrator.calibrate(raw_score, stratum=..., fully_explained=...)` 返回：
  - `status="calibrated"`：带目标、概率、区间、支持计数与适用范围的校准结果；
  - `status="uncalibrated"`：原始分数或分层超出适用范围，`probability` 为 `None`；
  - `status="fully_explained"`：完全解释的共享来源或允许协作对，不输出概率或复制阳性风险带。
  - 风险带与阈值策略由 `core/` 拥有，模型侧不输出风险带。
- `ModelEvaluator(scorer=..., calibrator=..., context=EvaluationContext(...), config=EvaluationConfig(...)).evaluate(examples, companion_metadata=None)`：返回 `EvaluationReport`，包含数据集构成、指标与按 `source_group_id` 的聚类 bootstrap 置信区间、分层切片、按类别难负例误报率、校准质量、证据跨度指标、群组误合并指标、覆盖率/召回状态、合成样例计入、消融配置结果与缺失族、确定性计算开销与来源信息。评估器不重新拟合、不调阈值、不修改输入。
- `CompanionMetadata`：与六字段 `DatasetExample` 交换记录分离的同伴元数据，按 `example_id` 传入，含 `hard_negative_class`（六个共享名称之一或 `None`）、`synthetic` 与 `adjudication_id`。
- 类型化错误均继承 `ModelError` 并带有稳定 `code` 与不含内容的 `message`，便于 PyO3 宿主原样传播到 Rust 侧 `ModelError`。

## 独立调试入口与嵌入式调用面

独立入口只从 `model/` 通过 `uv run` 运行，不引入任何 Rust 依赖或构建步骤。M2 的 Rust 宿主通过 PyO3 在进程内直接调用同一组公开 Python 函数，以内存中的类型化批次传入数据并复用已加载的编码器/模型；本子项目不实现、也不假定 HTTP、子进程、RPC、文件或管道路由作为模型交换边界。独立入口与嵌入式路径的一致性容差为 `1e-6`（编码余弦、原始分数、校准概率），记录在夹具与清单中；嵌入式 PyO3 对等性检查由 Lead 的宿主侧完成，当前尚未执行。

## 正式评估交接

正式评估由 B 在锁定测试集的托管下独立执行。此前序步骤尚未完成时，不应把本地合成夹具的调试结果、任何数值或“通过”输出当作真实数据上的正式评估、最终报告或 AE-13 证据。评估器需要 B 提供不变更的六字段交换记录、同伴元数据、经授权的内容解析器、带内容哈希与原始字节偏移的裁决金标准跨度、分层、拆分证明，以及 Lead 冻结的流水线证据/覆盖与穷尽参考对；详见 `evaluation-protocol.md`。

## 当前限制

- 没有真实授权数据或锁定测试集；所有验证仅为确定性合成夹具上的行为验证。
- 正式校准、真实候选/穷尽评估、全部 12 族消融的同划分运行和最终报告仍需 B 的评估包与 Lead 的冻结流水线输入，追踪状态保留在 `model.task.md`。
- 未运行可选的 `Qwen3-Embedding-0.6B` / `+ LoRA` 实验；它们不是依赖，移除或替换实验适配器不影响默认编码器边界。
