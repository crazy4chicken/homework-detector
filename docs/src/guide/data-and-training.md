# 真实数据与模型训练

本文是一份面向数据准备、人工标注、模型开发和独立评估参与者的操作手册，说明真实学生作业数据如何被授权取得、标注、封装、切分、交给模型和评估，以及当前仓库中哪些命令已经存在、哪些步骤仍只有规范或部分代码。

贯穿全文的边界是：**相似度不能证明抄袭**。模型给出的原始分数、校准概率、证据片段和审查队列都只是授权人工审查者的证据支持；任何标签只能来自有记录的人工裁决，任何后果由人工决定。

::: warning 当前证据状态

仓库目前**没有真实同作业/cohort 数据包、没有真实人工裁决、没有锁定测试集、没有真实校准支持、也没有正式评估结果**。

- `datasets/fixtures/m1-synthetic-v1/` 与 `datasets/fixtures/m1-synthetic-v2/` 是已提交的合成开发夹具；它们使用历史夹具布局，不是正式数据包 schema 的证据，也不是 pilot 或模型效果证据。
- `model/fixtures/development.json` 是另一套仅用于模型离线 `debug`/`freeze`/`report` 的合成调试夹具；`model/artifacts/` 中的冻结产物只是合成 parity 产物。
- 真实数据的导入、人工标注、完整包 writer/reader、独立 validator、近重复检测、`component_id`、正式 split proof、真实训练与独立评估都还没有可执行的完整 CLI。不要为这些步骤编造命令、参数或输出。

:::

## 1. 当前状态与实际边界

| 层面 | 仓库中现在有什么 | 不能当作什么 |
| --- | --- | --- |
| 真实数据 | 无。数据应由数据负责人在被授权的 `DatasetScope` 内提供，仓库没有指定可下载的真实数据源。 | 不能把合成夹具当作 pilot、真实学生数据或锁定测试集。 |
| 公开夹具 | `datasets/fixtures/m1-synthetic-v1/`、`datasets/fixtures/m1-synthetic-v2/`；全部内容为生成内容，全部为 `train`，标注者是生成器。 | 不是正式包，不是人工裁决，不能用于校准、测试或效果声明。 |
| 模型调试夹具 | `model/fixtures/development.json`；`schema` 为 `homework-model.debug-fixture/1`，`synthetic` 为 `true`。 | 不是 `exchange.json` 数据包，不能直接用作数据集包输入。 |
| 模型产物 | `model/artifacts/encoder.json`、`scorer.json`、`calibrator.json`、`manifest.json`；离线合成 debug/freeze 使用的冻结产物。 | 当前 `scorer.json` 只供 parity 夹具使用，与已批准 v1 特征契约不兼容，不能作为真实评分器。 |
| 正式包 schema | 规范完整定义了七个根文件、原始 UTF-8 文件、canonical JSON、摘要、`development_subset` 和 split proof 字段。 | `datasets/src/package.rs` 只有部分校验类型；仓库没有完整 writer/reader/独立 validator CLI，且代码中仍有待清理的旧式 authorization/retention 字段。 |
| 真实训练/评估 | 无真实训练、真实校准、真实测试报告、M3 真实冻结或 M4/M5/M6 证据。 | 合成 `debug`/`report` 的数值和“ok”输出不是效果指标。 |

对读者而言，最重要的分界是：

1. **规范要求**：正式包必须满足什么、人工裁决必须记录什么、切分必须怎样避免泄漏、独立评估必须怎样冻结和报告。
2. **当前实现**：`model/` 中的合成调试入口、部分 Rust 类型与校验、少量 Python API。
3. **尚未实现**：真实数据导入/标注/包构建/独立验证/近重复检测/真实训练/真实评估的完整工具链。

## 2. 数据来源政策与存储边界

### 2.1 来源、范围与隐私

真实数据必须来自被授权的同一作业、同一 cohort 范围。范围由 `DatasetScope` 表达，字段为：

- `scope_id`
- `assignment_id`
- `cohort_ids`
- `cross_cohort_authorized`

约束如下：

- 所有提交和样例的 cohort 都必须被 `cohort_ids` 覆盖，assignment 必须等于 `assignment_id`。
- 跨 cohort 的配对只有在 `cross_cohort_authorized` 为 `true` 且相关 cohort 均被覆盖时才可处理；否则必须拒绝，返回不含原始内容的类型化错误。
- 只使用不透明 `submission_id`、`file_id`、`example_id`、`adjudication_id` 和可选的化名 `author_key`。不得把真实姓名、学号、邮箱、凭据、受保护属性或真实审查者身份写入包、断言、错误信息或日志。
- 身份映射、访问记录、原始日志、工作副本、归一化视图、缓存和派生特征都属于私有本地数据；它们继承原始内容的访问限制，不能提交到 Git。
- 不向第三方服务发送提交内容、摘录、偏移、嵌入或派生特征；不加遥测；离线运行。
- 错误只带静态或脱敏的 reason code，不携带原始内容、个人标识或可用于重建内容的片段。

仓库没有指定真实数据下载地址，也没有规定必须使用某个外部系统。真实数据由有权提供数据的一方在明确的作业/cohort 范围内交付；本页不提供任何“获取真实学生作业”的公开链接或抓取方式。

### 2.2 实际存储根与公开夹具

仓库根 `.gitignore` 已经将下列本地数据路径排除在版本控制之外：

- `datasets/raw/`
- `datasets/private/`

它们只是本地的 git-ignore 路径，**不是加密或访问控制机制**。必须另行使用操作系统权限、磁盘/备份保护和访问记录；不要读取、提交或复制不属于当前授权范围的内容。当前仓库没有已交付的真实数据，因此这些目录即使不存在也是正常的。

与私有工作根相对，以下路径是**已提交的公开夹具和模型调试输入**：

- `datasets/fixtures/m1-synthetic-v1/`：19 对、38 个生成文件的历史合成夹具。
- `datasets/fixtures/m1-synthetic-v2/`：22 对、44 个生成文件的历史合成夹具；内容包含文本、代码、混合 Markdown、多语言和边界样例，全部 `synthetic = true`、全部 `split = train`。
- `datasets/fixtures/m1-synthetic-v2/README.md`：夹具布局说明；其中 `adjudications.json` 是历史夹具名称，不是正式包要求的 `annotations.json`。
- `model/fixtures/development.json`：模型调试夹具，当前版本含 38 份合成提交和 32 条合成示例，覆盖 `train`、`calibration`、`test`，供 `debug`/`freeze`/`report` 使用；它不是正式数据包。
- `model/artifacts/`：由合成调试夹具生成的冻结产物目录，包含 `encoder.json`、`scorer.json`、`calibrator.json`、`manifest.json`。

`model/data/`、`model/private-data/` 和 `model/reports/` 也在 `model/.gitignore` 中被忽略，但它们不是数据集权威位置。真实数据准备和包管理应在 `datasets/` 的私有工作根或授权方指定的安全位置进行，避免把真实内容混入模型调试目录。

### 2.3 推荐受控工作区布局

下面的目录树是**推荐约定**，不是现有 CLI 会创建的固定路径，也不是正式包的强制结构。规范强制的是“正式包内部必须是什么样”，而不是本地工作区如何命名。

```text
datasets/
  raw/
    <batch-id>/
      source/                    # 原始 UTF-8 文件字节，保持不可变
  private/
    <batch-id>/
      identity/                  # 身份映射、所有权说明、访问记录；永不打进包或提交
      work/                      # 标注草稿、span 检查记录、分诊和冲突笔记、复审记录
      packages/
        <package-id>/<package-version>/   # full 正式包（含 test，限制访问）
      handoffs/
        <package-id>/<package-version>/   # development_subset（仅 train/calibration）
      eval/
        <run-or-report-id>/      # 独立评估运行记录、草稿/最终报告与复现材料
```

推荐原则：

- `datasets/raw/<batch-id>/source/` 保存从来源取得的精确原始字节；导入后只读。任何换行、BOM、空白或编码变化都会改变哈希。
- `datasets/private/<batch-id>/identity/` 保存真实身份与化名/不透明 ID 的映射；该目录的内容永远不能进入 `manifest.json`、`annotations.json`、数据包或公开文档。
- `datasets/private/.../work/` 保存标注过程笔记、冲突历史、人工日期与复核记录；正式包只保留 schema 允许的字段，工作笔记不能塞进 `exchange.json`。
- `packages/<package-id>/<package-version>/` 必须是下一节所述的严格包结构：根目录只允许七个根文件和 manifest 声明的原始内容文件，不能把工作笔记、日志或 symlink 放进去。
- `handoffs/` 只包含 `development_subset` 的再封存结果；`test` 行、标签、gold spans、内容引用、unit 分配和 resolver 访问都不得出现在交给模型开发的子集里。
- 所有目录的权限、备份、访问记录和清理策略由数据保管方执行；`.gitignore` 不能替代访问控制。

### 2.4 谁可以看到什么

| 角色/用途 | 可见内容 | 不可见或禁止的内容 |
| --- | --- | --- |
| 数据保管方与独立评估方（B） | 在授权范围内访问原始内容、`datasets/raw/` 与 `datasets/private/`、完整 `full` 包、test 划分、人工裁决与 gold spans；执行独立验证和冻结后测试评估。 | 不能把真实原文或身份映射提交到仓库；测试结果不得回写成模型开发输入；不能将逐例 test 数据交给模型方。 |
| 模型开发方（A）与开发交接 | `development_subset`：仅 `train` 与 `calibration` 行、对应 companion metadata、裁决/gold spans、strata、内容引用和允许的 resolver 访问；冻结后在 M5 只接收聚合报告用于核对 provenance。 | test 行、test 标签、test gold spans、test 内容引用、test unit 分配和 test resolver 访问；真实身份映射；私有工作日志。 |
| Lead 与运行时集成 | 经授权和冻结的流水线/证据/覆盖/穷尽参考输入，以及开发交接所需的版本化输入；按已冻结 manifest、artifact 和 split proof 核对。 | test 内容不得经开发交接进入模型侧；不得在未冻结或未授权时读取原始内容。 |
| 授权人工审查者 | 经授权工作流提供的证据片段、原始偏移、哈希校验结果、替代解释和限制；审查决定由人工记录并保留。 | 不通过训练页面直接读取训练原始数据；不见无授权内容；不把相似度当作抄袭结论。 |
| 公开文档/仓库读者 | 已提交的公开合成夹具、公开样例和聚合说明。 | 真实操作数据、直接身份、凭据、私有 scope 记录和工作日志。 |

## 3. 正式数据包：必需文件、字段与版本

### 3.1 包根布局（规范强制）

正式 `full` 或 `development_subset` 包的根目录只允许以下七个 JSON 文件，以及 `manifest.json` 声明的原始 UTF-8 内容文件：

```text
<package-root>/
  manifest.json
  annotations.json
  companion_metadata.json
  content_manifest.json
  exchange.json
  split_proof.json
  digests.json
  <manifest 声明的原始 UTF-8 内容文件，通常位于 content/ 下>
```

规则：

- 不能有额外文件、缺失文件、重复文件或符号链接；内容路径不能与七个保留的根文件名冲突。
- 内容文件必须是包相对的 canonical 路径，不能是绝对路径、不能含 `..` 遍历、不能通过 symlink 逃出包根。
- 原文必须保持字节精确：不得重新编码、不得截断、不得为了格式统一而改写换行或空白。
- 每个文件必须是合法 UTF-8，字节长度等于 manifest 的 `byte_length`，SHA-256 等于 `content_sha256`。
- 限制在接收前强制检查：最多 `500` 个 submissions，每个解码后文件最多 `1 MiB`，包括共享来源在内的总解码字节最多 `32 MiB`。单文件超限以脱敏原因隔离；总量超限在验收前拒绝整个包；限制绝不通过截断实现。
- 所有 JSON 使用 `homework-datasets/canonical-json/v1` 序列化；所有摘要都是对**确切文件字节**的 lowercase hex SHA-256。

### 3.2 `manifest.json`

成员顺序固定为：

`schema_version`, `package_id`, `package_version`, `package_kind`, `ontology_version`, `scope`, `submissions`

其中：

- `schema_version`：`"1"`。
- `package_id`、`package_version`：非空、不可变 token；任何字节变化都必须产生新的 `package_version`。
- `package_kind`：`"full"` 或 `"development_subset"`。
- `ontology_version`：非空版本 token；当前为 `"homework-ontology/1"`。
- `scope`：`scope_id`, `assignment_id`, `cohort_ids`（按 UTF-8 字节升序）, `cross_cohort_authorized`。
- `submissions`：按 `submission_id` 升序；每项含 `submission_id`、可选 `author_key`（缺失时省略，存在时紧接 `submission_id`）、`cohort_id`、`assignment_id`、`files`。`files` 按 `path` 升序。
- 每个 file reference 的字段为：`file_id`, `path`, `media_type`, `encoding`, `byte_length`, `content_sha256`。`media_type` 为 `text`、`code` 或 `mixed`；`encoding` 声明 UTF-8。
- 所有 submission 的 cohort 必须被 `scope.cohort_ids` 覆盖，assignment 必须等于 `scope.assignment_id`。
- 包中不得出现直接身份、凭据、受保护属性，或超出可选化名 `author_key` 的作者—提交映射。

### 3.3 `annotations.json`

成员顺序固定为：

`schema_version`, `ontology_version`, `annotations`, `conflict_resolutions`

- `schema_version` 为 `"1"`；`ontology_version` 与 manifest 一致。
- `annotations` 是按键 `adjudication_id` 排序的 map；每条 annotation 的成员顺序为：
  - `adjudication_id`
  - `left_id`
  - `right_id`
  - `group_id`（字符串或 `null`）
  - `label`（五个规范标签之一）
  - `hard_negative_class`（六个硬负类之一或 `null`）
  - `adjudicator`
  - `adjudicated_on`（ISO `YYYY-MM-DD`）
  - `definition_version`（必须等于包的 `ontology_version`）
  - `rationale`
  - `supporting_spans`
- `supporting_spans` 按 `(side, file_id, start_byte, end_byte)` 排序；每个 span 含：
  - `side`：`left` 或 `right`
  - `file_id`
  - `content_sha256`：整份原始文件的 SHA-256
  - `start_byte`、`end_byte`：零基半开原始字节区间 `[start_byte, end_byte)`，必须满足 `start_byte < end_byte`
- 每个被接受样例必须有非空、可解析到原始字节的 supporting spans；`uncertain` 留在独立类别中，不转为正例或负例。
- `conflict_resolutions` 按 `conflict_key` 排序；每条含：
  - `conflict_key`
  - `prior_adjudication_ids`（升序、无重复、至少两个）
  - `resolved_adjudication_id`（不能出现在 prior 中）
  - `resolved_label`
  - `resolving_adjudicator`
  - `resolved_on`
  - `definition_version`
  - `rationale`
- 解决记录的 provenance 必须与对应 resolving annotation 的 adjudicator、日期、版本和 rationale 一致；旧冲突记录保留在版本历史中，不原地改写。

历史夹具 `m1-synthetic-v2/adjudications.json` 不是这个 schema：它没有每条 annotation 的 `label` 和 `hard_negative_class`，也没有 `schema_version`、`conflict_resolutions` 或正式包其他根文件。不要把历史夹具直接当成 `annotations.json`。

### 3.4 `companion_metadata.json`

顶层是按 `example_id` 升序的 map，每个 entry 独立于 exchange，字段顺序为：

`hard_negative_class`, `synthetic`, `adjudication_id`, `component_id`, `stratum`, `calibration_part`, `generation_provenance`

- `hard_negative_class`：六个精确类别之一或 `null`。
- `synthetic`：布尔值。
- `adjudication_id`：必须能解析到 `annotations.json` 中的 annotation。
- `component_id`：由泄漏图连通分量计算的 `component-...` 标识（见第 7.2 节）；用于独立验证、校准支持组计数和评估 bootstrap，**不是模型特征，也不进入六字段 exchange**。
- `stratum`：对象，字段为 `modality`, `language`, `length_regime`, `cohort_size_regime`, `group_size_regime`, `assignment_family`；每个值为字符串或 `null`，缺失标签作为 unsupported slice 报告。
- `calibration_part`：`"fit"`、`"check"` 或 `null`；仅当对应 exchange 行 `split` 为 `calibration` 时必须非空，其他 split 必须为 `null`。
- `generation_provenance`：仅当 `synthetic` 为 `true` 时非空；字段为 `generator_name`, `generator_source`, `generator_source_sha256`, `command`, `deterministic`, `seed`, `generated_on`, `method`。

模型开发交接中必须隐去 test 行的 companion metadata。

### 3.5 `content_manifest.json`

只有一个成员 `entries`，按 `(example_id, side, file_id)` 排序；每项含：

`example_id`, `side`, `file_id`, `cohort_id`, `content_sha256`, `byte_length`

它只记录内容引用和完整性信息，绝不嵌入原始内容。

### 3.6 `exchange.json`

只有一个成员 `examples`，按 `example_id` 升序；每行严格保持六个字段且顺序固定：

`example_id`, `left_id`, `right_id`, `label`, `split`, `source_group_id`

`label` 只能是五个规范标签；`split` 只能是 `train`、`calibration`、`test`。不能向 exchange 行加入 companion metadata、strata、裁决、proof、component 或其他字段。左右交换不产生第二个配对。

### 3.7 `split_proof.json`

成员顺序固定为：

1. `policy_version`
2. `seed`
3. `ontology_version`
4. `near_duplicate_version`
5. `counts_by_split`
6. `unit_assignments`
7. `target_group_counts`
8. `actual_group_counts`
9. `target_example_counts`
10. `group_count_deviations`
11. `forced_constraints`
12. `hard_negative_class_counts`
13. `calibration_fit_component_ids`
14. `calibration_check_component_ids`
15. `calibration_fit_group_count`
16. `calibration_check_group_count`
17. `calibration_fit_example_count`
18. `calibration_check_example_count`
19. `blocked_or_unsupported_strata`
20. `zero_crossing_verified`
21. `near_duplicate_edges_crossing_splits`
22. `synthetic_train_only_verified`
23. `held_out_unit_kind`
24. `exchange_sha256`
25. `metadata_sha256`
26. `adjudication_sha256`
27. `content_manifest_sha256`
28. `immutable_version`
29. `package_kind`
30. `source_package_sha256`
31. `source_split_proof_sha256`

关键语义：

- `policy_version` 为 `"grouped-split/1"`；`near_duplicate_version` 为 `"homework-datasets/near-duplicate/v1"`；`immutable_version` 为 `"split-proof/" + package_version`。
- 每个 split map 的顺序为 `train`, `calibration`, `test`；`development_subset` 省略 `test` 键。`hard_negative_class_counts` 按六个硬负类顺序记录每个 split 的样例数。
- `unit_assignments` 按 `(kind, id)` 排序；`calibration_fit_component_ids` 与 `calibration_check_component_ids` 使用 canonical component ID，并按第 7.3 节的 canonical eligible order 排列。
- `near_duplicate_edges_crossing_splits` 必须为 `0`；`zero_crossing_verified` 和 `synthetic_train_only_verified` 只有在验证通过后才为 `true`。
- 四个 artifact 摘要是 canonical JSON v1 字节的 SHA-256，分别对应 `exchange.json`、companion metadata、annotations 和 `content_manifest.json`。
- proof 记录 test 行在拟合、校准和阈值选择之前已经分配；该记录不嵌入 exchange 行。
- `full` 包的 `source_package_sha256` 与 `source_split_proof_sha256` 为 `null`；`development_subset` 使用完整包的 `package_sha256` 和完整 `split_proof.json` 的 SHA-256。

### 3.8 `digests.json`

成员顺序固定为：

`package_id`, `package_version`, `package_sha256`, `entries`

- `entries` 是按包相对路径排序的 map，覆盖：
  - `manifest.json`
  - `annotations.json`
  - `companion_metadata.json`
  - `content_manifest.json`
  - `exchange.json`
  - `split_proof.json`
  - 每个原始内容文件恰好一次
- `entries` **不包含 `digests.json` 自身**，不使用自引用。
- `package_sha256` 是以下字节的 lowercase SHA-256：
  - UTF-8 前缀 `homework-datasets/package-digest/v1\n`
  - 紧接着是 canonical JSON v1 字节的 `{"package_id": <id>, "package_version": <version>, "entries": <entries>}`（即去掉 `package_sha256` 后的同一对象，成员顺序固定为 `package_id`, `package_version`, `entries`）。
- 独立验证必须重算每个 entry digest、检查确切文件集（不允许多余、缺失或意外文件）、重算 `package_sha256`，并与 `manifest.json` 的 identity/version 对比；任何不匹配都必须 fail closed 并返回类型化原因。

### 3.9 Canonical JSON 与版本规则

`homework-datasets/canonical-json/v1` 的要求：

- 紧凑 UTF-8 JSON，无无意义空白。
- 字符串只转义 `"`、`\`、换行、回车、制表符和其他控制字符（控制字符写作 lowercase `\u00xx`）；非 ASCII scalar 直接以 UTF-8 原样输出。
- 布尔和 `null` 使用小写。
- 对象成员按每个记录规定的固定顺序输出；map key 按 UTF-8 字节升序，例外是显式排序的 per-split map（`train`, `calibration`, `test`）和 `hard_negative_class_counts`（六个硬负类顺序）。
- 数组按各字段规定排序；所有摘要为 lowercase hex。
- 版本标识：
  - 包与 annotation 的 `schema_version` 为 `"1"`。
  - `ontology_version` 当前为 `"homework-ontology/1"`。
  - 切分策略为 `"grouped-split/1"`。
  - 近重复检测为 `"homework-datasets/near-duplicate/v1"`。
  - component ID 域为 `"homework-datasets/component-id/v1"`。
  - 任何字节变化都必须产生新的 `package_version`；相同已接受输入与版本必须重建出字节完全一致的产物。
  - 任何 encoder、normalization、chunking、candidate generation、scorer、calibration 或 threshold 变化都产生新版本，并使受影响的效果声明失效。

### 3.10 `development_subset` 交付语义

`package_kind: "development_subset"` 是只含 `train` 与 `calibration` 行的独立包：

- `manifest.json` 只包含被包含行引用到的 submissions/files。
- `exchange.json`、`annotations.json`、`companion_metadata.json`、`content_manifest.json` 和原始内容中不得出现任何 test 行、test 标签、test gold spans、test 内容引用、test unit 身份或 test resolver 访问。
- 使用新的 `package_id`/`package_version`，所有 artifact 在子集上重新封存。
- `split_proof.json` 的 per-split map 省略 `test`，复制完整 proof 的 `train`/`calibration` 目标/实际计数、强制约束、校准 fit/check 分区和 component ID；重新计算子集 artifact digest，并验证子集零跨 split 和 synthetic-train-only 约束。
- `hard_negative_class_counts` 只保留每个类别的 `train`/`calibration` 键。
- `package_kind` 为 `"development_subset"`；`source_package_sha256` 指向完整包的 `package_sha256`；`source_split_proof_sha256` 指向完整 `split_proof.json` 字节的 SHA-256；`immutable_version` 仍为 `"split-proof/" + package_version`。
- 完整包的 test split 在评估时由 B 单独提供；结果绝不写回 development subset 输入。

### 3.11 当前实现的缺口

不要把规范字段当作已经可调用的功能：

- `datasets/src/package.rs` 有 `PackageManifest`、`PackageDigestManifest`、annotation/companion 验证等部分类型与检查，但仍保留旧式 authorization/approval/retention 字段，且 digest 必需列表等与最新包 schema 尚需对齐（见 `datasets/datasets.task.md` 与 `datasets/decisions/M6.3-B-acceptance-evidence-index.md`）。
- 没有完整的真实包 writer/reader、独立 canonical JSON/digest validator、近重复检测器、`component_id` 传播、正式 split proof 生成器或 development-subset 生成器 CLI。
- `model/src/homework_model/pilot_package.py` 仍要求旧式 `--grants`、authorization 和 retention expiry 字段；这是当前实现限制，不是新规范要求。
- 不要使用任何虚构的 `validate`、`annotate`、`import`、`train` 或 `evaluate` 命令。

## 4. 人工标注：固定量、拟合量、标签与证据

### 4.1 什么由人固定，什么由数据拟合

| 类型 | 内容 | 来源/划分 |
| --- | --- | --- |
| 固定量 | 原始字节、文件 SHA-256、人工标签与裁决、定义版本、标签本体、normalization/chunking 视图、共享 encoder 的权重/tokenizer/预处理/pooling/adapter、特征名称与定义、split 策略/seed、component 单元、校准支持门槛与适用域规则、评估协议、冻结阈值策略 | 版本化协议或人工裁决；不通过训练估计 |
| 拟合量 | 线性 scorer 的五个权重和偏置 `b` | 只由 `train` 划分估计 |
| 拟合量 | Platt 校准参数 `slope` 和 `intercept` | 只由 `calibration` 的 `fit` 分区估计 |
| 隔离实验 | 可选 LoRA adapter | 只可在开发/train 数据上训练并记录数据/适配器版本与超参数；一旦采用必须成为共享 encoder 版本的一部分，对全部内容使用同一套参数 |

模型的任务不是简单判断“像不像”，而是在高相似度的 `copying_positive` 与高相似度的共同来源/获准协作硬负例之间学习如何组合内容证据。标签不能由相似度、原始分、校准概率或模型排名自动创建或升级。

### 4.2 标签本体（精确值）

| 精确标签 | 含义 | 约束 |
| --- | --- | --- |
| `copying_positive` | 人工裁决确认存在复制证据，且已按作业政策排除共同来源、许可、允许协作、往年授权复用和生成代码等解释。 | 必须有支持结论的原始字节 span；`hard_negative_class` 必须为 `null`。 |
| `shared_source_negative` | 重叠可由共同来源解释，例如 starter 模板、公共库/样板、引用或许可材料、往年授权复用或生成代码。 | 不得与 `copying_positive` 合并；通常附相应 `hard_negative_class`。 |
| `permitted_collaboration_negative` | 作业政策明确允许的结对/小组协作导致相似。 | 通常附 `PermittedGroupWork`；不得改成复制正例。 |
| `unrelated_negative` | 经人工检查，未发现共享来源或具体复制证据的无关负例。 | 不得仅因“分数低”自动归入；应有支持判断的 span/理由。 |
| `uncertain` | 证据不足、来源解释无法排除或裁决仍有分歧。 | 单独保留；不进入正负类拟合与指标分母；不得借 hard-negative 类别转成负例或正例。 |

### 4.3 Hard-negative 类别（精确值）

六个类别的精确字符串与顺序固定为：

| 精确类别 | 典型含义 |
| --- | --- |
| `StarterFileOrTemplate` | 课程 starter、初始模板、脚手架文件或教师发放样例。 |
| `CommonLibraryOrBoilerplate` | 公共库、常用工具函数、样板代码或广泛存在的实现。 |
| `CitedOrLicensedMaterial` | 被引用、许可或被允许使用的材料。 |
| `PermittedGroupWork` | 作业政策允许的小组/结对协作。 |
| `PriorYearAuthorizedReuse` | 获授权的往年复用或共享参考实现。 |
| `GeneratedCode` | 代码生成器、脚手架或统一生成流程产生的代码。 |

一致性规则：

- 非 `null` 的 `hard_negative_class` 只能附在负例上（`shared_source_negative`、`permitted_collaboration_negative` 或 `unrelated_negative`）；`copying_positive` 必须为 `null`；`uncertain` 不参与正负类，也不能带类别来“降级”为负例（当前 evaluator 会对 `copying_positive` 或 `uncertain` 携带非空类别返回 `conflicting_companion_metadata`）。
- 六个类别必须保留，不得合并；评估中某类别缺失时记录为 documented gap，其 false-positive rate 报告为不可用，绝不报告为 `0.0`。
- 是否标为共同来源负例、允许协作负例还是 `uncertain` 必须由人工根据来源和政策决定；类别本身不替代解释。

### 4.4 其他精确标识

| 标识 | 取值/含义 |
| --- | --- |
| `split` | `train`、`calibration`、`test` |
| `calibration_part` | `fit`、`check`（仅 `calibration` 行非空） |
| `package_kind` | `full`、`development_subset` |
| `LeakageUnitKind` | `Author`、`CopyingCluster`、`NearDuplicateCluster`、`SharedSourceTemplate` |
| `held_out_unit_kind` | `Time`、`Offering` |
| `component_id` | `"component-"` + lowercase SHA-256（成员集合的确定性摘要），用于泄漏验证、校准支持组和评估 bootstrap |
| `source_group_id` | exchange 中保留的源分组标签；一个 component 可以包含多个 `source_group_id` |
| `adjudication_id` | 人工裁决记录 ID；与 `example_id`、`submission_id`、`file_id` 一样是不透明标识，不能作为模型特征 |
| 校准状态 | `calibrated`、`uncalibrated`、`fully_explained` |
| 不可评分原因 | 目标契约中的 `not_evaluated`（缺少非 anomaly 必需信号等）不得被静默补零或当作低风险 |

### 4.5 可允许证据与理由

允许作为裁决依据的内容：

- 原始 UTF-8 文件的精确字节、两份文件在 `left`/`right` 两侧的对应片段及其原始字节区间；
- 作业政策、starter/模板、公共库/样板、引用/许可材料、允许协作规则、往年授权复用和生成器说明；
- 人工调查得到的来源、许可和协作事实，以及对应的 span 和解释。

不允许：

- 用模型分数、相似度阈值或排名直接决定标签；
- 用归一化文本、分块偏移、行号或片段哈希代替原始字节 span；
- 把文件名、提交时间、作者键、审查者身份、提交顺序当作复制证据或模型特征；
- 为了标记 span 而向原始文件写入注释、修改换行/空白/BOM 或重新编码；
- 在理由中写入真实姓名、学号、邮箱、凭据或未授权内容。

每条裁决必须记录：

- `adjudicator`：化名或角色 ID，不写真实身份；
- `adjudicated_on`：实际人工裁决日期，ISO `YYYY-MM-DD`；
- `definition_version`：当时使用的定义版本，必须与包的 `ontology_version` 一致；
- `rationale`：具体说明哪些原文片段支持结论、为什么排除或纳入模板/公共库/许可/协作/复用/生成代码等解释；正例说明两侧对应关系，负例说明为什么不是复制，`uncertain` 说明缺失证据或分歧；
- `left_id`、`right_id`、可选 `group_id` 和 `supporting_spans`：能定位到该样例的配对/组和原始字节证据。

## 5. 完整人工标注流程

### 5.1 确认范围与选择候选配对

1. 先确认授权范围：`scope_id`、`assignment_id`、`cohort_ids` 和 `cross_cohort_authorized`。任何不在范围内或未授权的跨 cohort 请求都停止并记录拒绝，不读取或写入原始内容。
2. 明确作业政策上下文：starter/模板、允许的公共库、引用/许可规则、是否允许结对/小组协作、往年授权复用规则、是否允许代码生成，以及作业所属的 assignment family、语言和模态。
3. 选择候选配对：
   - 配对是提交的无序对；同一对交换左右不产生第二条样本。`example_id` 唯一；同一无序对或同一 `group_id` 出现不同标签时，必须在入库前由人工解决冲突。
   - 可以从穷尽配对或候选生成结果中选取待审查配对，但候选/排序结果只用于安排审查，不用于自动产生标签。若使用候选模式，必须记录覆盖范围和被跳过的配对，不能把未评估配对当作低风险。
   - 除潜在正例外，应有意纳入所有硬负例类型（starter/template、common library/boilerplate、cited/licensed、permitted group work、prior-year reuse、generated code）以及无关负例和证据不足的 `uncertain`；缺少某类的数据时记录为覆盖缺口，而不是伪造类别。
   - 不要只挑最高相似度的配对；低相似度但具有政策含义的负例、高相似度的共同来源样例和跨文件/多文件提交对同样重要。
4. 记录上下文：每条样例最终关联到具体提交、文件、事件和作业/cohort 范围；记录两侧提交所属 cohort/assignment、`source_group_id`、可选 `group_id` 和适用的 `LeakageUnit`（`Author`、`CopyingCluster`、`NearDuplicateCluster`、`SharedSourceTemplate`）。这些关系只用于分组、切分、校准范围和审计，不得进入模型特征。外部或跨文件上下文放在私有工作记录中；正式包只保留 schema 字段和不透明 ID。

### 5.2 固定原始字节、标识与不可变哈希

1. 从授权来源复制原始文件到 `datasets/raw/<batch-id>/source/` 或授权的等价比对位置；复制后只读，不再编辑。
2. 为提交和文件分配不透明 ID（例如 `submission_id`、`file_id`），不把学号/邮箱/姓名编码进 ID。真实身份映射只保存在 `datasets/private/.../identity/`。
3. 对整份原文件字节计算 SHA-256 和字节长度：
   - 哈希对象是文件的确切字节，不是解码文本、归一化文本、分块文本或片段拼接。
   - 不改变换行（`\n` 与 `\r\n` 不同）、BOM、尾部换行、空白或标点；只要改一个字节，文件哈希和所有受影响偏移都会改变。
   - `content_sha256` 在每个 span 中引用的是整份文件的哈希，不是片段哈希。
4. 将原始文件复制到包的 canonical 路径时再次核对长度与 SHA-256；任何不一致都 fail closed，不截断、不近似匹配。
5. 内容完全相同的两个不同提交可以保留不同 `submission_id`/`file_id`，但共享的 `content_sha256` 会在泄漏图中把相关样例连在一起；不得为了拆分而偷偷改写其中一份内容。

### 5.3 判定标签与 hard-negative 类别

1. 人工逐对阅读两侧原始内容和作业政策上下文，先检查常见解释（starter、公共库、许可、允许协作、往年代码、生成器），再判断是否存在可定位的复制证据。
2. 如果存在复制证据且排除其他解释，可记录 `copying_positive`；必须能指出两侧的原始字节 span，并说明对应关系。没有 span 或只有“整体相似”不能支持正例。
3. 如果重叠由共同来源或允许协作解释，分别记录 `shared_source_negative` 或 `permitted_collaboration_negative`，并附对应 hard-negative 类别；不要把共同来源合并为正例。
4. 如果人工检查后未发现共享来源或具体复制证据，记录 `unrelated_negative`；如果无法确定来源解释或裁决存在分歧，记录 `uncertain`。不要用“分数很低”替代人工判断。
5. 记录裁决人、实际日期、定义版本和具体理由。理由应让另一位审查者在不看模型分数的情况下复核。

### 5.4 在左右两侧分别手工标记任意原始字节区间

span 规范是：

- 零基半开区间 `[start_byte, end_byte)`；
- 偏移对象是**原始文件的 UTF-8 字节**，不是 Python 字符下标、不是行号、不是归一化文本偏移、不是 chunk 边界；
- 每个 span 独立记录 `side`、`file_id`、`content_sha256`、`start_byte`、`end_byte`；
- `0 <= start_byte < end_byte <= byte_length`；建议端点落在 UTF-8 scalar 边界，避免截断多字节字符（规范强制有效字节区间，人工证据应保证片段可读）；
- 两侧文件长度和位置通常不同，因此左、右 span 必须**分别**定位；即使两份文件完全相同，也要分别记录两个 span；
- 一个样例可以包含多个 span，按 `(side, file_id, start_byte, end_byte)` 排序；不要用片段哈希替代整文件 `content_sha256`，但可在私有工作记录中额外保存片段哈希用于自检。

人工定位步骤：

1. 用字节模式或只读脚本打开原文件，打印每行/每个锚点的**字节起始和结束偏移**。不要用会改写换行或编码的编辑器打开后保存。
2. 确定要标记的文本在左侧文件和右侧文件中的实际起点和终点；记录开始字节和结束字节。区间是否包含行尾换行由人工决定并保持记录一致；不要猜。
3. 处理重复文本：同一字符串可能在文件中出现多次。必须枚举所有出现位置，结合上下文、行号和前后文选择正确的一次，不能直接取第一次 `.find()` 的结果。
4. 处理非 ASCII：中文字符、重音字符、弯引号、破折号和 emoji 都占多个 UTF-8 字节。字符下标与字节偏移不同；使用 `len(ch.encode("utf-8"))` 累计字节，不要用字符串索引当作 `start_byte`。
5. 分别对左右两侧执行以上步骤；对复制正例，span 应覆盖支持对应关系的实际片段；对共同来源/允许协作/无关负例，span 应覆盖支持该裁决的被检查片段；`uncertain` 也应有支持“证据不足/需复审”的实际片段。不要虚构不存在的对应片段。
6. 对每个 span 做四项检查：整文件哈希与长度、`start_byte < end_byte <= len(raw)`、切片能按 UTF-8 解码、切片内容与记录的理由相符。任何一项失败都停止修正，不要记录“近似”偏移。
7. 若原始文件因任何原因发生变化，旧 span 和旧哈希失效；停止使用旧记录，生成新版本并重新审查，不原地修改旧版本。

### 5.5 在合成夹具上离线检查偏移、重复文本与非 ASCII

以下片段只使用 Python 标准库，通过 `model/` 目录下的 `uv` 环境运行，不联网、不改写文件；它读取仓库中实际存在的合成夹具并完成一次完整校验，同时演示重复匹配和非 ASCII 字符的字符索引与原始字节偏移差异。运行前需要 `model/.venv` 已按锁文件准备好；`--no-sync` 避免本次执行改动环境。

从仓库根目录执行：

```sh
cd model
uv run --locked --no-sync python - <<'PY'
import hashlib
import json
from pathlib import Path

ROOT = Path("../datasets/fixtures/m1-synthetic-v2")

def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()

def load(name: str):
    return json.loads((ROOT / name).read_text(encoding="utf-8"))

def find_all(raw: bytes, needle: bytes) -> list[int]:
    hits, start = [], 0
    while True:
        pos = raw.find(needle, start)
        if pos < 0:
            return hits
        hits.append(pos)
        start = pos + 1

def check_range(raw: bytes, start: int, end: int, label: str) -> bytes:
    assert 0 <= start < end <= len(raw), "range must satisfy 0 <= start < end <= len(raw)"
    piece = raw[start:end]
    try:
        text = piece.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise SystemExit(f"{label}: range splits a UTF-8 scalar at byte {start + exc.start}") from exc
    print(f"{label}: [{start}, {end}) bytes={len(piece)} sha256={sha256(piece)}")
    print("  slice:", repr(text[:120]))
    return piece

exchange = load("exchange.json")["examples"]
row = next(item for item in exchange if item["example_id"] == "syn2-ex-001")
meta = load("companion_metadata.json")[row["example_id"]]
adj = load("adjudications.json")[meta["adjudication_id"]]
manifest = load("content_manifest.json")
files = {item["file_id"]: item for item in manifest["files"]}
by_side = {"left": row["left_id"], "right": row["right_id"]}

print("record:", row)
print("meta:", meta)
print("annotation:", {k: adj[k] for k in ("adjudication_id", "adjudicator", "adjudicated_on", "definition_version")})

raw_by_side = {}
for span in adj["supporting_spans"]:
    file_ref = files[span["file_id"]]
    assert file_ref["submission_id"] == by_side[span["side"]]
    raw = (ROOT / file_ref["path"]).read_bytes()
    raw_by_side[span["side"]] = raw
    assert sha256(raw) == file_ref["content_sha256"] == span["content_sha256"]
    assert len(raw) == file_ref["byte_length"]
    raw.decode("utf-8")
    print(f"\n{span['side']}: {file_ref['path']} bytes={len(raw)} sha256={sha256(raw)}")
    offset = 0
    for number, line in enumerate(raw.splitlines(keepends=True), 1):
        if offset <= span["start_byte"] < offset + len(line):
            print(f"  start line {number}: line bytes [{offset}, {offset + len(line)})")
        offset += len(line)
    check_range(raw, span["start_byte"], span["end_byte"], f"{span['side']} gold span")

left = raw_by_side["left"]
left_span = next(s for s in adj["supporting_spans"] if s["side"] == "left")
right_span = next(s for s in adj["supporting_spans"] if s["side"] == "right")
print("\nboth slices equal:", left[left_span["start_byte"]:left_span["end_byte"]] == raw_by_side["right"][right_span["start_byte"]:right_span["end_byte"]])

# 重复文本：枚举所有出现位置，再按上下文或 occurrence 选择。
needle = "survey".encode("utf-8")
hits = find_all(left, needle)
print("\n'survey' occurrences in left file:", [(p, p + len(needle)) for p in hits])
chosen = 1  # 不盲目取第一次出现
start = hits[chosen]
check_range(left, start, start + len(needle), f"occurrence[{chosen}] of 'survey'")

# 非 ASCII：字符下标不是原始 UTF-8 字节偏移。
non_ascii_ref = files["syn2-file-041"]
non_ascii = (ROOT / non_ascii_ref["path"]).read_bytes()
assert sha256(non_ascii) == non_ascii_ref["content_sha256"]
text = non_ascii.decode("utf-8")
anchor = "🧭"
char_at = text.index(anchor)
byte_at = len(text[:char_at].encode("utf-8"))
print(f"\nnon-ASCII file: {non_ascii_ref['path']}")
print(f"{anchor!r}: char index={char_at}, raw byte offset={byte_at}, utf8 bytes={len(anchor.encode('utf-8'))}")
for i, ch in enumerate("café"):
    print(f"  char[{i}]={ch!r} utf8_bytes={len(ch.encode('utf-8'))}")
print("emoji byte length:", len("🧭".encode("utf-8")))
PY
```

该片段只用于只读审计仓库中的合成夹具，不能用于真实人工标注，也不能通过“把 `ROOT` 替换成工作区路径”改造成真实标注流程：它依赖历史夹具 JSON，并会打印切片文本，不满足真实工作的参数化与隐私要求。真实数据的显式双侧区间检查片段见下一节。

### 5.6 真实人工标注：显式双侧区间检查与 `supporting_spans` 生成

真实人工标注不读取历史夹具 JSON 或训练输入。下面只有一个可从仓库根目录运行的 shell 代码块，通过 `model/` 的 `uv` 环境和标准库 heredoc 执行；不写文件、不创建临时目录、不保留请求/结果 schema，也不打印任何原文。脚本从两个显式元组读取 `(side, file_id, path, content_sha256, byte_length, start_byte, end_byte)`，校验每个文件的原始字节长度、SHA-256 和严格 UTF-8，报告原始行结束符计数（`\r\n`、单独 `\n`、单独 `\r`），拒绝落在 CRLF 中间或 UTF-8 scalar 中间的区间，并以字节偏移列出所选切片的重复出现位置；这些诊断只写到 stderr，不含原文。

stdout 只输出可直接复制到 `annotations.json` annotation 的 `supporting_spans` JSON 数组，字段严格为 `side`、`file_id`、`content_sha256`、`start_byte`、`end_byte`，按 `(side, file_id, start_byte, end_byte)` 排序。对重复文本，`repeat_offsets` 会列出同一原始片段在文件中的所有出现位置；正式 span 仍由元组中的显式 `start_byte`/`end_byte` 选定，不依赖隐式文本查找。若真实文件使用 CRLF，原始字节偏移必须按包含 `\r\n` 的完整字节计算，不能把行结束符拆开；坐标由文件字节直接指定，不能用编辑器重存或替换换行符。

以下元组使用仓库中 `syn2-ex-001` 夹具的实际源文件：左侧文件长 1162 字节，第 7 行共享段落正文为 280 个 ASCII 字符，原始字节区间 `[662, 942)`；右侧文件长 1086 字节，第 7 行相同正文为 280 个 ASCII 字符，原始字节区间 `[572, 852)`；两处均不包含行尾 LF。两个元组中的预期 SHA-256 与 `content_manifest.json` 一致：

```sh
cd model || exit 1
uv run --locked --no-sync python - <<'PY'
import hashlib, json, sys
from pathlib import Path

ROOT = Path.cwd().parent
CASES = [
    ("left", "syn2-file-001",
     "datasets/fixtures/m1-synthetic-v2/content/syn2-sub-001/syn2-file-001.txt",
     "0d2127f64e9c9f990290629b69a115c513f2065674be4acd9468af9f639c98d5", 1162, 662, 942),
    ("right", "syn2-file-002",
     "datasets/fixtures/m1-synthetic-v2/content/syn2-sub-002/syn2-file-002.txt",
     "156b14ed0db56bbf4b6deeec8ba90b3f7883ca3bbd6e9f3fc2d38b78a4c1e648", 1086, 572, 852),
]

def fail(message):
    raise SystemExit(message)

def occurrences(data, needle):
    found, pos = [], 0
    while True:
        at = data.find(needle, pos)
        if at < 0:
            return found
        found.append(at)
        pos = at + 1

def splits_crlf(data, offset):
    return 0 < offset < len(data) and data[offset-1:offset] == b"\r" and data[offset:offset+1] == b"\n"

if len(CASES) != 2 or {c[0] for c in CASES} != {"left", "right"}:
    fail("CASES must contain exactly one left and one right tuple")

spans, root = [], ROOT.resolve()
for side, file_id, rel_path, expected_sha, expected_len, start_byte, end_byte in CASES:
    candidate = ROOT / rel_path
    if candidate.is_symlink():
        fail(f"{side} {file_id}: path must not be a symlink")
    try:
        path = candidate.resolve(strict=True)
    except OSError:
        fail(f"{side} {file_id}: path is not readable")
    try:
        path.relative_to(root)
    except ValueError:
        fail(f"{side} {file_id}: path escapes repository root")
    if not path.is_file():
        fail(f"{side} {file_id}: not a regular file")
    raw = path.read_bytes()
    if len(raw) != expected_len:
        fail(f"{side} {file_id}: byte_length mismatch")
    digest = hashlib.sha256(raw).hexdigest()
    if digest != expected_sha:
        fail(f"{side} {file_id}: content_sha256 mismatch")
    try:
        raw.decode("utf-8")
    except UnicodeDecodeError as exc:
        fail(f"{side} {file_id}: invalid UTF-8 at byte {exc.start}")
    if not (0 <= start_byte < end_byte <= len(raw)):
        fail(f"{side} {file_id}: invalid half-open byte range")
    if splits_crlf(raw, start_byte) or splits_crlf(raw, end_byte):
        fail(f"{side} {file_id}: range splits CRLF")
    piece = raw[start_byte:end_byte]
    try:
        piece.decode("utf-8")
    except UnicodeDecodeError:
        fail(f"{side} {file_id}: range splits a UTF-8 scalar")
    crlf = raw.count(b"\r\n")
    lf_only = raw.count(b"\n") - crlf
    cr_only = raw.count(b"\r") - crlf
    print(
        f"{side} {file_id}: bytes={len(raw)} content_sha256={digest} utf8=ok "
        f"crlf={crlf} lf={lf_only} cr={cr_only} range=[{start_byte},{end_byte}) "
        f"slice_bytes={len(piece)} slice_sha256={hashlib.sha256(piece).hexdigest()} "
        f"repeat_offsets={occurrences(raw, piece)}",
        file=sys.stderr,
    )
    spans.append({
        "side": side, "file_id": file_id, "content_sha256": digest,
        "start_byte": start_byte, "end_byte": end_byte,
    })

spans.sort(key=lambda s: (s["side"], s["file_id"], s["start_byte"], s["end_byte"]))
print(json.dumps(spans, ensure_ascii=False, indent=2))
PY
```

运行说明：代码块从仓库根目录开始；第一行进入 `model/`，Python 中 `ROOT = Path.cwd().parent` 指回仓库根。stderr 仅用于核对（长度、哈希、UTF-8、CRLF/LF/CR 计数、切片哈希和重复偏移），stdout 是纯 JSON 的 `supporting_spans` 数组，可直接复制为 annotation 的 `supporting_spans` 值；若文件哈希、长度、UTF-8、字节边界或 CRLF 边界不满足，脚本以非零状态退出，不输出伪造 span。该检查只生成 span 元数据，不生成标签、日期、理由或完整 annotation，也不替代人工裁决。

### 5.7 分诊、`uncertain`、冲突与修订

**分诊。** 分诊只决定哪些配对需要优先人工查看，不能替代裁决。模型分数、相似度、队列排名和高风险标记都不能自动生成标签。分诊记录可以保留内部优先级，但正式标签仍必须有人工 `adjudicator`、日期、定义版本和理由。

**`uncertain`。** 当证据不足、来源解释无法排除或审查者之间仍存在分歧时，记录 `uncertain`。`uncertain` 保持独立，不进入训练拟合、不进入正负指标分母或校准，不与任何正负类合并；它仍需要可解析的 supporting spans 和理由，便于后续补充证据和复审。模型分数不能用于消除冲突标签。

**冲突。** 同一无序对（`left_id`/`right_id` 交换仍视为同一对）或同一 `group_id` 出现不同标签时，入库/验收必须拒绝冲突（现有校验的 reason code 包括 `conflicting_pair_labels`、`conflicting_group_labels`），不得任选其一或自动取更高分。人工解决冲突后：

- 写入新的 `resolved_adjudication_id` 及对应 annotation；
- 在 `conflict_resolutions` 记录 `conflict_key`、所有 `prior_adjudication_ids`、最终标签、解决人、解决日期、定义版本和理由；
- 保留旧裁决记录和版本历史，不原地改写旧记录；新解决记录不能把 `resolved_adjudication_id` 放进 prior 列表；其 adjudicator/日期/版本/rationale 必须与解决 annotation 一致。

**修订。** 任何标签、理由、span、日期修订、定义版本、分组、切分策略或内容字节变化都需要新的版本/`package_version`。不能修改已经冻结的包、已提交的 split proof 或旧报告；应保留旧版本、说明变更原因、重新验证和重新封存。引用旧模型的旧效果声明在受影响变化后失效。

## 6. 仓库中的真实合成记录：`syn2-ex-001`

`datasets/fixtures/m1-synthetic-v2/` 中的 `syn2-ex-001` 是仓库实际提交的合成样例。它可用于练习如何从文件追踪到 exchange、companion metadata、adjudication、整文件哈希和原始字节 span；它不是真实学生案例，也不是人工裁决。

通过只读脚本读取 `exchange.json`、`companion_metadata.json`、`adjudications.json`、`content_manifest.json` 与实际内容文件后，核对结果如下：

- `exchange.json` 行：
  `{"example_id":"syn2-ex-001","left_id":"syn2-sub-001","right_id":"syn2-sub-002","label":"copying_positive","split":"train","source_group_id":"syn2-group-001"}`
- `companion_metadata.json` 中 `syn2-ex-001` 的记录：
  `{"hard_negative_class":null,"synthetic":true,"adjudication_id":"syn2-adj-001"}`。
  这是历史夹具格式，缺少正式 companion metadata 要求的 `component_id`、`stratum`、`calibration_part` 和 `generation_provenance`。
- `adjudications.json` 中 `syn2-adj-001` 的记录包含 `adjudication_id`、`adjudicator`、`adjudicated_on`、`definition_version`、`rationale`、`supporting_spans`、`group_id`。其 `adjudicator` 是 `synthetic-fixture-generator`，日期为 `2026-12-21`，`definition_version` 为 `homework-ontology/1`，`group_id` 为 `null`；`rationale` 原文为：`Synthetic development-only annotation for a copying_positive long English text pair with a shared paragraph late in both files. This record was generated for a pure synthetic development-only fixture and is not a human adjudication of real student work.` 它明确说明这是生成器为纯合成开发夹具生成的 annotation，不是真实学生作业的人工裁决。**该历史文件没有 annotation 级的 `label` 和 `hard_negative_class` 字段**，标签在 exchange 行中，不能用它冒充正式包的 `annotations.json`。
- 左侧文件 `content/syn2-sub-001/syn2-file-001.txt`：
  - 实际字节长度 `1162`，整文件 SHA-256 `0d2127f64e9c9f990290629b69a115c513f2065674be4acd9468af9f639c98d5`。
  - 对应 span 为 `side = "left"`, `file_id = "syn2-file-001"`, `start_byte = 662`, `end_byte = 942`，区间位于第 7 行（该行字节范围为 `[662, 943)`，span 结束于行尾换行之前）。
  - 切片长 `280` 字节，UTF-8 解码为：
    `The salt marsh behind the ferry depot floods twice each day, and the survey team mapped how water moved through its narrow channels. They placed numbered stakes along the bank, noted the direction of the current at each stake, and compared those notes with the height of the tide.`
- 右侧文件 `content/syn2-sub-002/syn2-file-002.txt`：
  - 实际字节长度 `1086`，整文件 SHA-256 `156b14ed0db56bbf4b6deeec8ba90b3f7883ca3bbd6e9f3fc2d38b78a4c1e648`。
  - 对应 span 为 `side = "right"`, `file_id = "syn2-file-002"`, `start_byte = 572`, `end_byte = 852`，区间位于第 7 行（该行字节范围为 `[572, 853)`，span 结束于行尾换行之前）。
  - 切片同样长 `280` 字节，UTF-8 解码为同一段文字。
- 两侧切片的 SHA-256 都是 `e8ceaacec39477ce5becbbd004d188f25e91cc7835f71997105d0f441b11610d`，且字节完全相等；但两侧整文件不同、整文件哈希不同、span 偏移也不同。这个例子清楚展示了：证据 span 是两侧各自的原始字节区间，不能用整文件哈希或单一偏移代替。
- 该样例为纯 ASCII，所以此例中字符下标与字节偏移恰好一致；同一夹具的其他样例包含非 ASCII（例如 `content/syn2-sub-041/syn2-file-041.txt` 中的 `café`、弯引号、破折号与 `🧭`，其中 `🧭` 的字符下标为 `250`、原始 UTF-8 字节偏移为 `257`），不能用字符下标代替 `start_byte`/`end_byte`。

### 6.1 与真实人工标注的区别

- `syn2-ex-001` 的 `synthetic` 为 `true`，`adjudicator` 为 `synthetic-fixture-generator`；标签与 rationale 由确定性生成器产生，未经过任何人工来源调查、政策判断或双人复核。
- `copying_positive` 在这里是生成器写入的合成标签，不是对真实复制的认定；该夹具没有真实内容、身份、许可记录或政策上下文。
- `m1-synthetic-v2` 的 22 条样例全部为 `train`（`syn2-ex-001` 的 `split` 为 `train`），没有 calibration/test 行，不能用于校准、阈值选择或测试评估。
- 历史夹具只有 `adjudications.json`、`exchange.json`、`companion_metadata.json`、`content_manifest.json`、`manifest.json`、`strata.json` 和 `content/`；它没有正式包要求的 `annotations.json`、`split_proof.json`、`digests.json`、完整 `component_id`/`calibration_part` 字段，也不是 `full` 或 `development_subset` 包 schema 的证据。
- 生成器的 `--check` 只核对该夹具是否与生成器一致，不验证真实数据或独立评估。

### 6.2 与 `model/fixtures/development.json` 的区别

| 项目 | `datasets/fixtures/m1-synthetic-v2/` | `model/fixtures/development.json` |
| --- | --- | --- |
| 用途 | 数据集准备侧的纯合成开发夹具；结构/标注/span 练习。 | 模型侧 `debug`/`freeze`/`report` 的合成调试夹具。 |
| schema 标识 | `manifest.json` 中 `fixture_id: m1-synthetic-development-v2`，无 `homework-model.debug-fixture/1`。 | `schema: homework-model.debug-fixture/1`，`fixture_id: synthetic-development-v1`。 |
| 顶层内容 | `exchange.json`、`companion_metadata.json`、`adjudications.json`、`content_manifest.json`、`manifest.json`、`strata.json`、`content/`。 | 一个 JSON 包含 `submissions`、`examples`、`companion_metadata`、`strata`、`calibration_parts`、`assignments`、`evidence`、`expected`、`split_proof`、`tolerance` 等。 |
| 规模与划分 | 22 条样例、44 个生成文件；全部 `train`。 | 38 份 submissions、32 条样例；覆盖 `train`、`calibration`、`test`（全部 synthetic）。 |
| 内容字段 | 文本放在 `content/` 文件中，由 `content_manifest.json` 引用；历史 metadata 无 `component_id`。 | 文本内联在 `submissions` 对象；`expected` 存储合成检查值；`strata` 键为模型调试字段（如 `length`、`cohort_size`），不是正式包的 `stratum` 字段。 |
| 相互替代 | 不能作为 `model` `--fixture` 的格式；`debug` 会因 schema 不是 `homework-model.debug-fixture/1` 而拒绝。 | 不是数据包，不能当作 `exchange.json` 或正式包输入。 |

## 7. 验证、泄漏安全与冻结拆分

### 7.1 独立验证清单

正式包在交付或评估前必须由独立于模型/核心构建的验证步骤检查。当前仓库没有完整独立 validator CLI，以下清单是规范要求，不能声称已由现有 `debug` 或 `smoke` 完成：

- schema 和版本：`schema_version = "1"`、`ontology_version`、`package_kind`、`package_id`/`package_version`、`policy_version`、`near_duplicate_version`、`immutable_version`。
- canonical JSON v1：紧凑 UTF-8、成员顺序、map/array 排序、转义和非 ASCII literal 输出。
- 文件集和路径安全：恰好七个根文件加 manifest 声明的内容文件；没有缺失、额外、重复文件；没有绝对路径、`..`、symlink escape 或保留名冲突。
- 内容完整性：UTF-8 合法、`byte_length`、`content_sha256`、全部 `digests.json` entry、`package_sha256` 重算；超过单文件/总量限额的处理符合 fail-closed 规则且不截断。
- scope：所有 cohort 被覆盖，assignment 正确，跨 cohort 有 `cross_cohort_authorized`；没有直接身份/凭据。
- exchange：每行恰好六字段，`example_id` 唯一，标签和 split 属于闭合集合；左右交换不重复。
- 裁决 provenance：每条样例有 adjudication、adjudicator、ISO 日期、定义版本、理由、非空 spans；`definition_version` 与 `ontology_version` 一致；annotation label/class 与 companion metadata 一致。
- gold spans：整文件 hash 与 manifest/hash 一致，`0 <= start_byte < end_byte <= byte_length`，切片可解码为 UTF-8，文件和 side 归属正确。
- companion metadata 与 strata：每个 `example_id` 都有完整 entry；`hard_negative_class` 规则正确；`calibration_part` 仅在 calibration 行非空；`stratum` 字段完整或作为 unsupported slice 报告；`component_id` 存在且与泄漏图一致。
- 冲突：无序对冲突和 group 冲突已解决；`conflict_resolutions` 的 prior/resolved/provenance 合法，旧记录保留。
- 泄漏与切分：泄漏图/component 可复现；零跨 split 共享提交、作者/簇/模板/相同内容/近重复边；`near_duplicate_edges_crossing_splits = 0`；`zero_crossing_verified = true`；synthetic 只在 `train` 且 `synthetic_train_only_verified = true`；calibration fit/check 分量不相交且使用 canonical component ID；策略/seed 重放产生相同 assignment 和 exchange 顺序。
- 交付隔离：`development_subset` 不含任何 test 行、标签、gold spans、内容引用、unit 身份或 resolver 访问；其 proof 和 digest 已在子集上重新封存并保留完整包来源哈希。
- 校准/评估前：冻结版本和 SHA-256 与 manifest 一致；支持度/质量门槛、适用域、排除计数、缺失 hard-negative 类别和 unsupported strata 均被记录；任何失败都以类型化、脱敏 reason 拒绝，不输出部分接受。

### 7.2 泄漏图与近重复检测

泄漏图是切分前的强制步骤，不是模型特征。节点是 example；两个不同 example 只要满足任一条件就有无向边：

1. 共享任何提交 ID：任一侧的 `left_id` 或 `right_id` 相同；
2. 共享 `source_group_id`；
3. 共享同一个 `LeakageUnit { kind, id }`，其中 `kind` 为 `Author`、`CopyingCluster`、`NearDuplicateCluster` 或 `SharedSourceTemplate`；
4. 它们引用的文件中存在相同的 `content_sha256`（同一文件内容或完全相同内容）；
5. 由内容近重复检测器产生近重复边。

内容近重复检测器固定为 `homework-datasets/near-duplicate/v1`：

- 对每个原始 UTF-8 文件，先做 Unicode NFKC，再做完整默认 Unicode casefold，再将连续 Unicode `White_Space` scalar 折叠为一个 U+0020 并裁剪首尾空白；随后删除每个 Unicode `White_Space` scalar，得到 scalar 序列 `S`。
- 令 `G(S)` 为 `S` 中所有不同连续 5-scalar 窗口的集合；当 `|S| < 5` 时 `G(S)` 为空。
- 对集合 `A = G(SA)`、`B = G(SB)`，Jaccard 为 `|A ∩ B| / |A ∪ B|`；当两者都为空时，只有 `SA == SB` 才为 `1.0`，否则为 `0.0`。
- 对不同 example `a` 和 `b`，比较 `a` 引用的每个文件与 `b` 引用的每个文件，取最大 Jaccard `j(a,b)`。当 5-gram 集合均非空时，使用精确整数判断 `10 * |A ∩ B| >= 9 * |A ∪ B|`；两者皆空时仅当 stripped normalized 序列相等；满足条件即加近重复边。阈值固定为 `0.9`，并记录版本 `homework-datasets/near-duplicate/v1`。
- 近重复图的每个包含至少两个 example 的连通分量成为一个 `LeakageUnit { kind: NearDuplicateCluster, id }`；`id` 为 `"near-duplicate-cluster-"` 加 lowercase SHA-256，摘要输入为 UTF-8 字节 `homework-datasets/near-duplicate-cluster-id/v1\n`，然后按 `example_id` 的 UTF-8 字节升序拼接每个成员 `<UTF-8 字节长度>:<example_id>\n`。该 unit 在最终泄漏图分量之前附加到所有成员。

最终连通分量得到 `component_id`：

```text
component_id = "component-" + lowercase_hex(
    SHA-256(
        UTF-8("homework-datasets/component-id/v1\n") +
        concat over members sorted by example_id UTF-8 bytes:
            UTF-8(byte_length(example_id) + ":" + example_id + "\n")
    )
)
```

`component_id` 只依赖成员集合，不依赖输入顺序、policy 或 seed；它写入 companion metadata，用于泄漏验证、评估 bootstrap 和校准支持组计数，不能作为模型特征，也不能写入六字段 exchange。

当前实现状态：`datasets/src/splitter.rs` 的确定分组器已经覆盖共享提交、`source_group_id`、显式 leakage unit，以及可选传入的每 example 内容 SHA-256；**内容近重复检测器实现、`component_id` 完整传播和全部新 split proof 字段仍待完成**。不能把现有 splitter 的部分覆盖当作规范全部已实现。

### 7.3 确定性切分、校准分区与失败条件

切分策略为 `grouped-split/1`：

1. 连通分量是原子单元，绝不拆分。先应用强制约束：
   - 分量中包含任何 `synthetic` 样例 -> `train`；
   - 分量中包含 held-out（`Time` 或 `Offering`）单元 -> `test`；
   - 同时包含 synthetic 与 held-out -> 失败（`SplitLeakage`）。
2. 设连通分量总数为 `N`；`N < 3` 直接失败（`SplitLeakage`），不能伪造第三个 split。
3. 未强制分量按以下顺序排序：
   - 第一键：FNV-1a 64-bit（offset basis `0xcbf29ce484222325`，prime `0x100000001b3`）对以下字节序列的哈希：域 `homework-datasets/split/components/v1`、`0x00`、UTF-8 `policy_version`、`0xff`、UTF-8 `seed`、`0xfe`、canonical component key（成员按 `example_id` 升序拼接 `<UTF-8 字节长度>:<example_id>|`）；
   - 第二键：最小 `source_group_id`；
   - 第三键：最小 `example_id`。
4. 目标组数按 `N` 和权重 `[70, 15, 15]` 做最大余数分配：先取 `floor(N * weight / 100)`，再把剩余单位给最大余数，余数相等时顺序为 `train`、`calibration`、`test`。目标样例数同样按样例数做分配并报告，但不驱动组分配。
5. 合法分配必须让三个 split 的实际分量数都非零；最小化 `sum_s |actual_group_count[s] - target_group_count[s]|`；偏差相同优先更大的 `train`，再更大的 `calibration`，再更大的 `test` 实际分量数。选出的分量按上面的 canonical 顺序依次填入 `train`、`calibration`、`test`。
6. exchange 行按 `example_id` 升序输出；相同已接受数据集、held-out 输入、近重复输入和 `SplitPolicy { policy_version, seed }` 必须独立于输入顺序复现完全相同的 assignment 和 exchange 顺序。
7. `calibration` 分量按 canonical eligible order 排列后，`fit_group_count = ceil(k / 2)`、`check_group_count = floor(k / 2)`；前 `fit_group_count` 个为 `calibration_fit`，其余为 `calibration_check`，不能共享 component；exchange 的 `split` 仍为 `calibration`，分区只记录在 companion metadata 和 split proof。

失败条件：少于 3 个连通分量、强制约束导致某个 split 无法非空、分量混合 synthetic 与 held-out、先前 split 与泄漏图冲突、或没有满足约束的分组方案时，必须以 `DatasetError::SplitLeakage` 或记录的 typed blocked reason 失败，不输出部分 exchange。不得拆分 component、截断数据或编造 split。

### 7.4 Canonical 封存与 proof 的操作顺序

由于仓库没有包 writer CLI，以下是规范要求的制作顺序，应由独立实现/验证流程执行，不能当作已存在命令：

1. 固定原始文件和全部裁决；写入 `manifest.json`、`annotations.json`、`companion_metadata.json`、`content_manifest.json`、`exchange.json`，全部使用 canonical JSON v1 和规定排序。
2. 生成泄漏图、近重复 unit、component ID、按 `grouped-split/1` 分配 split 和 calibration fit/check；写出 `split_proof.json`，填入所有计数、强制约束、component ID 列表、失败/unsupported strata、零跨 split 验证、synthetic-train-only 验证和四个 artifact 摘要；`immutable_version` 为 `"split-proof/" + package_version`。
3. 计算 `digests.json` 的 `entries`：六个根 artifact 加所有原始内容文件，按包相对路径排序，排除 `digests.json`；按第 3.8 节 preimage 计算 `package_sha256`；写出 `digests.json`。
4. 独立验证确切文件集、所有 entry 摘要、`package_sha256`、manifest identity/version、schema 约束、范围、spans、metadata、泄漏和 split 约束；任一项失败 fail closed，不写回或修补已冻结版本。
5. 若最终交付给模型开发，基于冻结的完整包另行生成 `development_subset`：只保留 `train`/`calibration`，重新封存所有子集 artifact 和 proof，写入新 `package_id`/`package_version` 与来源哈希；完整包和 test 继续留在 B 的受控范围。

任何内容、标签、span、metadata、group、策略、seed 或 artifact 的字节变化都需要新的 `package_version` 并重新验证。

### 7.5 Split、冻结和独立评估的时序

- test split 必须在任何拟合、校准、模型选择、消融选择或阈值选择之前分配并锁定；split proof 记录该事实。`test` 永不参与调参或校准。
- 模型开发只接收 `development_subset`（`train`/`calibration`）；测试输入在评估阶段由 B 单独提供。
- 模型方在允许划分上拟合 scorer 和校准器，冻结 encoder、scorer、calibrator、特征契约、阈值策略、evaluator 版本/哈希、配置、种子和环境摘要；冻结不依赖已完成评估（M3）。
- 只有冻结后，B 才在冻结 artifact 和 test split 上执行独立评估，输出 M4 草稿报告和 M5 最终报告；报告更正或版本变化必须新建版本并记录原因。M6 从记录版本/哈希/配置/种子复现两轮演示。
- 任何对 `test` 的拟合、阈值调整、特征修改或选择性重跑都违反独立评估边界；任何关于效果的声明都不得超过记录证据。

## 8. 模型特征、训练、校准与评估

### 8.1 固定五特征：目标契约与当前实现要区分

固定特征集合为五个对称内容特征，名称在所有接口中保持不变：

- `bilateral_min_coverage`
- `max_char5_jaccard`
- `max_cosine`
- `robust_cohort_anomaly`
- `missingness_flag`

已批准的 v1 目标契约（`model/model.spec.md`、`model/README.md`）规定：

- 内容归一化：Unicode NFKC，然后完整默认 Unicode casefold，然后 Unicode 空白折叠与裁剪；
- 特征分块：256 个 Unicode scalar 窗口、overlap 64，截至内容末尾；空内容产生一个空 chunk；不按 token 截断；边界批处理为 16 chunks；向量为有限 IEEE 754 binary32；文本/代码/混合使用同一个共享 encoder；
- 配对两侧在计算特征前按不透明 submission ID 升序排序；ID 只用于排序，绝对不进入特征；
- `bilateral_min_coverage`：在归一化非空白 scalar 序列上，长度至少 5 的精确匹配 run 计算左右两侧去重覆盖，取两侧覆盖率的较小值；
- `max_char5_jaccard`：在分块对上分别取归一化去空白字符 5-gram 集合的 Jaccard，再取分块对中的最大值；
- `max_cosine`：共享 encoder 的所有 chunk 对余弦相似度的最大值；
- `robust_cohort_anomaly`：对至少 10 个独立、不相交的非焦点 peer 相似度计算 `(value - median) / (1.4826 * MAD)`；peer 不足、参考非有限或 `MAD = 0` 时不可用，记录 `robust_cohort_anomaly = 0` 且 `missingness_flag = 1`；只有 scorer 的版本化特征契约显式接受该 missingness 指示时才可对完整记录评分；
- 其他必需信号缺失（如空归一化内容、非异常特征缺失/非有限、向量不可用）不得输出原始分，应以 `not_evaluated` 类型化原因记录，不能静默补零或判为低风险。

**当前 `model/src/homework_model/features.py` 实现与上述目标契约存在已知差异**（见 `model/model.task.md`）：

- 当前 `bilateral_min_coverage` 按 chunk 余弦 `>= 0.5` 统计被匹配的 chunk 比例，再取两侧较小值，不是目标契约的精确匹配 run 去重覆盖；
- 当前 `max_char5_jaccard` 是整份归一化文本去空白后的字符 5-gram Jaccard，不是分块对最大值；
- 当前 `_robust_anomaly` 在 `MAD = 0` 且当前值等于 median 时返回 `0.0` 而不设置 `missingness_flag`，与目标契约的 `MAD = 0` 不可用规则不同；
- 当前 debug 特征提取不传 `cohort_reference`，因此合成 debug 配对中 anomaly 不可用（`robust_cohort_anomaly = 0`、`missingness_flag = 1`），不能把 `0` 当作真实 cohort 异常度；
- 当前捆绑的 `model/artifacts/scorer.json` 是在旧定义（整文档 Jaccard、chunk 计数覆盖）的合成夹具上拟合的 parity 产物，与已批准 v1 特征契约不兼容，不能作为真实评分器或 v1 兼容证据；需要版本化重建。

因此，读者不要沿用旧版页面中的 `0.5` 阈值或整篇 Jaccard 公式作为“已批准 v1 特征”；也不要声称当前合成 scorer 能直接消费真实 v1 特征。

### 8.2 训练器细节与限制

`LinearTrainer` 是带 L2 正则的全批 logistic 回归，输入特征由调用方按 `example_id` 提供；标识符不进入模型。`TrainingConfig` 默认值：

- `learning_rate = 1.0`
- `iterations = 600`
- `l2 = 0.001`
- `artifact_id = "homework-model-logistic-scorer@1.1.0"`
- `version = "1.1.0"`

而合成调试入口 `model/src/homework_model/debug.py` 的 `TRAINING_CONFIG` 使用 `learning_rate = 2.0`、`iterations = 900`、`l2 = 0.001`，并沿用同一 scorer artifact ID/version。两者不能混为一谈。

`LinearTrainer.train(examples)` 接受并拒绝：

- 只接受 `split == train`；遇到 `calibration` 或 `test` 返回 `training_requires_train_split`（`SplitLeakageError`）；
- 拒绝 `uncertain`（`uncertain_label`）；
- 拒绝空训练集、重复 `example_id`、缺失或名称不一致的特征、非有限/布尔特征值、单类别训练集；
- 监督目标：`copying_positive -> y = 1`，其他非 `uncertain` 负例 -> `y = 0`；
- **不读取 companion metadata，也不自行排除 `synthetic`**；真实训练调用方必须在传入前排除 synthetic 外部规则（开发/train-only 例外按规范处理）。合成 debug 夹具本身全部是 synthetic，debug 路径不会被当作真实训练。

训练前按 `example_id` 排序，权重初始化为 0，偏置初始化为平滑 base rate 的 logit：

```text
base_rate = (positives + 1) / (N + 2)
b = ln(base_rate / (1 - base_rate))
```

训练目标是最小化平均 logistic loss 加上 L2 惩罚 `(l2 / 2) * sum_j(w_j^2)`；偏置不惩罚。每轮对所有样本计算：

```text
z_i = b + sum_j(w_j * x_ij)
p_i = sigmoid(z_i)
g_b = (1/N) * sum_i (p_i - y_i)
g_wj = (1/N) * sum_i ((p_i - y_i) * x_ij) + l2 * w_j
b   <- b   - learning_rate * g_b
w_j <- w_j - learning_rate * g_wj
```

偏置不参与 L2 惩罚；计算使用 `math.fsum` 等确定性顺序，返回冻结 `LinearScorer`。scorer 只输出原始浮点分数，不输出概率；未知、缺失、非有限或重复特征被拒绝，评分与特征映射顺序无关。

### 8.3 校准细节

校准由 `fit_calibrator` 和 `Calibrator` 实现：

- 只接受 `split == calibration`；其他 split 返回 `calibration_requires_calibration_split`；
- `uncertain` 被排除并计数；若调用方传入 `synthetic` map，`synthetic = true` 也被排除并计数；调试路径当前没有传入 synthetic map，因此合成夹具校准重建不等同于真实数据排除规则；
- 每条参与校准的样例必须通过 `calibration_part` 明确为 `fit` 或 `check`；缺失/非法分区报错；`fit` 和 `check` 都必须存在，且 `fit` 同时包含正负两类；
- 只使用 `fit` 分区拟合 Platt 参数，公式为 `p = sigmoid(slope * raw_score + intercept)`；校准目标固定为 `copying_positive`。实现采用确定性标准化 logistic 拟合（标准化分数、固定迭代、L2、`slope >= 1e-6`；分数方差为 0 或拟合退化时回退到基于平滑 base rate 的极小斜率参数）。`check` 分区不参与参数拟合；
- 支持规则对 `global` 和每个 `name=value` stratum 分别计算：在 `fit` 和 `check` 两侧各自至少需要 `20` 个正例、`20` 个负例、`5` 个独立组；并且 `check` 上 Brier 和 log loss 均不得差于常数 base-rate predictor（实现允许 `1e-12` 数值容差）。任何一项不满足，该 stratum 不输出数值校准，只输出 `uncalibrated` 并记录 `reason`；
- 当前实现的独立组按 `source_group_id` 计数；目标契约要求使用 companion `component_id` 的泄漏连通分量作为独立组。接入 `component_id` 是待完成事项；
- `check` 上的质量报告包括：Brier、log loss、10 个等宽 reliability bins（含每箱计数、平均预测、观测正例率）、ECE、区间覆盖率、base-rate predictor 的 Brier/log loss。区间按 `p ± 1.96 * sqrt(p * (1 - p) / max(support, 1))` 截断到 `[0, 1]`；
- 每个受支持 stratum 记录适用域：`fit` 观测到的 raw score 最小值到最大值；调用时若 raw score 落在适用域外、缺少受支持 stratum 或 global 参数不可用，返回 `uncalibrated` 且 `probability = None`；
- 对完全由共享来源或允许协作解释的配对，`Calibrator.calibrate(..., fully_explained=True)` 返回 `fully_explained`，无概率、无区间、无复制阳性风险带；
- 风险带和阈值策略由 `core/` 拥有，模型侧不输出风险带；阈值只能在 `calibration`/`check` 上选择并冻结，绝不能在 `test` 上调整。

`fit_calibrator` 的状态语义是：

- `calibrated`：支持度与质量规则均满足，附概率、区间、支持计数和适用域；
- `uncalibrated`：支持度不足、质量不达标、缺少适用域或 raw score 超出适用范围，不给数值概率；
- `fully_explained`：共享来源/允许协作解释，不给复制阳性概率。

当前合成 `model/artifacts/calibrator.json` 的支持度不足（manifest 中 `calibration_quality_status` 为 `insufficient_data`，supported strata 为空），所以合成 debug 中的数值校准概率通常不可用；这不代表真实校准已经满足门槛。

### 8.4 评估指标、消融与限制

评估器 `ModelEvaluator` 在冻结的单一 split 上评估，拒绝重复 `example_id`、跨 split 输入、缺失/冲突 companion metadata，不重新拟合、不调阈值。当前实现的 `EvaluationConfig` 默认值：

- `bootstrap_resamples = 1000`
- `bootstrap_seed = 42`
- `confidence_level = 0.95`
- `review_budget_k = 10`
- `review_capacity = 10`
- `fixed_precision = 0.90`
- `min_group_size = 2`

指标与语义：

- `average_precision`：按不同分数阈值分组（不拆 tie）的 step-wise AP；
- `pr_auc`：从 `(0,1)` 起算的梯形 PR-AUC；
- `recall_at_k`、`precision_at_capacity`：在 `review_budget_k`/`review_capacity` 设置上的 top-K 召回与容量精确率；
- `precision_at_k_per_assignment`、`recall_at_k_per_assignment`：按 assignment 分别计算再有定义分母的 assignment 上宏平均；
- `recall_at_fixed_precision`：在固定 precision 目标下召回；目标契约要求阈值在 held-out calibration 上冻结并显式输入；当前实现有 `target_precision_available_on_calibration` 与 `precision_target` 状态（`met`、`target_unmet`、`unavailable_on_calibration`、`unavailable`）及 fallback 字段，但阈值显式输入仍属待对齐项；
- `hard_negative_fpr`：按 companion metadata 的 `hard_negative_class` 计算负例 FPR；目标契约要求报告全部六个类别，某类缺失时记为 unavailable/gap 而不是 `0.0`；当前实现对当前出现的类别输出，需补充完整类别/gap 处理；
- `calibration`：校准 artifact 状态、支持记录、适用域、质量、outcome 计数；
- `evidence`：在有 gold/predicted spans 和 content resolver 时计算 span precision/recall/mean IoU、offset validity、hash validity、`offset_hash_validity` 和 top evidence 命中率；目标契约要求文件感知 span（含非空 `file_id`、`content_sha256`）和 canonical side 重映射；当前 `EvidenceSpan` 仍缺 `file_id`，这两项是对齐中工作，当前合成夹具没有提供 spans 时报告 `unavailable`；
- `groups`：大组过合并/高误报率 `overmerge_false_high_risk_rate` 与整体 `false_high_risk_rate`，使用 `min_group_size` 与容量阈值；目标契约要求按 `component_id` 分组；
- `coverage`：`exhaustive`、`candidate`、`unknown`；候选模式标记 `incomplete_coverage`，对照 exhaustive reference 报告 pair coverage recall，未评估配对绝不当低风险；
- `synthetic_accounting`、`exclusions`：分别记录 synthetic 与 `uncertain` 排除计数；当前 evaluator 在 test split 排除 synthetic，`uncertain` 总是排除；
- `ablations` 与 `ablation_matrix_missing`：注册 12 个族，`exact_hash_baseline`, `lexical_fuzzy_baseline`, `whole_document_pooling`, `chunked_shared_encoder`, `cohort_normalization`, `normalization_view_variants`, `chunk_size_overlap_variants`, `aggregation`, `common_source_handling`, `evaluation_mode`, `small_cohort_fallback`, `calibration`；每个族用 `<family>:<variant>` 名称，缺失族列入 `ablation_matrix_missing`，不能省略或静默补全；
- `compute_cost`：评估样例数、bootstrap 重采样/指标评估次数、消融数量等；
- bootstrap：按独立组重采样，默认 1000 次、seed 42、95% 区间；少于 5 个组或有效抽样不足时置信区间不可用并记录 draws；当前实现按 `source_group_id`，目标契约要求按 companion `component_id`；
- 排除与不可用：`uncertain` 不进入正负指标分母；不能用 `0.0` 冒充不可用指标；无正例时 recall 为不可用；缺失/冲突 metadata、缺失 component、重复 ID、split-lock 违规和 resolver 错误都是类型化错误。

当前 `report` 生成的是合成调试报告：`schema` 为 `homework-model.development-evaluation-report/1`，外层 `synthetic: true`，scope 是 synthetic development fixture only；它从 `--fixture`（默认 `model/fixtures/development.json`）重建内存模型并评估合成 `test` 划分，**不是正式独立评估，也不是 B 的 M4/M5 报告**。报告的指标可能因为合成样本不足而显示 `null`/`insufficient_data`、`coverage` 为 exhaustive、`evidence` 为 unavailable、`ablation_matrix_missing` 列出未提供的族；这些是诚实报告不可用，不是效果结论。

## 9. 安全运行现有合成调试命令

### 9.1 前提与路径规则

- 命令从 `model/` 目录通过 `uv` 运行；要求 `model/.venv` 已经按 `model/uv.lock` 准备好（Python >=3.11，运行时依赖为空）。如果需要首次创建/同步环境，先按项目要求执行 `uv sync --locked`（会改动本地环境，应先确认）；已有环境时使用下方 `--no-sync`，避免执行时自动同步。不要为这些命令执行 `uv add` 或 `pip install`。
- 默认路径相对 **model 项目根** 定位：fixture 默认 `model/fixtures/development.json`，artifacts 默认 `model/artifacts/`；`HOMEWORK_MODEL_ARTIFACT_DIR` 只影响默认 artifact 目录。显式传入的相对路径和 `--output` 相对当前工作目录；因此下方使用绝对 `$SCRATCH` 路径最安全。
- `freeze` 会**写入**：重写 `--fixture` 指向的 JSON 的 `expected` 字段，并覆盖 `--artifacts` 目录中的 `encoder.json`、`scorer.json`、`calibrator.json`、`manifest.json`；目录不存在会创建。只要漏掉任一参数，就可能覆盖默认 `model/fixtures/development.json` 或 `model/artifacts/`。不要这样做。
- `debug` 读取 fixture 和 artifacts，不写入；`verify-handoff` 只读取 artifacts；`report` 接受 `--output` 时写指定文件并同时打印 JSON，不指定则只打印。
- 以上命令全部只适用于合成夹具；不要将真实数据、真实包或 `datasets/fixtures/m1-synthetic-v2/` 传给 `--fixture`。`debug._load_fixture` 要求 `schema == "homework-model.debug-fixture/1"` 且 `synthetic == true`，真实/non-synthetic fixture 会被拒绝。

### 9.2 从仓库根目录执行的安全命令序列

以下序列先把合成 fixture 复制到新的 `/tmp` 临时目录，再对副本同时明确传入 `--fixture` 和 `--artifacts`，避免覆盖仓库中的默认文件。`mktemp -d /tmp/homework-model-synthetic.XXXXXX` 显式使用 `/tmp` 模板；如果 `mktemp` 失败或未返回现有目录，序列立即停止，绝不继续执行 `cp` 或后续 `uv` 命令：

```sh
SCRATCH="$(mktemp -d /tmp/homework-model-synthetic.XXXXXX)" || exit 1
if [ -z "$SCRATCH" ] || [ ! -d "$SCRATCH" ]; then
  printf '%s\n' "mktemp failed; refusing to copy or update" >&2
  exit 1
fi
cp model/fixtures/development.json "$SCRATCH/development.json" || exit 1

(
  set -eu
  cd model || exit 1
  uv run --locked --no-sync python -m homework_model freeze \
    --fixture "$SCRATCH/development.json" \
    --artifacts "$SCRATCH/artifacts"

  uv run --locked --no-sync python -m homework_model debug \
    --fixture "$SCRATCH/development.json" \
    --artifacts "$SCRATCH/artifacts"

  uv run --locked --no-sync python -m homework_model verify-handoff \
    --artifacts "$SCRATCH/artifacts"

  uv run --locked --no-sync python -m homework_model report \
    --fixture "$SCRATCH/development.json" \
    --artifacts "$SCRATCH/artifacts" \
    --output "$SCRATCH/report.json"
) || exit 1
```

检查完成后可手动查看 `$SCRATCH` 下的文件；其中只有合成夹具副本、合成产物和 report。需要清理时先确认 `$SCRATCH` 的临时路径，再删除该临时目录，不要对仓库路径执行递归删除。

### 9.3 各命令语义与当前边界

**`freeze`**（实际合成 trainer 入口；没有 `train` 子命令）：

- 读取 `--fixture`，校验 fixture schema 和 `synthetic == true`；
- 从 fixture 的 submissions/examples/metadata 重建 encoder、在 `train` 划分上拟合 scorer、在 `calibration` 划分上拟合/检查校准器；
- 重写 `--fixture` 文件中的 `expected` 检查值，并写出 `encoder.json`、`scorer.json`、`calibrator.json`、`manifest.json` 到 `--artifacts`；
- 当前 debug 训练配置是 `learning_rate=2.0`、`iterations=900`、`l2=0.001`（不同于 `TrainingConfig` 默认值）；`debug` 路径没有传入 synthetic 排除 map，也没有使用 `component_id`；这是合成结构调试路径，不是真实训练流程；
- `manifest.json` 记录 artifact ID/SHA-256、fixture/scope、evaluator 版本、tolerances、seeds、`uv.lock`/protocol 摘要、ablation 注册表、evaluation config、calibration 质量状态等；生成 manifest 后会打印它。

**`debug`**：

- 读取 `--fixture` 和 `--artifacts`，校验冻结产物哈希/ID 与从 fixture 重建的结果一致，并比对 fixture 的 `expected`；
- 检查项覆盖 artifact 哈希与 manifest/expected 一致性、encoder 余弦期望、raw score 期望、校准概率期望、类型化错误码、合成 test 评估摘要、完全解释配对无概率、encoder 顺序与对称性（当前实现共 9 类检查）；
- 输出 JSON，全部通过时 `ok` 为真且退出码 `0`，否则非零；它验证的是合成夹具上的实现一致性，不验证真实数据泛化或正式评估。

**`verify-handoff`**：

- 只读取 `--artifacts`（不读取 fixture 或数据包）；
- 校验 `manifest.json` schema、加载并核对 encoder/scorer/calibrator 的 ID 与 SHA-256、evaluator 版本、tolerance 必需项、`uv.lock` 摘要、evaluation protocol 摘要、ablation family 注册表、seeds、evaluation configuration 及必需 provenance 字段；
- 通过时输出 `{"ok": true, ...}` 并退出 `0`；`ModelError` 时输出带 `code`/`message` 的错误 JSON 并退出 `1`。它不验证正式数据包、不检查 gold spans 或 split proof。

**`report`**：

- 接受 `--fixture`、`--artifacts`、`--output`；**当前实现接受 `--artifacts` 但 `run_report` 忽略它**，而是在内存中从 `--fixture` 重建模型产物；
- 只在 fixture 的合成 `test` 划分上运行评估，输出外层 schema `homework-model.development-evaluation-report/1`、`synthetic: true` 和 scope 说明；不写回 package/test 数据，也不是正式独立评估报告；
- 不指定 `--output` 时只打印 JSON；指定时写入指定文件并同时打印。不要将 `--output` 指向现有重要文件。

**其他实际子命令（同样不是真实数据工具）**：

- `compare --fixture <fixture> --artifacts <dir> [--output <file>]`：只在合成 `train` 划分比较候选 encoder/基线；输出合成结构证据，不读取 calibration/test，不构成真实模型选择。
- `smoke --package <pilot-package-dir> --grants <grants-json> [--artifacts <dir>]`：只做结构编码 smoke/inference，验证 chunk ID/顺序、有限 f32、维度、provenance、延迟和内存；不运行 scorer/evaluator、不训练、不评估、不输出效果指标。当前实现仍要求旧式 `--grants`、authorization/expiry 字段；这不属于新 `DatasetScope` 包规范，仓库没有提供可直接使用的真实 pilot 包或 grants，遇到缺少真实合法输入时应停止，不要伪造 grants。
- 实际 CLI 没有 `annotate`、`import`、`validate`、`train`、`evaluate`、`package` 或 `handoff` 子命令。

### 9.4 真实数据上的停止条件

遇到以下任一需求，必须停止合成命令链，不要发明命令或把合成结果包装成真实结果：

- 需要导入真实作业、人工标注/冲突解决、原始字节 span 管理、正式包构建/独立验证、近重复检测、`component_id`、split proof 或 `development_subset` 生成：仓库没有完整真实数据工具链，等待 B 交付真实包和独立 validator。
- 需要把 `m1-synthetic-v2` 或真实包交给 `debug`/`freeze`/`report`：它们要求 `homework-model.debug-fixture/1` 且 `synthetic=true`，会拒绝非合成的 fixture/格式不匹配的输入；不要绕过检查。
- 需要用当前 `smoke` 验证正式裁剪包：它仍要求旧式 grants/expiry，且只做编码结构检查，不是正式包 validator；缺少合法的旧式 pilot 输入时停止。
- 需要真实训练、真实校准、显式冻结阈值、文件感知 span 评估、连接分量 bootstrap、真实 M3 冻结或 M4/M5/M6 报告：这些依赖真实包、代码对齐和 B 的独立评估，当前不可用；合成 `report` 不能替代。
- 需要把模型输出当作抄袭证据或处分依据：始终停止；**相似度不能证明抄袭**，只交授权人工审查证据。

## 10. 从原始文件到独立评估的顺序清单

1. 确认 `DatasetScope` 授权、同作业/cohort 范围和作业政策上下文；记录任何跨 cohort 授权。
2. 将原始 UTF-8 文件字节保存到 `datasets/raw/`，只读保存身份映射于 `datasets/private/identity/`，分配不透明 ID。
3. 逐文件计算并核对 `byte_length` 与整文件 SHA-256；不修改换行、空白、BOM 或编码。
4. 选择候选配对/组上下文，覆盖正例、硬负例、无关负例和不确定样例；交换左右不产生重复配对。
5. 人工阅读原文和政策，按精确标签本体和六个 hard-negative 类别裁决；不使用分数创建或升级标签。
6. 在左右两侧分别标记任意原始字节区间 `[start_byte, end_byte)`；枚举重复出现，按 UTF-8 累计非 ASCII 字节偏移，核对整文件哈希和切片可解码性。
7. 写明 adjudicator、实际日期、定义版本和具体理由；用 `uncertain` 保留证据不足；以 `conflict_resolutions` 记录冲突解决并保留旧版本。
8. 以 canonical JSON v1 组织七个根文件与原始内容；按 `grouped-split/1`、`homework-datasets/near-duplicate/v1` 和 `component_id` 建立泄漏图、分配 split 与 calibration fit/check。
9. 写出 split proof 和 `digests.json`（包括 `package_sha256` preimage），独立验证 schema、路径、UTF-8、哈希、限制、span、metadata、冲突、泄漏、零跨 split、synthetic-train-only 和 exact file set。
10. 冻结 `test`，生成只含 `train`/`calibration` 的 `development_subset` 交给模型开发；B 保留完整包与 test。
11. 模型方在允许划分上拟合 scorer、在 `calibration/fit` 上拟合 Platt、在 `fit`/`check` 上检查支持度和质量，冻结全部 artifacts/版本/哈希、阈值策略和 evaluator；不在 `test` 上拟合、选模或调阈值。
12. 冻结后由 B 独立评估 test，生成版本化 M4 草稿与 M5 最终报告，M6 从记录版本、哈希、配置和种子复现；任何更改都产生新版本，所有结论只引用记录证据并保留“相似度不能证明抄袭”的边界。
