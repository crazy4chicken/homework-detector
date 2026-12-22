# real-samples-v1 —— 真实答题样本开发夹具（人工复核确认的裁决）

状态：**真实内容、人工裁决、仅用于开发**。本夹具把两份真实答题文件整理到与同目录合成夹具相同的历史开发夹具格式中，便于模型侧按现有方式读取和核对。它不是正式 canonical 数据包，不能作为 M1/M2 验收证据；其中的临时切分和分层标记也不是正式分组切分锁或评估切片证据。

## 数据来源与整理方式

- 原始文件按字节原样保存为 `source/original-answer.txt`（原文件名 `原答案.txt`，UTF-8、LF）和 `source/comparison-answer.txt`（原文件名 `对比.txt`，UTF-8、CRLF）；完整 SHA-256 与字节长度记录在 `manifest.json` 的 `source_provenance`。
- `原答案.txt` 中提取 3 段数据结构简答题参考答案和 4 份编号 C++ `rotateRight` 参考实现，作为每对的左侧提交；未完成的 starter 桩和末尾空占位 `5.` 不生成配对。
- `对比.txt` 中提取 3 个小问共 9 份完整备选文字答案，以及 4 个编号小节共 10 份完整 C++ 实现，作为每对的右侧提交。提取时去掉仅含编号的行和分隔线；文本保留原换行字节，因此来自 `对比.txt` 的内容文件保留 CRLF。
- 共 **19 对**：Q1 的 1/2/3 小问各有 3 份候选与同小问原答案配对（9 对）；Q2 的编号 1/2/3/4 各有 2/3/2/3 份候选实现与同编号原实现配对（10 对）。共 26 份提交、26 个内容文件，每份提交一个文件。
- `source_group_id`（`real-group-q1-1` … `real-group-q2-4`）只表示比较时共用的参照答案，不声称候选之间具有共同作者或共同来源。

## 标签与相似度：AI 辅助对比，人工复核确认

初步对比由 AI 编码代理按用户明确要求完成：对每对“同小问/同编号的原答案—候选答案”做文本/代码对比，给出相似度指标和初始标签建议。人工裁决者 `majunshiwoer` 于 2026-12-22 复核并确认了全部 19 对的最终标签及硬负类；`adjudications.json` 的裁决者为 `majunshiwoer`，每条理由都如实写明“AI 辅助初步对比生成建议，经人工复核确认”。相似度只是分析元数据，不是模型输出，也不能证明抄袭。

每对的指标完整记录在 `manifest.json` 的 `similarity_analysis.pairs`：

- 文本：Unicode 小写后只保留字母和数字，计算 `difflib.SequenceMatcher` 序列相似度、最长公共归一化子串、5-gram Jaccard 与包含率。
- 代码：去掉 `//`、`/* */` 注释及全部空白后的字符序列相似度、标识符/数字/标点 token 序列相似度、最长公共归一化子串、5-gram 指标。
- AI 初步建议所用阈值：归一化序列相似度 ≥ 0.90 且最长公共归一化子串 ≥ 200 字符才建议 `copying_positive`（本题没有配对满足）；≥ 0.50 建议 `uncertain`；低于 0.50 的文本建议 `unrelated_negative`，代码建议 `shared_source_negative` 且硬负类为 `CommonLibraryOrBoilerplate`（重合限于题目要求的 C++ 接口和空指针检查等通用样板）。以上建议均由人工裁决者复核确认；正式训练和评估不得按阈值自动生成标签。

本夹具实际标签分布：`uncertain` 11 对、`unrelated_negative` 6 对、`shared_source_negative` 2 对、`copying_positive` 0 对、`permitted_collaboration_negative` 0 对。硬负类仅使用 `CommonLibraryOrBoilerplate` 2 对；其余硬负类未覆盖。`uncertain` 的中文近似改写或代码结构重合原因无法仅凭两份文件确认，经人工复核仍保留 `uncertain`；没有任何一对达到正例阈值，也没有把相似度当作抄袭结论。

## 文件

- `manifest.json` —— 真实内容声明、来源与提取范围、人工裁决与 AI 辅助初步对比的来源说明、相似度分析、计数与产物哈希。
- `exchange.json` —— 仅含六字段的 exchange 行：`example_id`、`left_id`、`right_id`、`label`、`split`、`source_group_id`。全部 `synthetic = false`；`split = train` 只是开发阶段的占位标记，不代表正式分组切分或测试隔离证明。
- `companion_metadata.json` —— 按 `example_id` 索引，含 `hard_negative_class`、`synthetic`（均为 `false`）和 `adjudication_id`。
- `adjudications.json` —— 人工裁决记录，裁决者为 `majunshiwoer`，包含日期、定义版本、理由及两侧整文件支撑 span（原始字节区间 `[0, byte_length)`）；理由中保留 AI 辅助初步对比的来源说明。
- `content_manifest.json` —— 26 个真实内容文件及其原始字节哈希和长度，`synthetic = false`。
- `strata.json` —— 每个示例的 `modality`、`language`、`length_regime`、`cohort_size_regime`、`group_size_regime`、`assignment_family`。来源文件未提供 cohort 规模等真实属性，相应值明确写为 `unknown`；这些标签不是正式切片证据。
- `content/` —— 从原始文件按行区间切出的真实答案与代码，未改写、未截断。
- `source/` —— 两份原始文件的字节级副本。

## 重新生成与检查

在仓库根目录执行（脚本使用 Python 标准库，不需要模型虚拟环境或 Rust 构建）：

```text
python datasets/scripts/generate_real_samples.py --check
```

初次从外部源文件生成：

```text
python datasets/scripts/generate_real_samples.py --source-dir D:/qq/files --write
```
