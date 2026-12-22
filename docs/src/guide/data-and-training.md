# 数据与训练：从一对提交到可复核的模型

这份文档说明两件连续的工作：把公开的原始提交整理成可复核的标注，再用这些标注训练、选择、校准和评估模型。训练、评估与演示只使用公开数据集；相似度不能证明抄袭，模型结果只供人工审查。

## 模型学的是什么

模型分成三层：共享编码器把文本、代码和混合内容编码成向量；评分器把成对的内容特征合成为原始分数；校准器在支持的分层和分数范围内把原始分数转成复制阳性概率。

正式运行使用离线的共享预训练神经编码器，`Qwen3-Embedding-0.6B` 是首选基线，只有经过相同切分、相同数据、相同评估口径和相同评分器训练方式的受控比较才能替换。文本、代码和混合内容共用同一套权重、分词器和预处理；一对提交的两侧使用相同方向编码。

训练方式有两种：冻结预训练编码器，或在其权重旁加 LoRA 适配器。LoRA 只更新附加的低秩适配矩阵，基础权重保持冻结；适配器属于编码器版本的一部分，对两侧作用相同。部署 LoRA 不是必须的，但训练时必须训练 LoRA 方案并与匹配的冻结基础方案比较。

评分器只看内容特征，不看提交 ID、作者、时间、文件名、顺序或标签。训练时 `copying_positive` 记为 1，其他已裁决负例记为 0，`uncertain` 不参与；逻辑损失监督评分器调整权重和偏置，让复制阳性得分更高、负例得分更低。校准只回答“这样的分数大致对应多大概率”，不负责选模型，也不产生风险等级。

## 需要准备哪些公开文件，它们放在哪

从一个作业范围开始：作业与 cohort、原始提交、待审配对和已有裁决。原始 UTF-8 文件是唯一内容来源，只读保存原始字节，不要用会改写换行或编码的编辑器重新保存。

把每个提交对和判断整理到一个带版本的包目录：原始文件由 `manifest.json` 为每个 `file_id` 声明的 `path` 指向（常见形式是 `content/<submission_id>/<file_id>`）；`exchange.json` 保存每个配对的六字段记录；`annotations.json` 保存裁决、理由和 span；`companion_metadata.json` 保存硬负类、组件、分层和校准分区；`content_manifest.json` 与 `digests.json` 固定内容哈希和摘要；`split_proof.json` 记录切分证明。完整包包含 `train`、`calibration`、`test`；交给训练侧的是只含 `train` 和 `calibration` 的 `development_subset`，`test` 的标签、gold spans、内容和引用都不进入开发包。

仓库中的 `datasets/fixtures/m1-synthetic-v2/` 是**合成**的历史格式演练夹具：只有 `train` 行，没有正式包要求的 `component_id`、`stratum`、`calibration_part`，裁决由生成器完成，目录结构也不是正式 canonical 包。它只用来练习字段和字节定位，不能当作真实训练包或效果证据。

仓库中的 `datasets/fixtures/real-samples-v1/` 是**真实内容、人工复核确认的裁决**的开发夹具，沿用上述历史夹具的目录约定：它把两份真实答题文件按小问/编号整理成 19 对文本和 C++ 答案，原始文件副本、逐对相似度、来源范围和标签分布详见该夹具的 `README.md`。初步对比由 AI 编码代理完成，最终标签由人工裁决者 `majunshiwoer` 于 `2026-12-22` 复核并确认，每条裁决理由都保留“AI 辅助初步对比、经人工复核确认”的来源说明。它同样不是正式 canonical 包，不能作为 M1/M2 验收证据，也不能用于正式评估结论；正式训练或评估仍应按正式包格式另行生成带完整人工裁决、组件、分组切分和校准分区的版本。

::: details 包内文件与字段字典

- `exchange.json` 的每条记录固定为 `example_id`、`left_id`、`right_id`、`label`、`split`、`source_group_id`。
- `annotations.json` 按 `adjudication_id` 记录：`adjudication_id`、`left_id`、`right_id`、`group_id`、`label`、`hard_negative_class`、`adjudicator`、`adjudicated_on`、`definition_version`、`rationale`、`supporting_spans`。
- `companion_metadata.json` 为每个 example 提供 `hard_negative_class`、`synthetic`、`adjudication_id`、`component_id`、`stratum` 和 `calibration_part`；`stratum` 含 `modality`、`language`、`length_regime`、`cohort_size_regime`、`group_size_regime`、`assignment_family`；`calibration_part` 仅 `calibration` 行分为 `fit` 或 `check`，`train` 和 `test` 行没有校准分区（为 `null`）。
- `content_manifest.json` 把 example/side/file 关联到整文件 SHA-256 和字节长度，不嵌入原文；`manifest.json` 声明包版本、`package_kind`、scope、提交和原始文件路径；`split_proof.json` 和 `digests.json` 固定切分与摘要。
- 六种硬负类字符串是 `StarterFileOrTemplate`、`CommonLibraryOrBoilerplate`、`CitedOrLicensedMaterial`、`PermittedGroupWork`、`PriorYearAuthorizedReuse`、`GeneratedCode`；只有确知来源时才填写，否则保持 `null`。
- 训练读取 exchange 的标签和划分、companion metadata 的组件/分层/校准分区，以及内容清单和 manifest 指向的原始 UTF-8 内容。`annotations.json` 是包根必需文件并由摘要校验，但训练标签来自 exchange 行。
:::

## 示例：跟着 `syn2-ex-001` 走一遍

在 `datasets/fixtures/m1-synthetic-v2/` 中，`exchange.json` 把 `syn2-ex-001` 标为 `copying_positive`、`split: "train"`，左右提交是 `syn2-sub-001` 和 `syn2-sub-002`；`companion_metadata.json` 指向 `syn2-adj-001` 并标明合成。`adjudications.json` 记录裁决者是 `synthetic-fixture-generator`、日期 `2026-12-21`、定义版本 `homework-ontology/1`，并说明这是生成器为合成开发样例做的标注，不是对真实学生作品的人工裁决。

两份文件分别是 `content/syn2-sub-001/syn2-file-001.txt`（1162 字节）和 `content/syn2-sub-002/syn2-file-002.txt`（1086 字节）。它们第 7 行都是同一段 280 个 ASCII 字符的 salt marsh 正文，对应原始字节区间 `[662, 942)` 和 `[572, 852)`，切片 SHA-256 都是 `e8ceaacec39477ce5becbbd004d188f25e91cc7835f71997105d0f441b11610d`。两份文件整体不同，但这一段逐字相同：

> The salt marsh behind the ferry depot floods twice each day, and the survey team mapped how water moved through its narrow channels. They placed numbered stakes along the bank, noted the direction of the current at each stake, and compared those notes with the height of the tide.

高相似度只是线索。逐段检查重合是否来自课程起始模板、公共库或样板、引用或许可材料、允许的小组协作、往年授权复用或生成内容。某一段有合法来源，只解释那一段，不能据此把整对判成负例；还要复核其余重合有没有无法解释的实质复制。`syn2-ex-001` 的共享内容是一整段连续正文，不是模板占位，两侧文件在共享段之外也不同，因此示例判为 `copying_positive`。

把判断写进标注时，记录 `label`、`hard_negative_class`（只在确知来源时填写六个准确值之一，否则 `null`）、裁决者、日期、定义版本、`rationale` 和每侧至少一个 `supporting_spans`。span 由 `side`、`file_id`、`content_sha256`、`start_byte`、`end_byte` 组成，指向原始文件中的半开字节区间；`content_sha256` 是整文件哈希，`start_byte` 为零基起点，`end_byte` 为开放终点，要求 `start_byte < end_byte`。span 不是行号，也不是字符数。

真实标注时，先记录 1-based 行号和该行正文的 0-based Unicode scalar 列号（不含行结束符），再用[附录](#appendix-byte-coordinates)的脚本从原始字节换算成区间，并核对文件哈希、切片哈希和重复出现位置。CRLF 的两个字节都计入偏移；重复文本要写清目标出现的行和列；非 ASCII 列按 Unicode scalar 计数。文件被重存、换行或哈希改变后，旧坐标和旧 span 就失效，必须重新读取原始字节生成。span 只用于人工复核和证据定位，标签与 span 不进入训练特征。

::: details syn2-ex-001 的原始 JSON、整文件哈希与 span

```json
{"example_id":"syn2-ex-001","left_id":"syn2-sub-001","right_id":"syn2-sub-002","label":"copying_positive","split":"train","source_group_id":"syn2-group-001"}
```

```json
{"hard_negative_class":null,"synthetic":true,"adjudication_id":"syn2-adj-001"}
```

`adjudications.json` 中的 `syn2-adj-001` 给出裁决者 `synthetic-fixture-generator`、日期 `2026-12-21`、定义版本 `homework-ontology/1`，理由原文是：

> Synthetic development-only annotation for a copying_positive long English text pair with a shared paragraph late in both files. This record was generated for a pure synthetic development-only fixture and is not a human adjudication of real student work.

整文件哈希与长度：

- 左：`content/syn2-sub-001/syn2-file-001.txt`，1162 字节，`0d2127f64e9c9f990290629b69a115c513f2065674be4acd9468af9f639c98d5`
- 右：`content/syn2-sub-002/syn2-file-002.txt`，1086 字节，`156b14ed0db56bbf4b6deeec8ba90b3f7883ca3bbd6e9f3fc2d38b78a4c1e648`
- 共享切片：`[662, 942)` 和 `[572, 852)`，各 280 字节，sha256 `e8ceaacec39477ce5becbbd004d188f25e91cc7835f71997105d0f441b11610d`

```json
[
  {
    "side": "left",
    "file_id": "syn2-file-001",
    "content_sha256": "0d2127f64e9c9f990290629b69a115c513f2065674be4acd9468af9f639c98d5",
    "start_byte": 662,
    "end_byte": 942
  },
  {
    "side": "right",
    "file_id": "syn2-file-002",
    "content_sha256": "156b14ed0db56bbf4b6deeec8ba90b3f7883ca3bbd6e9f3fc2d38b78a4c1e648",
    "start_byte": 572,
    "end_byte": 852
  }
]
```
:::

## 五个标签与冲突裁决

五个规范标签是：`copying_positive`（存在无法由合法来源解释的实质复制，需要人工审查证据）、`shared_source_negative`（重合可由共同来源解释）、`permitted_collaboration_negative`（重合来自政策允许的小组协作）、`unrelated_negative`（没有值得标注的相关证据且没有相反证据）、`uncertain`（确有需要确认的重合，但来源、许可或允许性查不清，或证据矛盾）。不要用“相似度不低”或单一来源解释来猜正例或负例。

`uncertain` 也是一条完整裁决：保留可解析的 span、日期、裁决者和理由，说明还缺什么证据；它不进入训练拟合，也不计入正负指标分母。冲突指同一个无序提交对（交换左右仍是同一对）或同一个 `group_id` 出现不同标签，不要按模型分数挑一个。人工复核后写入新的裁决记录和冲突解决记录，保留所有旧 `adjudication_id`、最终标签、解决人、日期、版本和理由；旧记录不原地修改。导出开发子集时必须保留冲突解决所需的全部历史裁决，不能丢掉旧记录，也不能把 `test` 裁决或行加回子集来掩盖缺失。

::: details 冲突解决记录字段

冲突解决记录包含 `conflict_key`、`prior_adjudication_ids`、`resolved_adjudication_id`、`resolved_label`、`resolving_adjudicator`、`resolved_on`、`definition_version` 和 `rationale`，其中 `prior_adjudication_ids` 至少保留两个旧裁决。
:::

## 打包、切分与交接

切分以不可拆分的组件为单位：共享来源组、已登记的泄漏关联、完全相同的内容哈希或达到近重复阈值的文本归入同一组件，记录在 `companion_metadata.json` 的 `component_id`。同一组件不会跨 `train`、`calibration`、`test`；`train` 用于模型训练和内部验证，`calibration` 用于校准拟合与检查，`test` 锁定到冻结后的独立评估。

正式包由数据集代码构造，不能只在 `exchange.json` 里删掉 `test` 行。开发子集要移除所有只被 `test` 引用的提交、文件、配套信息、裁决、标签、gold spans 和内容引用；`split_proof.json` 去掉所有 `test` 键和计数，保留 `train`/`calibration` 计数与校准 `fit`/`check` 组件；`manifest.json` 使用新的包版本和 `package_kind: "development_subset"`，所有摘要重新计算。遇到包内残留 `test` 内容、`test` 键或校准分区交叉时，停止并回到数据交接修正来源，不要绕过检查。

## 运行训练：五个步骤

### 1. 先固定 `train` 内部的验证切分

把 `train` 按 `component_id` 分成互不重叠的内部训练集和内部验证集，并立即固定。这样所有方案都在同一批组件上比较，验证集不会提前进入训练，同一组件的内容也不会同时出现在两边。

### 2. 训练冻结基础与 LoRA 两个编码器方案，以及评分器和基线

**先训练两个编码器方案。**

- **冻结基础方案**：固定共享预训练编码器的权重、分词器、预处理和池化，只在内部训练集上用标签训练评分器。
- **LoRA 方案**：沿用同一基础权重和分词器，只训练额外加上的低秩适配矩阵，基础权重保持冻结，再按相同方式训练评分器。适配器记录版本和哈希，属于编码器版本的一部分；去掉适配器后，预训练编码器仍是完整合规的编码器。

**评分器只看五个内容特征。** 正则化逻辑回归学习这五个特征的权重和偏置；原始分数是偏置加各特征乘权之和，再经 sigmoid 用于训练。`copying_positive` 记为 1，其他已裁决负例记为 0，`uncertain` 不参与；逻辑损失衡量预测与标签的偏差，并据此调整权重和偏置。

| 读者问题 | 含义 |
| --- | --- |
| 两边有多少相同的连续文字？ | `bilateral_min_coverage`：两侧至少 5 个非空白字符的精确匹配去重覆盖的较小值 |
| 字符片段有多相似？ | `max_char5_jaccard`：分块间非空白字符 5-gram 集合 Jaccard 最大值 |
| 编码向量有多接近？ | `max_cosine`：共享编码器分块余弦的最大值 |
| 这对比同 cohort 常见配对异常多少？ | `robust_cohort_anomaly`：相对同 cohort 参照配对相似度中位数的稳健异常度 |
| 异常度信号可用吗？ | `missingness_flag`：异常度不可用时为 1，否则为 0 |

缺失信号不能补零当作低风险：异常度不可用时记为 `0` 且 `missingness_flag=1`；其他必需信号缺失的样例标记为 `not_evaluated`，不评分。

**对照用来回答“提升从哪里来”。** 匹配的冻结基础方案与 LoRA 方案共用基础权重、训练数据、评分器训练方式和评估口径，唯一差别是有没有 LoRA，用来判断内部验证集上的提升是否确实来自 LoRA。完全哈希、词面相似度等简单基线和正则化逻辑回归基线用于确认更复杂的编码器是否真的带来提升。每个方案记录训练数据版本、基础模型与分词器版本、适配器版本与哈希、超参数、随机种子和计算成本；拟合和调参只用内部训练集，选择只看内部验证集。合成样例只能作为内部训练集的补充，不进入内部验证、校准或测试，也不进入正式指标。

### 3. 选出要部署的编码器

在固定内部验证集上比较各方案的平均精确率（AP，按不同分数阈值分步求和，分数相同的阈值不拆开），其他条件保持一致。AP 完全并列时，用事先登记并冻结的匹配推理成本——相同输入、硬件、运行时、批设置和重复次数下每对端到端延迟的中位数（ms/pair）——取更低者；如果并列方案的计时记录缺失或测量条件不匹配，必须先按同一预登记条件重新测量并冻结，才能继续选择，不能用其他指标顶替。仍精确相等才按稳定候选 ID 升序。规则在看到结果前确定，避免事后改变标准。

模型选择完成前，`calibration` 和 `test` 都不参与拟合、调参或选择；选定要部署的编码器后，才开始校准。这样验证结果不会被校准或测试信息污染。

### 4. 在独立校准集上拟合校准并冻结产物

- **评分器**：只用 `train` 完成最终拟合。
- **校准拟合**：只用 `calibration` 的 `fit` 分区拟合 Platt 映射 `sigmoid(slope * raw_score + intercept)`。
- **校准检查**：在互不交叉的 `check` 分区评估质量并选定目标精确率阈值（默认 90%）。每个支持分层（含 `global`）在 `fit`/`check` 两侧都至少需要 20 个正例、20 个负例和 5 个按 `component_id` 计数的独立组；Brier 和 log loss 不劣于常数 base-rate predictor 且分箱计数完整，才输出数值概率，否则只输出 `uncalibrated`。
- **冻结**：把编码器、评分器、校准器、质量报告和阈值一起固定。`calibration` 在这里只用于校准拟合与检查，不参与模型选择；`test` 没有校准分区，只在冻结后用于独立评估。

### 5. 冻结后做独立评估

由不参与拟合、选模和调阈值的一方在保留的 `test` 上评估冻结产物：读取 `test` 的交换记录、配套信息、侧别方向映射、分层、切分证明、gold spans、内容解析和覆盖记录，不重新拟合、不选模、不调阈值。评估结果用于最终报告；如果需要改变模型、校准或阈值，应产生新版本并重新独立评估。

## 怎样读结果

### 校准报告

读 `calibration_report.json` 时问自己四个问题：

1. **阈值能用吗？** 先看阈值状态；报告里的目标精确率始终是 `target_precision`（默认 `0.90`），阈值不可用时只说明原因，不会改变目标。
2. **每个分层有足够支持吗？** 确认 `fit`/`check` 两侧都达到最小正例、负例和独立组数；不支持的分层只输出 `uncalibrated`。
3. **概率质量比“常数预测”更好吗？** 只有在留出检查上不劣于常数 base-rate predictor 且分箱计数完整时才输出数值概率；数据不足时的数值是 `null`，不是 0。
4. **分数在适用范围内吗？** 范围外、不支持或质量不通过时没有概率；完全由共同来源或允许协作解释的对返回 `fully_explained`，不生成概率、区间或风险带。

只有评分器绑定通过、全局质量通过且 `global` 有支持时质量状态才是 `"verified"`，阈值状态还要阈值可用。`uncalibrated` 和 `fully_explained` 都不是低风险；风险带由下游审查系统决定，模型不输出风险带。

::: details 校准报告字段

- `threshold`：`status` 为 `"available"` 时才有 `raw_score_threshold`、`achieved_check_precision`、`check_positive_recall`、`check_pairs_at_or_above` 和 `check_positives_at_or_above`；为 `"unavailable"` 时这些值为 `null` 或 0，`target_precision` 仍是 `0.90`，`reason` 说明原因。
- `support`、`supported_strata`、`unsupported_strata`：每个支持分层（含 `global`）在 `fit`/`check` 两侧各需至少 20 个正例、20 个负例和 5 个按 `component_id` 计数的独立组。
- `quality`、`stratum_quality`：`status`、`n_held_out`、`brier`、`log_loss`、`ece`、`interval_coverage`、`reliability_bins` 及常数 base-rate predictor 的 Brier/log loss；`insufficient_data` 时数值为 `null`。
- `applicability_domain`：支持分层在 `fit` 上的原始分数范围；`excluded`：因 `uncertain`、合成或 `not_evaluated` 被排除的样例数。
:::

### 独立评估报告

读独立评估报告时按四个问题核对：

1. **模型在没见过的 `test` 上排序靠前吗？** 先看数据集构成、标签、排除项和切分来源，再看排序和审查容量指标，并与覆盖范围一起读。
2. **这些数字可信、适用于谁吗？** 看不确定性区间和切片；独立组不足时区间不可用，缺少分层标签时切片不可用，都不当作 0 或默认值。
3. **错误集中在哪里，证据能复核吗？** 看硬负例假阳性、群体过合并和假高风险、候选模式漏报，以及证据偏移和哈希有效性；未评估的配对不是低风险。
4. **比较和缺口清楚吗？** 看校准结果、缺失的消融族和计算成本；缺失结果标明原因，不当作已运行。

任何 `null`、`unavailable`、`insufficient_data` 或 `unknown` 都表示输入不足或不可用，不是零，也不是低风险。评分和报告只提供人工审查证据；相似度不能证明抄袭，最终判断和后果由授权审查者负责。

::: details 独立评估报告指标与字段

- 排序与容量：`average_precision`、`pr_auc`、每个 assignment 的 top-10 精确率/召回率、`recall_at_k`、`precision_at_capacity` 和冻结阈值下的目标精确率召回；check 上无可用阈值时标为 `unavailable_on_calibration`，回退到 AP、top-10 和序数结果。
- 不确定性：按 `component_id` 的 95% 聚类 bootstrap（默认 1000 次、种子 42）；少于 5 个独立组时状态为 `ci_unavailable`。
- 切片：`modality`、`language`、`length`、`cohort_size`、`assignment_family` 和组规模；缺失标签报告不可用。
- 错误与证据：六个硬负类的假阳性率、大型群体的过合并/假高风险率、`incomplete_coverage` 与配对/复制阳性召回、span 的精确率/召回率/平均 IoU/偏移有效性和哈希有效性；偏移/哈希有效性要求 100%。
- 校准与消融：校准状态计数、支持范围、适用域、`ablation_matrix_missing` 和确定性计算计数器（与只用于选型的推理成本不同）。
:::

## 附录：把行和列换算成原始字节坐标 {#appendix-byte-coordinates}

下面脚本只使用 Python 标准库，需要在已准备好的 `model/.venv` 环境中从仓库根目录运行。它不读取历史 `adjudications.json`，也不需要预先知道字节偏移；通过 `Path.read_bytes()` 建立行、Unicode scalar 和原始字节的映射，核对文件长度、SHA-256、严格 UTF-8 和 CRLF 边界，再把标准 span JSON 输出到 stdout，诊断信息输出到 stderr。`CASES` 里当前是 `syn2-ex-001` 的两侧；真实任务只需替换路径、`file_id`、期望哈希、长度和起止行列。

::: details 展开：可运行的原始字节坐标检查（在已准备好的 `model/.venv` 环境中从仓库根目录执行）

```sh
model/.venv/bin/python - <<'PY'
import hashlib, json, sys
from pathlib import Path

ROOT = Path.cwd()
CASES = [
    ("left", "syn2-file-001",
     "datasets/fixtures/m1-synthetic-v2/content/syn2-sub-001/syn2-file-001.txt",
     "0d2127f64e9c9f990290629b69a115c513f2065674be4acd9468af9f639c98d5",
     1162, (7, 0), (7, 280)),
    ("right", "syn2-file-002",
     "datasets/fixtures/m1-synthetic-v2/content/syn2-sub-002/syn2-file-002.txt",
     "156b14ed0db56bbf4b6deeec8ba90b3f7883ca3bbd6e9f3fc2d38b78a4c1e648",
     1086, (7, 0), (7, 280)),
]

def fail(message):
    raise SystemExit(message)

def index_lines(raw):
    text = raw.decode("utf-8")
    byte_at = [0]
    for char in text:
        byte_at.append(byte_at[-1] + len(char.encode("utf-8")))
    lines, start, number = [], 0, 1
    while start < len(text):
        end = start
        while end < len(text) and text[end] not in "\r\n":
            end += 1
        nxt = end
        if end < len(text):
            nxt = end + (2 if text[end] == "\r" and end + 1 < len(text) and text[end + 1] == "\n" else 1)
        lines.append((number, start, end, byte_at[start:end + 1]))
        start, number = nxt, number + 1
    return lines

def resolve(lines, position):
    line_no, column = position
    for number, start, end, offsets in lines:
        if number == line_no:
            if not 0 <= column <= end - start:
                fail(f"column {column} out of range on line {line_no}")
            return offsets[column]
    fail(f"line {line_no} not found")

def occurrences(data, piece):
    result, at = [], data.find(piece)
    while at >= 0:
        result.append(at)
        at = data.find(piece, at + 1)
    return result

spans, root = [], ROOT.resolve()
for side, file_id, rel_path, expected_sha, expected_len, start_pos, end_pos in CASES:
    path = (ROOT / rel_path).resolve(strict=True)
    path.relative_to(root)
    raw = path.read_bytes()
    if len(raw) != expected_len or hashlib.sha256(raw).hexdigest() != expected_sha:
        fail(f"{side} {file_id}: hash or length mismatch")
    lines = index_lines(raw)
    start_byte, end_byte = resolve(lines, start_pos), resolve(lines, end_pos)
    if not 0 <= start_byte < end_byte <= len(raw):
        fail(f"{side} {file_id}: invalid byte range")
    piece = raw[start_byte:end_byte]
    try:
        piece.decode("utf-8")
    except UnicodeDecodeError:
        fail(f"{side} {file_id}: range splits a UTF-8 scalar")
    for offset in (start_byte, end_byte):
        if 0 < offset < len(raw) and raw[offset - 1:offset] == b"\r" and raw[offset:offset + 1] == b"\n":
            fail(f"{side} {file_id}: range splits CRLF")
    crlf = raw.count(b"\r\n")
    lf = raw.count(b"\n") - crlf
    cr = raw.count(b"\r") - crlf
    print(
        f"{side} {file_id}: bytes={len(raw)} crlf={crlf} lf={lf} cr={cr} "
        f"span=[{start_byte},{end_byte}) slice_sha256={hashlib.sha256(piece).hexdigest()} "
        f"repeats={occurrences(raw, piece)}",
        file=sys.stderr,
    )
    spans.append({
        "side": side, "file_id": file_id, "content_sha256": expected_sha,
        "start_byte": start_byte, "end_byte": end_byte,
    })

spans.sort(key=lambda item: (item["side"], item["file_id"], item["start_byte"], item["end_byte"]))
print(json.dumps(spans, ensure_ascii=False, indent=2))
PY
```

:::
