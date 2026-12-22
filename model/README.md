# homework-model

`homework-model` 是作业查重系统中的 Python 模型子项目，提供共享编码器边界、原始浮点打分、训练与校准生命周期、评估器，以及可独立运行的离线调试入口。

当前仓库只附带 `fixtures/development.json` 中的**确定性合成单元夹具**与合成产物，用于本地结构验证，不是 pilot 或效果证据。A 侧包路径只读消费 B 提供的本地包目录：`smoke --package <package-dir>` 对同作业/cohort 样例包运行 M1 结构编码 smoke/inference，只记录结构检查，不产生 scorer/evaluator 输出、效果指标、拟合或模型选择；`train-development-package --package <development-subset-dir> --artifacts <out-dir>` 读取只含 `train`/`calibration` 的 `development_subset` 包，训练 scorer、仅在 calibration `fit` 上拟合 Platt 校准，并在互不交叉的 `check` 上评估质量与选择目标精确率阈值，写出新产物。两条路径按 `manifest.json` 的 assignment/cohort scope 与摘要校验。仓库不附带真实公开数据包或锁定测试集；合成夹具与合成产物不替代真实包结果，也不构成正式评估或效果证据。M4 显式服务提升审批与 M5 显式 UI 审批仍是下游产品门。`Qwen3-Embedding-0.6B` 是第一个离线实验候选（仍不是部署依赖），`+ LoRA` 仅可作为隔离实验；当前均未运行。Rust PyO3 适配器已可在进程内调用已有公开 Python 函数，合成夹具上的 CPython 3.12 / PyO3 检查已完成；真实集成 smoke/parity 仍需 B 输入与兼容真实产物，Python-only 夹具结果不能证明真实数据 parity。

## 环境与依赖

本项目使用原生 `uv` 管理环境，构建后端为 `uv_build`，要求 Python >= 3.11，集成 demo/parity 夹具固定兼容 CPython 3.12，运行时依赖为空。请先进入 `model/` 目录再执行命令：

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

调试入口只读取本地夹具和本地产物文件，不需要 Rust 构建、Rust 库、服务进程或网络；它调用与生产调用方相同的公开 `homework_model` 库函数，返回确定性 JSON，并在全部检查通过时退出码为 `0`。检查覆盖：

- 冻结产物的哈希校验与从夹具重新计算的确定性一致性；
- 编码相似度、原始分数、校准概率的期望值与容差；
- 类型化错误码（非法 `media_type`、重复/空 `chunk_id`、未知/缺失/非有限特征、训练或校准划分越界、缺失/冲突同伴元数据、重复 `example_id`、`split_lock_violation`、resolver 内容哈希不匹配、非 UTF-8 内容）；
- 合成单元夹具上的评估报告摘要、完全解释对的校准状态、证据偏移与哈希有效性；
- 输入顺序保持、单编码器对称性与可复现性。

运行聚焦测试：

```bash
uv run --locked python -m unittest discover -s tests
```

其他可重复的离线命令：

```bash
uv run --locked python -m homework_model compare
uv run --locked python -m homework_model verify-handoff --artifacts <out-dir>
uv run --locked python -m homework_model report
uv run --locked python -m homework_model smoke --package <pilot-package-dir>
uv run --locked python -m homework_model train-development-package --package <development-subset-dir> --artifacts <out-dir>
```

- `compare` 读取夹具全部行，但只在 `train` 划分上评分与比较候选编码器/基线；输出仅为合成单元结构证据，不构成 M2 split lock 之前的开发测量或真实模型选择。
- `verify-handoff --artifacts <out-dir>` 校验该冻结目录的清单、`encoder.json`/`scorer.json`/`calibrator.json` 三个产物文件的哈希与 ID、评估器版本、容差记录以及 `uv.lock` 摘要；不校验 `calibration_report.json` 绑定，通过也不表示校准或阈值可用。报告绑定需用 `load_calibration_report` 或 `load_verified_calibration` 单独校验。
- `report` 仅在合成单元夹具上生成完整 `EvaluationReport` JSON，用于检查评估器输出字段与可序列化性，不是正式评估报告。
- `smoke` 仅对 B 提供的范围受控 pilot 包做 M1 结构编码 smoke/inference：按 256 Unicode scalar / overlap 64 分块并截到内容末尾、16 chunks 一批，用真实共享编码器产物记录 chunk ID/顺序、有限 f32、维度、provenance、延迟与内存；它会解析 manifest 中声明的全部文件，因此不得对包含 held-out 或 `test` 数据的包运行，不输出 scorer/evaluator 指标、拟合或模型选择结果。
- `train-development-package` 只接受 `package_kind: "development_subset"` 的只读包，读取 `exchange.json` 的 `train`/`calibration` 行、`companion_metadata.json`（含 `component_id`、stratum、calibration partition）与 `content_manifest.json` 的原始 UTF-8 内容，训练 scorer，仅在 calibration `fit` 上拟合 Platt 校准，并在互不交叉的 `check` 上评估质量与选择目标精确率阈值；拒绝任何 test 行或 split proof/test key，不读取 test 标签、gold spans 或内容。该入口是正式训练/校准路径，独立于会读取合成 test 期望的 `freeze` 调试入口；该命令写出 `encoder.json`、`scorer.json`、`calibrator.json`、`calibration_report.json` 与 `manifest.json` 到 `--artifacts`，标准输出返回 `ok`、`package_id`、`artifacts_dir`、`scorer_artifact_id`、`calibrator_artifact_id`、`calibration_quality_status`、`supported_strata` 与 `unsupported_strata`。

## 目录与冻结产物

- `src/homework_model/`：公开接口与实现
  - `boundary.py`：`Chunk`、`Embedding`、`EncodingResult`、`Encoder`、`Scorer` 等类型化边界
  - `encoders.py`：离线的共享哈希 n-gram 编码器与 `simple_encoder()`
  - `features.py`：五个固定对称内容特征：`bilateral_min_coverage`、`max_char5_jaccard`、`max_cosine`、`robust_cohort_anomaly`、`missingness_flag`
  - `scoring.py`：`LinearScorer` 原始浮点打分
  - `training.py`：只在 `train` 划分上拟合的 `LinearTrainer`（带正则的 logistic 回归）
  - `calibration.py`：按 B 的 `fit`/`check` 分区拟合与质量检查的 Platt 校准、分层支持规则与 `Calibrator`
  - `evaluation.py`：`ModelEvaluator`、`EvaluationReport`、指标/切片/聚类 bootstrap/证据/排除与消融注册表
  - `selection.py`：只在 `train` 划分上运行确定性候选编码器/基线对比（合成单元结构验证）
  - `pilot_package.py`：A 侧只读 M1 pilot 包解析器（trimmed datasets v1 的 `DatasetScope` 契约，带类型化错误）
  - `development_package.py`：`development_subset` 包摄入、校验与只读 train/calibration 训练校准入口
  - `smoke.py`：M1 结构编码 smoke runner（只读包内文件、真实编码器 artifact、无评分/评估）
  - `handoff.py`：冻结产物清单、哈希、评估器版本、容差与锁文件校验
  - `debug.py`、`__main__.py`：独立离线调试入口与产物重建
- `artifacts/`：冻结产物，均按规范化 JSON 字节的 SHA-256 固定
  - `encoder.json`：共享编码器配置（词/字符 n-gram、归一化、池化、维度、版本）
  - `scorer.json`：线性原始评分器的五个对称特征声明、权重与偏置
  - `calibrator.json`：Platt 校准参数、`support_records`（fit/check 正负例与独立组计数）与适用范围；质量状态与目标精确率阈值不在该文件中，由 `train-development-package` 写入独立的 `calibration_report.json`。
  - `manifest.json`：产物 ID、SHA-256、种子、容差、`uv.lock` 摘要、评估器版本与 `parity_python: 3.12`
- `train-development-package --artifacts <out-dir>` 的输出目录包含 `encoder.json`、`scorer.json`、`calibrator.json`、`calibration_report.json` 与 `manifest.json`；`calibration_report.json` 记录校准质量状态、支持与不支持分层及其摘要绑定。
- `fixtures/development.json`：确定性合成单元夹具，含输入、同伴元数据、分层、`assignments`、`calibration_parts`、证据跨度、类型化错误期望、分数与概率期望
- `decisions/m0-model-decisions.md`：按更新后规格与已批准契约修订的 A 侧 M0 决策记录
- `candidate-comparison-plan.md`：修订后的候选对比计划、相位边界与限制
- `evaluation-protocol.md`：修订后的正式评估协议与报告输入规范（内部文档，英文）

重新生成冻结产物与夹具期望（仅在确认合成单元夹具变化需要新版本时使用）：

```bash
uv run --locked python -m homework_model freeze
```

## 公开接口

- `simple_encoder()` / `load_encoder(path)`：固定共享编码器边界。`encode(chunks)` 接受有序 `Chunk` 序列（`chunk_id`、`text`、`media_type` 为 `text`/`code`/`mixed`），按输入顺序返回 `EncodingResult`，向量分量为有限 IEEE 754 binary32 值，并附带 `artifact_id` 与 `artifact_sha256`。文本、代码和混合内容使用同一编码路径与同一产物。
- `extract_pair_features(encoder, left_text, right_text, media_type=..., cohort_reference=...)`：返回固定五特征；内容归一化为 NFKC、完整默认 Unicode casefold、Unicode 空白折叠/裁剪，特征分块为 256 Unicode scalar、overlap 64 并截至内容末尾，调用方负责按升序 submission ID 排列左右文本（函数只接收两侧文本，不接收 submission ID），`max_char5_jaccard` 为分块对之间非空白字符 5-gram Jaccard 最大值，`bilateral_min_coverage` 使用长度至少 5 个归一化非空白 scalar 的精确匹配并去重覆盖，`robust_cohort_anomaly` 需至少 10 个不相交的非焦点 peer 相似度（median/MAD）。anomaly 不可用（peer 不足、参考非有限或 MAD 为 0）时记录为 anomaly 0 且 `missingness_flag=1`，只有在 scorer 的版本化特征契约显式接受该 missingness 指示时才可对该完整记录评分；其他必需信号缺失（如空归一化内容、非异常特征缺失/非有限、编码向量不可用）不输出原始分，以 `not_evaluated` 类型化原因记录，不静默补零、不判为低风险。捆绑的合成 scorer 使用同名五个特征，但 `scorer.json` 未声明 `feature_schema_version` 与 `missingness_rule`，不构成完整 v1 特征契约，Core 不认定其兼容；它仅供 synthetic parity 调试，不能作为真实数据模型、生产产物或效果证据；正式 scorer 需在 M2 grouped split lock 后由 `train-development-package` 在真实 `train` 上生成。`LinearScorer.score(features)` 接受唯一命名、有限数值的完整特征映射，返回原始 `float` 分数（不包含概率或校准声明），结果与映射顺序无关；未知、缺失、非有限、重复声明特征会被拒绝。内容词法相似度 >=0.5 定义强图边，>=3 个提交且边密度 >=0.8 为可能共同来源信号；近重复拆分检测使用归一化去空白字符 5-gram Jaccard >=0.9。
- `LinearTrainer(features_by_example, config=...).train(examples)`：只接受 `train` 划分，拒绝 `calibration`、`test` 与 `uncertain`；使用 L2 正则化的 logistic 回归，返回带产物溯源的冻结 `LinearScorer`。
- `fit_calibrator(examples, scores, strata=..., calibration_parts=..., synthetic=..., min_positives=20, min_negatives=20, min_groups=5)`：只接受 `calibration` 划分与 B 的 `fit`/`check` 分区；只在 `fit` 上拟合 Platt 校准，在互不交叉的 `check` 上计算 Brier、log loss、带分箱计数的 ECE、区间覆盖率，以及常数 base-rate predictor 对照。每个支持分层（`name=value` 与 `global`）需在 fit 和 check 各自满足至少 20 正例、20 负例、5 个独立组且质量规则通过（Brier 与 log loss 不劣于 base-rate predictor）才输出数值校准；否则该分层只输出 ordinal `uncalibrated`，原因记录在 `support_records`。`synthetic=true` 与 `uncertain` 被排除并计数。
- `CalibrationReport.to_dict()`/`from_dict()`、`calibration_report_bytes(report)` 与 `load_calibration_report(path, expected_sha256=..., artifact_sha256=..., artifact_id=... | artifact=...)`：质量报告是独立版本化 JSON（`schema: "homework-model.calibration-report/1"`），包含 `scorer` 身份（`artifact_id`、`artifact_sha256`、`schema`、`features`）与 `threshold`（在 calibration `check` 分区上按目标精确率拟合的 `raw_score_threshold` 及命中统计；不可用时给出 `reason`），按 trusted SHA-256 校验并绑定加载的 calibration artifact（传入 `artifact` 时同时校验 support、applicability 与 provenance）。`Calibrator.load` 不自动假定质量，`calibrator.with_report(report)` 拒绝身份或 provenance 不匹配的报告。`load_verified_calibration(artifact_path, expected_artifact_sha256=..., report_path=..., expected_report_sha256=..., scorer_path=..., expected_scorer_sha256=..., expected_scorer_artifact_id=..., threshold=...)` 同时校验 calibration artifact、独立报告与 scorer 身份，返回 `VerifiedCalibration`（`quality_status`/`scorer_status`/`threshold_status`、`frozen_threshold` 与 provenance）；报告加载或绑定校验通过不等于校准或阈值可用，可用性由报告质量状态与支持条件决定。`verify_frozen_threshold(calibrator, threshold)` 校验显式 `FrozenThreshold` 或 mapping 并返回由报告派生的规范 `FrozenThreshold`。`ModelEvaluator` 仅在使用已绑定且 `quality_status == "verified"`（包含 `quality.status == "ok"` 与 global support 通过）的 calibrator 时接受 `FrozenThreshold`；否则 threshold 状态为 `unavailable` 并 fallback，不伪造阈值可用性。
- `Calibrator.calibrate(raw_score, stratum=..., fully_explained=...)`：
  - `status="calibrated"`：带目标、概率、区间、支持计数与适用范围的数值校准；
  - `status="uncalibrated"`：分层不支持、原始分数超出适用范围或缺少支持规则，`probability` 为 `None`；
  - `status="fully_explained"`：完全解释的共享来源或允许协作对，无概率、无区间、无复制阳性风险带。
  - 风险带与阈值策略由 `core/` 拥有，模型侧不输出风险带。
- `ModelEvaluator(...).evaluate(...)`（目标契约）：返回 `EvaluationReport`。契约要求的评估输入是按键 `example_id` 的类型化内存输入：六字段交换记录、typed scoped pair-join（`{assignment_id, canonical_pair_id, orientation}`，将保留输入左右侧的交换记录映射到升序 submission ID 的规范方向并重映射证据侧别）、同伴元数据（含 `component_id`）、分层与 `calibration_part`、冻结分数或冻结 scorer+特征提供器（anomaly 缺失的 `0+flag=1` 仅可由兼容 scorer 评分；其他必需信号缺失者以 `not_evaluated` 传入且无原始分）、显式冻结的 90% 目标精确率阈值及其校准 provenance、带 `side/file_id/content_sha256/start_byte/end_byte` 的文件感知金标准/预测跨度（必须非空 `file_id` 且经 resolver 校验 `content_sha256` 后才计算 IoU，hashless/fileless 证据被拒绝）、接收 example/side/file 引用并返回不可变 UTF-8 字节的内容解析器、覆盖/穷尽参考与拆分证明。指标包括分步 AP 与梯形 PR-AUC（相等分数按阈值分组且不拆 tie）、per-assignment top-10 precision/recall 宏平均、`recall_at_k`、`precision_at_capacity`、按显式冻结阈值计算的目标精确率召回/实际精确率、按类别难负例 FPR、文件感知证据跨度 P/R/IoU 与偏移/哈希有效性、连接分量为群组的误合并/高误报率、候选模式 pair-coverage 与 positive-recall 分母（保留漏报正例）、合成样例与排除计数、消融结果与确定性计算开销。聚类 bootstrap 按同伴 `component_id`，默认 **1000 draws、seed 42**；少于 5 个独立组或有效抽样不足时区间不可用并记录 `bootstrap_draws`/`valid_draws`。`uncertain`、`test` 中的 `synthetic=true` 与非 anomaly 缺失信号的 `not_evaluated` 被排除并计数；缺失/冲突元数据、缺失连接分量、重复 `example_id`、非法 strata、跨划分评估与 resolver 内容错误返回类型化错误码。报告 provenance 将内容快照摘要与 replay provenance（有效分析上下文及已加载 artifact 身份）分开记录。评估器不重新拟合、不调阈值、不修改输入。
- 当前实现与既有验证：`ModelEvaluator(...).evaluate(...)` 签名保持 `(examples, companion_metadata=None)`；聚类 bootstrap、group 指标与校准支持组使用 `CompanionMetadata.component_id`（缺失返回 `missing_component_id`）。特征计算按批准归一化视图、256-scalar/64-overlap 窗口、chunk-pair 5-gram Jaccard、exact-run bilateral coverage 与 median/MAD cohort anomaly 执行；空归一化内容/必需信号缺失抛出 `required_signal_unavailable`，cohort anomaly 不可用时仅输出 0 且 `missingness_flag=1`。`EvaluationContext.frozen_threshold`（`FrozenThreshold`）可传入显式冻结 raw-score 阈值及其校准 provenance，并计算 `recall_at_target_precision` / `precision_at_target_precision`。现在已实现 file-aware `EvidenceSpan.file_id` 与 `FileContentReference` resolver、PairJoin orientation 证据侧别重映射、candidate copying-positive 分母与漏报正例报告、`not_evaluated` 输入/特征缺失排除，以及 `content_snapshot_digest` 与 `replay_provenance` 分离记录。ablation scorers 已实现全部注册族：exact-hash、lexical fuzzy、whole-document pooling、chunked shared encoder、normalization view variants、chunk size/overlap variants、top-1/coverage top-k aggregation、cohort normalization off/on、common-source handling off/on、evaluation mode candidate/exhaustive、small-cohort fallback 与 calibration；依赖冻结上下文的输入（peer references、candidate IDs、small-cohort-safe scores、calibrator）以可选参数传入，缺失时不会伪造结果。真实数据与嵌入式 parity 仍需外部输入；验证摘要见 `model.task.md`。
- `PilotPackageResolver(package_dir)`：A 侧独立、只读包解析器，按 trimmed datasets v1 包契约读取 B 提供的本地包目录：`manifest.json` 的 `DatasetScope`（`scope_id`、`assignment_id`、`cohort_ids`、`cross_cohort_authorized`）、原始 UTF-8 文件（字节长度与 `content_sha256`）、`annotations.json`、独立同伴元数据、`content_manifest.json`、`exchange.json`、`split_proof.json` 与 `digests.json`。校验 submission 的 assignment/cohort 覆盖与跨 cohort 授权、摘要、路径规范、UTF-8、长度与哈希、限额；拒绝缺失、越界、畸形 JSON、非 UTF-8、长度或哈希不匹配、超限文件并返回带稳定 `code` 的 `PackageError`；访问日志只记录 `file_id` 与结果元数据，不记录凭据、令牌或密钥。
- `run_encoder_smoke(resolver, artifact_dir=..., encoder=...)`：对包内文件执行 M1 结构编码 smoke，返回 `homework-model.encoder-smoke/1` 结构结果（`ok`、`package_id`、编码器 artifact ID/SHA-256、`files_read`、`chunks_encoded`、`batches`、`dimension`、结构检查、延迟与峰值内存），不运行 scorer/评估器。
- `CompanionMetadata`：与六字段 `DatasetExample` 交换记录分离的同伴元数据，按 `example_id` 传入，含 `hard_negative_class`（六个共享名称之一或 `None`）、`synthetic`、`adjudication_id` 与 `component_id`；`component_id` 用于 bootstrap/group/校准支持组的独立单位，缺失时报 `missing_component_id`。
- 类型化错误均继承 `ModelError` 并带有稳定 `code` 与不含凭据、令牌、堆栈或内部诊断的 `message`；错误类别映射（`validation`/`artifact`/`feature`/`split_leakage`/`training`/`calibration`/`evaluation`/`package`/`model_error`）与非 `ModelError` Python 异常映射（`unexpected_python_exception`、`model_internal`）见 `model.spec.md`，便于 PyO3 宿主保留 code 与 category。

## 独立调试入口与嵌入式调用面

独立入口只从 `model/` 通过 `uv run` 运行，不引入任何 Rust 依赖或构建步骤。Rust PyO3 适配器已可在进程内调用已有公开 Python 函数；真实 M2 集成 smoke/parity 运行仍需 B 的输入与兼容真实产物，以内存中的类型化批次调用同一组公开函数并复用已加载的编码器/模型（编码器/评分器/校准器产物按文件字节 SHA-256 校验，对象不可变可复用，空批次返回带 provenance 的空有序结果，向量维度与 artifact 一致）；本子项目不实现、也不假定 HTTP、子进程、RPC、文件、管道或 JSONL 作为模型交换边界。独立与嵌入式一致性的容差为 `atol 1e-6`、`rtol 1e-5`，ID、状态、排名、类型化错误码与类别必须完全一致；集成 demo/parity 夹具固定 CPython 3.12；合成夹具上的 CPython 3.12.16 / PyO3 嵌入式检查已完成（`embedding` 6/6、`pipeline` 20/20、`evaluation` 17/17），真实数据上的集成 smoke/parity 仍需 B 输入与兼容真实产物，尚未执行。

## 正式评估交接

正式评估由 B 在 M3/J1 冻结之后独立执行；M4 出草稿、M5 出最终报告。当前锁定 `test` 评估尚未执行：Core 当前开发评估适配器只接受 `train`/`calibration` 划分，拒绝 `test` 划分或包含 `test` 行的 bundle（`evaluation_test_split_rejected`）。此前序步骤尚未完成时，不应把本地合成夹具的调试结果、任何数值或“通过”输出当作真实数据上的 pilot、正式评估、最终报告或 AE-13 证据。评估器需要 B 提供不变更的六字段交换记录、scoped pair join/侧别方向映射、同伴元数据（含 `component_id`）、带非空 `side/file_id/content_sha256/start_byte/end_byte` 的文件感知裁决金标准跨度、按 example/side/file 引用返回不可变 UTF-8 字节并校验哈希的内容解析器、分层、校准 fit/check 分区、拆分证明与显式冻结的目标精确率阈值，以及 Lead 冻结的流水线证据/覆盖与穷尽参考对；详见 `evaluation-protocol.md`。M4 显式服务提升审批与 M5 显式 UI 审批仍为下游产品门。

## 当前限制

- 仓库不附带真实公开数据包或锁定测试集；当前可复现验证来自确定性合成单元夹具，不能作为 pilot 或效果证据；真实包 smoke、训练/校准与独立 test 评估仍需 B 提供有效开发/评估包、Lead 冻结流水线输入与下游审批。
- 真实校准支持（fit/check 各 20 正例、20 负例、5 独立组，按连接分量计数）、真实 per-assignment 与候选召回指标、文件感知跨度、显式冻结阈值、全部 12 族消融的同划分运行和正式报告仍需 B 的评估包、Lead 的冻结流水线输入与代码对齐；追踪状态保留在 `model.task.md`。捆绑合成 scorer 虽使用同名特征，但缺少显式 v1 schema 与 missingness 声明，Core 不认定其兼容，仅供 parity 使用，不能作为正式训练、生产产物或效果证据。
- 未运行 `Qwen3-Embedding-0.6B` 首实验或 `+ LoRA` 隔离实验；它们不是依赖，移除或替换实验适配器不影响默认编码器边界。
- 合成夹具上的 CPython 3.12 / PyO3 嵌入式检查已完成；真实数据上的嵌入式 parity、PyO3 集成验收与 M3/J1 真实冻结尚未执行；M4 显式服务提升审批与 M5 显式 UI 审批仍待下游产品门。
