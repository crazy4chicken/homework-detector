# homework-model

`homework-model` 是作业查重系统的 Python 模型子项目，提供共享编码器边界、固定对称特征、原始浮点打分、训练与校准、评估器，以及离线命令入口。完整的数据交接、字段说明、训练步骤与逐步核对命令见[从作业标注到模型训练](../docs/src/guide/data-and-training.md)。

## 训练路线

- **共享编码器**：正式部署使用离线的共享预训练神经编码器处理文本、代码和混合内容，`Qwen3-Embedding-0.6B` 是首选基线候选，仅经受控对比替换；基座权重、tokenizer、预处理、池化和部署时使用的适配器均以标识与内容哈希固定。同一产物同向编码配对两侧；不部署适配器时仍是合规的版本化预训练编码器。
- **训练与选型**：LoRA 微调是训练期必经对照臂，与相同基座权重、`train` 数据与排除项、评估协议和 scorer 配方绑定的冻结基座对照比较。选型只使用锁定 `train` 划分上按 `component_id` 互不交叉的内部验证：先取验证 AP 最高者；AP 相同则取预注册匹配协议下冻结记录中的中位端到端推理延迟（`ms/pair`）更低者；仍相同按稳定候选 ID 决定。calibration 和 test 不参与拟合、调参或选型；缺失或不匹配的推理成本记录不能用于打破 AP 平局。
- **本地选型协议组件**：`SelectionProtocol`、`build_inner_validation_partition`、`measure_inference_cost`/`save_inference_cost_measurement`/`load_inference_cost_measurement` 与 `select_deployment_candidate` 提供可复现的预注册规则、按 `component_id` 分组的内部训练/验证划分、成本测量记录和确定性选型决策。这些接口只在合成数据测试和结构校验中验证；当前没有在真实数据上执行训练、拟合、LoRA 或正式选型。
- **本地 LoRA 微调训练臂**：`train_lora_adapter`、`load_lora_encoder` 与 `LoraEncoder` 提供可选的离线 PEFT LoRA 微调、标准化适配器溯源与重新加载：基座权重保持冻结，仅 LoRA 参数可训练；只接受属于 `train` 锁定内部训练分区的类型化样本，拒绝内部验证、calibration 与 test 行。保存的适配器以规范化配置与权重文件的内容哈希定址，随 `Qwen3-Embedding-0.6B` 快照一起构成版本化共享编码器，并通过同一编码路径应用于全部内容。训练配置草案见 [configs/lora-training-config.json](configs/lora-training-config.json)，需经维护者确认；仅在微型本地合成快照上验证了前向/反向、确定性重复、保存与离线重载结构，**尚未执行任何真实数据上的 LoRA 训练、matched frozen-base 对比或正式选型**。可选依赖组 `lora` 固定 `torch==2.16.0`、`transformers==5.27.1`、`peft==0.22.0`、`accelerate==1.16.0`、`safetensors==0.8.0`；默认安装与运行不依赖这些包。
- **本地候选实验编排**：`load_locked_train_rows` 预检只读 `development_subset` 后仅解析 `train` 行所属提交文件；`plan_candidate_experiment` 在加载或拟合候选臂前固定 `component_id` 互斥的内部验证划分；`train_candidate_encoders` 默认采用 `device="auto"`，从同一离线快照加载冻结基座时按共享设备策略解析一次，再以 `PretrainedEncoder.device` 的具体设备训练 LoRA（不重新自动选择或回退）；`run_candidate_experiment` 用同一固定五特征 v1 逻辑回归配方拟合两臂、要求两编码器的已解析运行时设备一致，并报告原始验证 AP 与简单基线，运行时设备只进入证据，不进入任何产物标识或哈希。`measure_candidate_inference_costs` 对相同有序验证负载写入拒绝覆盖的记录并重新加载，`select_candidate_experiment` 只使用验证 AP 与已记录的冻结成本；`measure_and_select_candidate` 串联测量、冻结和决策。没有可信 cohort 同伴参考时固定报告 `robust_cohort_anomaly=0`、`missingness_flag=1`；成本与训练特征回调按每组最多 16 对、每次最多 16 个分块调用 `extract_pair_features_batch`，将多对的提交分块合并到共享编码器调用，再按位置将向量送回各自配对计算原有五特征。分块 ID 带配对作用域，不跨对混合向量、特征或 cohort 证据，不缓存也不去重相同文本；这只是现有编码器边界上的共享分块批处理，不是单核融合、不保证消除填充浪费，也不改变特征或选型规则。`capture_and_measure_candidate` 与 `capture_runtime_environment` 提供经验证的自动运行时环境采集（见下文），`measure_and_select_candidate` 仍接收调用方显式给出的完整环境。所有输出固定标记 `synthetic_structural_only`，仅完成合成数据/结构验证，不是正式 AP、成本或选型结论。
- **校准与评估**：选定模型后，scorer 仅在 `train` 上拟合，Platt 校准仅在 calibration `fit` 上拟合，质量检查与目标精确率阈值仅在互不交叉的 calibration `check` 上完成；评估器只读取冻结模型与显式阈值，不重新拟合、不调阈值。独立 test 评估由评估方在冻结后执行。raw score、校准概率与风险带保持区分，缺失信号不静默补零或判为低风险。
- **本地命令边界**：下面的离线命令用于合成单元夹具结构验证，或读取只读 `development_subset` 包训练线性 scorer 与 Platt 校准；合成夹具命令与 `train-development-package` 使用固定哈希编码器产物，不训练 LoRA，也不替代使用共享预训练神经编码器的正式训练与选型。

## 环境与依赖

使用原生 `uv` 管理环境，构建后端为 `uv_build`，要求 Python >= 3.11，集成 demo/parity 夹具兼容 CPython 3.12，运行时依赖为空。在 `model/` 目录执行：

```bash
cd model
uv sync --locked
```

默认依赖为空，合成结构验证、`debug` 和已有测试无需任何机器学习运行时。需要离线加载真实共享预训练神经编码器时，额外安装锁定的可选 `pretrained` 依赖组（`torch==2.16.0`、`transformers==5.27.1`）：

```bash
uv sync --locked --extra pretrained
```

需要运行可选的 LoRA 微调训练臂与适配器加载测试时，安装锁定的 `lora` 可选依赖组（在 `pretrained` 之上增加 `peft==0.22.0`、`accelerate==1.16.0`、`safetensors==0.8.0`）：

```bash
uv sync --locked --extra lora
```

两组的基座、分词器与推理路径共用同一份离线快照；`lora` 组包含 `pretrained` 组所需依赖。

## 命令示例

独立离线调试入口：

```bash
uv run --locked python -m homework_model debug
```

也可使用安装的脚本名：

```bash
uv run --locked homework-model debug
```

`debug` 只读取本地夹具和本地产物文件，不需要 Rust 构建、Rust 库、服务进程或网络；它调用与生产调用方相同的公开 `homework_model` 函数，返回确定性 JSON，并在全部检查通过时退出码为 `0`。检查覆盖产物哈希与确定性重建、编码相似度/原始分数/校准概率期望与容差、类型化错误码、合成单元夹具评估摘要与完全解释对状态、输入顺序保持、单编码器对称性与可复现性。

运行聚焦测试：

```bash
uv run --locked python -m unittest discover -s tests
```

其他可重复的离线命令：

```bash
uv run --locked python -m homework_model compare
uv run --locked python -m homework_model verify-handoff --artifacts <out-dir>
uv run --locked python -m homework_model report
uv run --locked python -m homework_model smoke --package <package-dir>
uv run --locked python -m homework_model smoke --package <package-dir> --pretrained-encoder <snapshot-dir> --device auto
uv run --locked python -m homework_model train-development-package --package <development-subset-dir> --artifacts <out-dir>
```

- `compare` 读取合成夹具，只在 `train` 划分上评分并比较候选编码器/基线；输出是合成单元结构证据，不是正式模型选型。
- `verify-handoff --artifacts <out-dir>` 校验冻结目录的清单、`encoder.json`/`scorer.json`/`calibrator.json` 三个产物文件的哈希与 ID、评估器版本、容差记录以及 `uv.lock` 摘要。若清单的 `artifacts` 声明了 `calibration_report`，它还会按清单中的可信摘要与 schema 校验 `calibration_report.json` 的原始文件字节、校准产物与 scorer 绑定（`calibration_report.verified` 检查项与 `calibration_report` 摘要输出）；文件缺失、摘要或 schema 不符、绑定不一致均报类型化错误。通过校验只证明报告绑定可用，不表示校准质量已通过或存在可用的冻结阈值；`quality_status`/`threshold_status` 仍以报告验证结果为准。清单不是 JSON 对象、缺少或畸形 `artifacts` 条目、`file` 路径逃出目录、`artifact_id` 与已加载产物不符、容差非有限/为负/非数值时，分别报 `ArtifactError`（`invalid_manifest`、`invalid_artifact_entry`、`invalid_artifact_path`、`artifact_id_mismatch`、`invalid_tolerance`）；直接调用 `homework_model.debug.load_frozen_bundle` 也返回同类类型化错误。未声明该条目的旧版合成冻结包（含仓库附带产物）保持可校验，仅报告绑定需由 `load_verified_calibration` 等公开加载器按可信摘要取得。
- `report` 仅在合成单元夹具上生成完整 `EvaluationReport` JSON，用于检查评估器输出字段与可序列化性，不是正式评估报告。
- `smoke` 对供应的只读 `development_subset` 包（`package_kind: "development_subset"`，manifest `schema_version: "2"`）执行结构编码 smoke：预检在读取任何内容前拒绝完整包、`test` 行、`test` 内容引用与 held-out 触发 ID（存在 `held_out_example_ids` 键即拒绝）；按 256 Unicode scalar / overlap 64 分块并截至内容末尾、每批 16 chunks，用编码器产物记录 chunk ID/顺序、有限 f32、维度、provenance、延迟与内存，不运行 scorer/evaluator、拟合或选型。它会通过只读解析器校验包契约与 manifest 声明的全部文件（路径、UTF-8、哈希、长度与 assignment/cohort 分组键）。
- `smoke` 默认使用仓库附带的合成哈希编码器；`smoke --pretrained-encoder <snapshot-dir>` 可改为加载本地离线预训练快照，记录结构、延迟与峰值内存，仅用于真实编码器推理核验。该可选路径需要上述 `pretrained` 依赖组及通过本地文件准备的快照，不访问网络、不运行评分/评估/拟合/选型；`train-development-package`、默认 `debug`/`report`/`compare` 仍不自动加载该重运行时。
- `smoke` 的设备选择 `--device` 接受 `auto`（默认）、`cpu`、`cuda`、`mps`：`auto` 按运行时可用性依次解析为 CUDA（含暴露 CUDA API 的 ROCm 构建）→ Apple MPS → CPU，合成哈希编码器只在进程内 CPU 运行并解析为 `cpu`，显式 `cuda`/`mps` 对其报类型化错误。输出中的 `device` 记录实际解析出的具体设备（不会是字面量 `auto`）；非法选择器报 `invalid_device`，显式指定不可用设备报类型化错误（合成哈希编码器为 `device_unavailable`，预训练加载器为 `pretrained_device_unavailable`，放置/执行失败同样报类型化错误），不重试、不回退也不静默改用 CPU。设备只属于运行时证据，不进入编码器或产物标识/哈希；延迟与峰值内存仅是结构 smoke 观察，不是 REQ-044 推理成本，不同硬件或解析设备的结果不可直接比较，也不承诺跨设备逐位一致。
- `train-development-package` 只接受 `package_kind: "development_subset"`（manifest `schema_version: "2"`）的只读包；预检在任何开发内容读取前拒绝完整包、`test` 行、`test` 内容引用与 held-out 触发 ID。它要求 `split_proof.json` 保留 `held_out_unit_kind` 且完全省略 `held_out_example_ids`，只做可见范围校验（可见组件不交叉、synthetic 仅限 `train`、calibration `fit`/`check` 顺序与分区、可见补充 `leakage_units`，不引用任何 test 行/ID/内容）。它读取 `exchange.json` 的 `train`/`calibration` 行、`companion_metadata.json`（含 `hard_negative_class`、`synthetic`、`adjudication_id`、`component_id`、必需的补充 `leakage_units`、`stratum` 和 `calibration_part`）与 `content_manifest.json` 指向的原始 UTF-8 内容；配对两侧先按不透明 submission ID 升序排列（ID 不进入特征）。它用固定哈希编码器产物提取固定五特征，在 `train` 上训练线性 scorer，并让生成的开发 scorer 显式声明 `feature_schema_version: "v1"` 与 `missingness_rule: "unavailable_anomaly_zero_flag_one_v1"`。训练时 `uncertain`、显式 `not_evaluated` 及缺少必需信号的 `train` 行不计入拟合；calibration 中标记为 `synthetic` 或 `not_evaluated` 的行不评分也不进入校准拟合与分母，`uncertain` 同样排除。Platt 校准仅在 calibration `fit` 上拟合，在互不交叉的 `check` 上评估质量与目标精确率阈值。它拒绝旧版、未知或多余字段及版本（含 `null`），也不读取 test 标签、gold spans 或内容；写出 `encoder.json`、`scorer.json`、`calibrator.json`、`calibration_report.json` 与 `manifest.json` 到 `--artifacts`，清单记录 `train_exclusions` 与 `calibration_exclusions`，stdout 返回 `ok`、`package_id`、`artifacts_dir`、`scorer_artifact_id`、`calibrator_artifact_id`、`calibration_quality_status`、`supported_strata` 与 `unsupported_strata`。该命令使用的仍是合成哈希编码器，只用于本地结构验证；不训练 LoRA 或预训练编码器，开发产物不构成真实数据、正式部署或效果证据。
- `freeze` 仅在确认合成单元夹具变化需要新版本时使用，重新生成合成夹具期望与 `model/artifacts/`，不读取或写入正式开发包：

```bash
uv run --locked python -m homework_model freeze
```

## 目录与产物

- `src/homework_model/`：公开接口与实现
  - `boundary.py`：`Chunk`、`Embedding`、`EncodingResult`、`Encoder`、`Scorer` 等类型化边界
  - `encoders.py`：共享编码器配置与离线固定哈希编码器（用于合成结构验证）
  - `pretrained.py`：可选的离线共享预训练神经编码器适配器 `PretrainedEncoder`/`load_pretrained_encoder`（本快照已验证 `Qwen3-Embedding-0.6B` 本地快照、固定 NFKC/casefold/空白归一化、左填充 last-token L2 池化、有限 f32 输出与快照 provenance；模型权重需在 `model/data/` 或外部本地目录准备，不提交到仓库）。设备选择默认 `auto`（CUDA 含 ROCm → MPS → CPU），显式 `cpu`/`cuda`/`mps` 经校验，不可用或放置/执行失败报类型化错误且不回退；解析出的具体设备由 `PretrainedEncoder.device` 与 smoke 等运行时证据记录，不进入产物标识或哈希
  - `features.py`：五个固定对称内容特征：`bilateral_min_coverage`、`max_char5_jaccard`、`max_cosine`、`robust_cohort_anomaly`、`missingness_flag`
  - `runtime_environment.py`：`capture_runtime_environment` 从实际加载的两臂编码器、解释器与进程运行时观察并校验成本记录所需的环境；不把合成测试替身、缺失事实或推测硬件当作测量环境
  - `scoring.py`、`training.py`：`LinearScorer` 原始浮点打分与仅在 `train` 上拟合的 `LinearTrainer`
  - `calibration.py`：`fit`/`check` 分区的 Platt 校准、分层支持规则与 `Calibrator`
  - `evaluation.py`：`ModelEvaluator`、`EvaluationReport`、指标/切片/聚类 bootstrap/证据/排除与消融注册表
  - `selection.py`：`train` 划分上的确定性候选编码器/基线结构对比
  - `formal_selection.py`：预注册的 `train` 内部组件互斥验证划分、冻结推理成本记录及按验证 AP/冻结成本/稳定 ID 的确定性选型决策（仅合成结构测试）
  - `lora.py`：可选的离线 PEFT LoRA 微调训练臂（`LoraTrainingConfig`/`train_lora_adapter`）、冻结适配器溯源与版本化共享编码器 `LoraEncoder`/`load_lora_encoder`（仅在微型本地合成快照上验证结构；配置草案位于 `configs/lora-training-config.json`）
  - `experiments.py`：本地候选实验编排，只读加载 `train` 行、固定内部验证划分、匹配冻结基座/LoRA 两臂的拟合与原始 AP、冻结成本测量与确定性选型组合（仅合成结构验证；无真实数据拟合、真实成本或正式选型声明）
  - `pilot_package.py`、`development_package.py`：只读包解析器（完整包 `schema_version: "3"` 与 `development_subset` `schema_version: "2"`）与 `development_subset` 训练/校准入口
  - `smoke.py`、`handoff.py`：结构编码 smoke 与冻结产物清单校验
  - `debug.py`、`__main__.py`：离线命令入口与合成产物重建；`load_frozen_bundle` 对清单、路径、产物 ID 与哈希错误统一报类型化 `ArtifactError`
- `artifacts/`：合成单元夹具的冻结产物，按规范化 JSON 字节的 SHA-256 固定；随仓库附带的 `scorer.json` 是不声明特征契约的 parity-only 夹具
  - `encoder.json`：编码器配置（词/字符 n-gram、归一化、池化、维度、版本）
  - `scorer.json`：线性原始评分器的五个对称特征声明、权重与偏置
  - `calibrator.json`：Platt 参数、`support_records`（fit/check 正负例与独立组计数）与适用范围；质量状态与目标精确率阈值由训练入口写入独立的 `calibration_report.json`
  - `manifest.json`：产物 ID、SHA-256、种子、容差、`uv.lock` 摘要、评估器版本与 `parity_python: 3.12`
- `train-development-package --artifacts <out-dir>` 的输出目录包含 `encoder.json`、`scorer.json`、`calibrator.json`、`calibration_report.json` 与 `manifest.json`；开发的 `scorer.json` 声明完整 v1 特征契约与缺失规则，`manifest.json` 记录 `train_exclusions`、`calibration_exclusions` 与 `calibration_report` 的摘要绑定，`calibration_report.json` 记录校准质量状态、支持与不支持分层、阈值及其摘要绑定。数据不足时支持分层为空、质量与阈值保持不可用，不伪造数值质量或阈值。
- `fixtures/development.json`：确定性合成单元夹具，含输入、同伴元数据、分层、`assignments`、`calibration_parts`、证据跨度、类型化错误期望、分数与概率期望。
- `model.spec.md`、`evaluation-protocol.md`、`candidate-comparison-plan.md`、`decisions/m0-model-decisions.md`：内部英文规范与决策文档。

## 公开接口与边界

- `encode(chunks)` / `load_encoder`：同一离线编码器产物同向编码文本、代码和混合内容，按输入顺序返回有限 binary32 向量及 `artifact_id`/`artifact_sha256` 溯源；对象不可变、可复用，空批次返回带溯源的空有序结果。
- `extract_pair_features`：返回五个固定对称内容特征；anomaly 不可用时记为 `0` 且 `missingness_flag=1`，仅在 scorer 的版本化特征契约显式接受该指示时才可评分；其他必需信号缺失以 `not_evaluated` 记录原因，不静默补零或判为低风险。
- `extract_pair_features_for_submissions`/`order_pair_texts_by_submission_id`：按升序 submission ID 排列两侧文本后再提取特征，交换交换行中的左右方向不改变特征；空或非字符串 ID/文本报类型化错误。`ScoringArtifact`/`TrainingConfig` 接受可选的 `feature_schema_version` 与 `missingness_rule`；两者必须同时声明为上述 v1 精确值，且 v1 scorer 的特征名必须恰为固定五项。`LinearScorer.is_v1_compatible` 仅在完整声明与特征集均匹配时为真。
- `LinearScorer.score(features)`：按排序后的特征名做补偿求和，返回原始浮点分数，不返回概率或校准声明；未知、缺失、非有限或重复声明特征报类型化错误。`LinearTrainer.train(examples, not_evaluated=...)` 只接受 `train` 划分，排除 `uncertain`、显式 `not_evaluated` 及缺少必需信号的训练行，并在 `exclusions`/`excluded_example_ids` 记录类型化排除计数与 ID；`fit_calibrator` 只接受 `calibration` 划分与互不交叉的 `fit`/`check` 分区，被排除行无需分数也不进入分母；评估器接收显式冻结阈值与 provenance，不重新拟合、不调阈值。
- `ModelEvaluator` 的自动评分路径（给定 `scorer` 与 `feature_provider`，且缺少显式冻结原始分数）只接受完整声明 v1 契约且 `LinearScorer.is_v1_compatible` 为真的 scorer；旧版未声明契约的 parity scorer 即使可加载也不得用于自动评分，报 `EvaluationError`（code `scorer_not_v1_compatible`），且不会调用 feature provider 或 scorer。仅显式提供 `EvaluationContext.raw_scores` 的冻结分数评估仍可加载旧 scorer 作为 provenance，不重新评分。对可自动评分但必需信号缺失的行（空归一化内容、缺失或非有限特征等），不发出原始分数，也不进入指标分母，按 `EvaluationReport.not_evaluated_reasons` 记录逐例原因（非 anomaly 必需特征缺失或非有限、或特征完全缺席时为 `required_signal_unavailable`；显式声明者记为 `declared_not_evaluated`），并在 `coverage.scoring_coverage.not_evaluated_by_reason` 给出原因计数；未知特征、布尔或非数值、以及 anomaly/missingness 字段缺失或非有限等畸形输入仍抛类型化 `FeatureError`，不伪装成缺失。完整五特征但 anomaly 不可用的记录以 anomaly `0`、`missingness_flag=1` 交给 v1 scorer 正常评分。类型化错误带稳定 `code` 与 `category`（`validation`/`artifact`/`feature`/`split_leakage`/`training`/`calibration`/`evaluation`/`package`/`model_error`），错误信息不包含凭据、令牌、堆栈或内部诊断。
- 独立入口与嵌入式调用面共享同一组公开 Python 函数；嵌入式调用以内存中的类型化批次传递数据，不假定 HTTP、子进程、RPC、文件、管道或 JSONL 交换边界。Python 与嵌入式一致性的容差为 `atol 1e-6`、`rtol 1e-5`，ID、状态、排名、类型化错误码与类别必须完全一致。
- `build_inner_validation_partition(examples, companion_metadata, *, protocol=None)` 仅接受 `train` 行；任何 `calibration`/`test` 行在读取元数据前报 `SplitLeakageError`（`split_lock_violation`）。它以同伴 `component_id` 为单位，按预注册组件哈希排序与比例确定性划分 inner-train/inner-validation，同一组件不跨越分区；排除 `uncertain`、把 `synthetic` 仅保留为 inner-train 开发补充，并在验证侧剔除 synthetic 行。返回记录携带 `protocol_sha256` 与 `partition_sha256`。
- `measure_inference_cost(...)` 针对给定冻结工作负载回调按预注册协议执行 3 次不计时完整 warm-up 与 7 次完整计时重复（`perf_counter_ns`），记录每次原始纳秒和 `ms/pair`、六位小数中位数与离散摘要；`save_inference_cost_measurement`/`load_inference_cost_measurement` 以规范化 JSON 字节和规范化主体 SHA-256 固定记录并校验摘要，默认拒绝覆盖已有冻结记录。该测量只用于选型平局裁决，不属于编码器/评分器/评估器打分路径。
- `select_deployment_candidate(candidates, *, expected_workload_digest, eligible_pair_count, expected_environment, cost_measurements=..., protocol=None)` 只读取已记录验证 AP 与冻结成本记录，不读取时钟；验证 AP 唯一最高者直接胜出。AP 平局时每个平局臂必须恰有一个有效、冻结且与协议、候选身份（含可选适配器哈希）、工作负载摘要/对数及预期环境完全匹配的记录，缺少、不完整、未冻结或不匹配时返回 `selection_status="average_precision_tie_unresolved"` 且 `selected_candidate=None`，不使用任何代理指标。只有所有平局记录有效且最低记录中位数相等时才按稳定候选 ID 升序裁决；状态、证据摘要与缺失/不匹配问题列表均记录在返回决策中。
- `train_lora_adapter(snapshot, examples, partition, *, config=None, protocol=None, adapter_dir=None, model_id=None, revision=None, expected_base_sha256=None, device="auto")`：仅接受属于已验证 `InnerValidationPartition` 的内部训练 `LoraTrainingExample` 行；`SplitLeakageError` 拒绝非 `train` 或内部验证泄漏，排除 `uncertain` 与空归一化文本并记录到结果的 `exclusions`/`counts`。它使用固定的 `LoraTrainingConfig`（默认草案见 `configs/lora-training-config.json`），以 `torch.manual_seed`、确定性算法、AdamW 和对称的余弦相似度二元交叉熵在冻结基座快照上训练 PEFT LoRA；返回 `LoraTrainingResult`，包含基座与适配器身份、规范化的 `encoder_artifact_id`/`encoder_artifact_sha256`、`adapter_id`/`adapter_sha256`、训练数据/分区/协议摘要、每轮平均损失和训练计算摘要（设备、步数、可训练与总参数量、软件版本及真实耗时）。给出 `adapter_dir` 时原子写入冻结目录（已存在则拒绝），仅包含 `adapter_config.json`、`adapter_model.safetensors` 与 `homework_model_lora_provenance.json`。
- `load_lora_encoder(snapshot, adapter_dir, *, expected_adapter_sha256=None, expected_encoder_sha256=None, model_id=None, revision=None, device="auto")`：仅从本地快照与冻结适配器目录离线加载，校验 PEFT 文件清单、适配器文件摘要、规范化配置、基座快照身份与组合摘要；不匹配时抛出带稳定错误码的 `ArtifactError`。`LoraEncoder` 是继承 `PretrainedEncoder` 的统一编码器；其 `artifact_id`/`artifact_sha256` 对应组合身份，另提供 `base_artifact_id`/`base_artifact_sha256` 与 `adapter_artifact_id`/`adapter_sha256`，使匹配的基座/适配器推理成本记录与选型决策可被直接引用。
- `load_locked_train_rows(package_dir)` 返回只含 `train` 行及这些行引用的提交内容的 `LockedTrainRows`；元数据预检不会读取内容文件，随后只解析训练行涉及的提交文件并按 manifest 文件顺序换行拼接。`plan_candidate_experiment(data, *, protocol=None)` 在该数据上先固定 `CandidateExperimentPlan`；`train_candidate_encoders(plan, snapshot, *, ..., device="auto")` 默认把选择器交给共享预训练加载器解析一次，将得到的具体设备传给 `train_lora_adapter`，并核对适配器编码器与基座使用同一已解析设备；不可用设备、放置或训练失败保持类型化错误，不重试或换设备。`run_candidate_experiment(plan, *, trained_encoders, training_config=None)` 在拟合前检查两臂设备一致，返回带 `evidence_scope="synthetic_structural_only"` 的 `CandidateExperimentRun`；两臂仅在内部训练行上分别拟合，原始 AP 使用共享的逐阈值分组计算，缺失必需信号的验证行不发分数、不进分母，单类或空负载不报 AP。简单基线只作对比，不进入部署候选或成本记录。报告在 `matched_comparison.runtime_device_evidence` 记录两臂设备与训练计算摘要设备，并明确这些运行证据不进入产物标识或内容哈希；无设备的注入结构替身报告空设备证据。
- `measure_candidate_inference_costs(run, *, output_dir, environment, clock_ns=None)` 只对两个部署候选臂按相同冻结有序负载测量并写出规范化冻结记录，已有任一记录时在任何新测量前拒绝覆盖；`select_candidate_experiment(run, *, cost_measurements=(), expected_environment)` 委托 `select_deployment_candidate`，不读时钟或重新测量；`measure_and_select_candidate(run, *, output_dir, environment, clock_ns=None)` 返回包含冻结成本摘要与决策的本地结构报告。结构测试使用显式合成环境和注入时钟，`environment` 不是自动探测结果；尚无正式预注册的融合批量推理或真实预注册成本测量，`clock_ns` 默认值只用于真实运行测量，不构成正式成本或选型声明。
- `extract_pair_features_batch(encoder, pairs, *, batch_size=16)` 接受有序的 `PairFeatureInput`；按提交 ID 升序排列每对两侧，将各对分块展平为带配对作用域的唯一切块 ID，经现有 `Encoder.encode` 以每次最多 16 个分块（或显式更小的正整数上限）共享编码。返回值会校验类型、编码器产物标识与 SHA-256、数量、顺序、分块 ID 和非有限/布尔分量，再按位置路由回源配对；每对仅用自身向量及显式传入的 `cohort_reference`/`cohort_similarity` 计算五特征，逐对结果与原标量接口相同。空输入不调用编码器并返回空元组；缺失归一化内容等必需信号报类型化错误，不返回部分结果。此接口共享的是现有编码调用的分块批处理，不实现跨对注意力或融合神经核，不保证吞吐、延迟或内存改善，也不是正式成本或效果证据；当缺少可信 cohort 参考时异常特征仍固定为 `robust_cohort_anomaly=0`、`missingness_flag=1`。
- `capture_runtime_environment(run, *, repo_root=None, concurrent_workload_confirmed)` 返回 `RuntimeEnvironmentCapture`（含现有完整成本环境 `environment` 与独立观察证据 `evidence`）。调用方必须显式传入布尔值 `concurrent_workload_confirmed=True`，确认测量期间无并发工作负载；它只是调用方确认，不是独立探测或全局互斥证明，`False` 报 `runtime_environment_concurrency_unconfirmed`，非布尔值报类型化错误。仅接受实际加载的冻结基座/LoRA 编码器、同具体设备及可检查的有限 f32 参数；合成替身、缺失/未知硬件、不可用或不支持的运行时、非 CPython 3.12 等均拒绝而不猜测。CPU 上记录 `gpu_model=null`、`gpu_count=0`、`accelerator_driver=null`；CUDA/MPS 只记录可从运行时观察的设备与驱动。`uv_lock_sha256` 是仓库模型锁文件的规范化文本摘要；`environment_lock_sha256` 是对实际捕获解释器已安装发行版清单（规范化名称、版本，按名称确定性排序）的规范化 JSON SHA-256，并非虚构的锁文件内容。不记录主机名、用户名、凭据或安装路径；采集本身不导入可选运行时直到调用（默认导入保持无 torch）、不推理、不写记录、不读验证分数。`capture_and_measure_candidate(run, *, output_dir, concurrent_workload_confirmed, repo_root=None, clock_ns=None)` 先采集并校验，再交给既有冻结成本路径重新加载后选型，采集证据单独随报告返回且不进入成本或选型摘要。以上只验证本地结构能力；离线 CPU 真实环境观察与微型随机初始化 Qwen 运行仅用于结构验证，CUDA/MPS 分支仅有模拟探测，不代表真实 GPU/MPS 实测，也未改变任何真实数据、协议门槛或选型要求。
