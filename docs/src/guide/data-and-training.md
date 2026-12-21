# 真实数据与模型训练

本文解释系统如何从人工裁决的成对样本中学习打分器，以及哪些部分由人固定、哪些部分由数据拟合。它面向希望了解项目内部结构的读者。贯穿全文的前提是：**相似度不能证明抄袭**；模型输出只是供人工审查的证据。

## 一个贯穿全文的虚构例子

同一作业、同一 cohort 中有两份提交 S1 与 S2，各自包含 `report.md` 与 `analysis.py`。两份提交都保留了课程 starter 模板和一段公共工具函数；同时，`analysis.py` 中有一段带特定常量与处理顺序的代码，S2 只改了变量名和空白。

这个例子会依次经过标注、哈希与字节区间定位、标签落表、切分、特征、训练、校准和评估。先看五种标签在例子中的含义：

- 如果两份提交只有模板和公共代码重叠，且不存在其他复制证据，标为 `shared_source_negative`，并记录对应的负例类别，例如 `StarterFileOrTemplate` 或 `CommonLibraryOrBoilerplate`。
- 如果 `analysis.py` 中存在可辨识的复制段落，且独立人工裁决确认它无法用模板、公共库、引用许可、允许协作、往年授权复用或生成代码解释，标为 `copying_positive`，并附上可定位到原始字节的证据区间。
- 如果课程政策允许两人共同完成该题，相似实现标为 `permitted_collaboration_negative`。
- 如果两份提交独立完成、没有共享来源或明显相似，标为 `unrelated_negative`。
- 如果证据不足或裁决仍有分歧，标为 `uncertain`。

一个 cohort 有 40 份提交时，有 `40 × 39 / 2 = 780` 个无序候选配对；只有经过人工裁决的配对才会成为训练或评估样本。交换左右两侧不会产生第二个配对。

## 什么由人固定，什么由数据学习

训练过程刻意把两类量分开。

**固定量**不通过拟合得到，而是作为版本化协议或 artifact 固定下来：

- 标签定义与人工裁决结论；
- 内容归一化视图、按 Unicode scalar 的 256/64 分块规则；
- 共享编码器的权重、tokenizer、预处理与 pooling，以及任何已纳入版本的可选 adapter；
- 五个特征的名称与计算方式；
- 数据划分策略、随机种子，以及证据区间到原始字节的引用方式；
- 校准的适用域规则、支持度门槛与评估协议。

**拟合量**由各自允许的数据划分估计：

- 线性打分器的五个权重 `w1` 到 `w5` 与偏置 `b`，只由 `train` 划分估计；
- 校准阶段的 Platt 参数 `slope` 与 `intercept`，只由 `calibration` 的 `fit` 分区估计；
- 如果某个编码器实验使用 LoRA，该 adapter 只作为隔离实验在训练/开发数据上训练，并记录数据版本、adapter 版本与超参数；它一旦被采用，就必须成为共享编码器版本的一部分，对所有内容使用同一套参数。

为什么不能只靠相似度？因为共享 starter 模板、公共库、获准协作和独立实现都可能产生很高的词面或向量相似度。只看相似度会把“共同来源”误当成“复制”。模型的任务不是判断“像不像”，而是学习如何组合多种内容证据，在高相似度的正例与高相似度的负例之间做出排序，并把不确定性和适用边界明确暴露出来。

## 标注代码：逐行区分模板、公共代码与复制

下面继续使用虚构的 `analysis.py`。两个代码块展示原始文件的完整 UTF-8 文本；行号只用于正文说明，不属于文件内容。**标注、注释和解释必须放在原始字节之外**：如果为了说明而在源文件里插入 `# 这里是复制` 之类的注释，原始字节、字节偏移和文件哈希都会改变，证据就不再指向原文件。

### S1 的 `analysis.py`

```python
# 课程作业模板 v3：数据分析
from statistics import mean

def common_normalize(values):
    """公共工具函数：去掉负值并保持顺序。"""
    return [item for item in values if item >= 0]

def score_sequence(values):
    cleaned = common_normalize(values)
    total = 0.0
    for index, item in enumerate(cleaned):
        weight = 2.0 if item > 10 else 1.0
        total += weight * item
    return total / max(len(cleaned), 1)
```

### S2 的 `analysis.py`

```python
# 课程作业模板 v3：数据分析
from statistics import mean

def common_normalize(values):
    """公共工具函数：去掉负值并保持顺序。"""
    return [item for item in values if item >= 0]

def score_sequence(nums):
    filtered = common_normalize(nums)
    acc = 0.0
    for pos, val in enumerate(filtered):
        factor = 2.0 if val > 10 else 1.0
        acc += factor*val
    return acc / max(len(filtered), 1)
```

### 逐行标注表

| 行号（S1 / S2） | 内容 | 归类 | 人工裁决理由 |
|---|---|---|---|
| 1–2 | `# 课程作业模板 v3：数据分析` 与 `from statistics import mean` | 课程 starter 模板，共享来源 | 两侧字节完全相同，属于课程发放的起始模板；即使保留了未使用的 import，也不能作为复制证据。 |
| 3、7 | 空行 | 格式 | 空行不构成语义证据；是否纳入 span 取决于记录约定。 |
| 4–6 | `common_normalize` 函数及 docstring | 公共工具函数，共享来源 | 函数名、实现和中文 docstring 在两侧逐字相同，属于公共代码；标为 `CommonLibraryOrBoilerplate`。 |
| 8 | `def score_sequence(...)` 函数声明 | 复制段落的一部分 | S2 把参数 `values` 改名为 `nums`，但函数职责、参数位置与整体结构仍对应；gold span 从这里开始，覆盖整个函数。 |
| 9 | 调用 `common_normalize` 并赋值 | 复制段落的一部分 | S2 把 `cleaned` 改为 `filtered`，调用顺序与数据流相同。 |
| 10 | 累加器初始化为 `0.0` | 复制段落的一部分 | 两侧同样初始化浮点累加器，仅变量名不同。 |
| 11 | 用 `enumerate` 遍历过滤结果 | 复制段落的一部分 | S2 改为 `pos`、`val`，循环结构与遍历顺序一致。 |
| 12 | 按 `item > 10` 选择 `2.0` 或 `1.0` 权重 | 复制段落的一部分 | 阈值 `10`、系数 `2.0` 与 `1.0` 以及分支方向完全相同；单纯改名和调整空白无法解释这一串特定常量与顺序的对应。 |
| 13 | `total += weight * item` 与 `acc += factor*val` | 复制段落的一部分 | 运算顺序一致，但空白不同：S2 去掉了 `*` 两侧空格。NFKC、casefold 与空白折叠不会移除运算符两侧空格，编码器比较视图不会保证两者相同；字符 5-gram 计算会另外去除空白。结构对应仍由人工确认。 |
| 14 | 返回除以 `max(len(...), 1)` 的结果 | 复制段落的一部分 | 除以长度且用 `max(..., 1)` 防止除零的写法相同。 |

本文示例假设裁决者已经完成独立来源调查，核实并排除共同来源、允许协作、引用许可、往年授权复用和生成代码，再给出 `copying_positive` 的虚构结论；仅凭代码结构和相同常量本身不足以证明实际复制。在该假设下，人工裁决依据是第 8–14 行：控制流、常量、运算顺序和边界处理在重命名与空白调整后仍逐项对应，而第 1–6 行已经被共享模板与公共工具解释。gold span 只覆盖第 8–14 行，不把模板和公共函数混入复制证据。裁决记录还需要写明：第 1–2 行为 `StarterFileOrTemplate`，第 4–6 行为 `CommonLibraryOrBoilerplate`，这些共同来源不能用来支持正例。

注意，S1 与 S2 的整份文件哈希不同，第 8–14 行的字节也不相同：S2 改了变量名和空白。复制证据不是“两份文件字节相等”，而是人工确认的语义与结构对应；证据 span 在左右两侧分别指向各自原文件里的实际字节。当前五个特征并不直接接收人工局部复制证据或共同来源标签；它们只从内容计算，标签仅在监督阶段作为目标 `y`。

## 手工定位字节区间与计算哈希

`annotations.json` 里的 span 使用 `side`、`file_id`、`content_sha256` 和原始字节的零基半开区间 `[start_byte, end_byte)`。这里的偏移是 **UTF-8 字节偏移**，不是 Python 字符串的字符下标，也不是归一化文本的偏移；`content_sha256` 是整份原始文件的 SHA-256，不是片段哈希。

手工定位的步骤是：

1. 保持原始 UTF-8 文件不变，不要改写换行、空白、BOM 或中文标点；记录文件的实际换行约定（下面的代码使用 `\n` 并在最后一行后保留一个换行）。
2. 把原始文本编码为 UTF-8 字节，例如中文“数”在 UTF-8 中占 3 个字节，而 Python 字符串下标只前进 1。
3. 对完整字节计算 SHA-256，作为该文件的 `content_sha256`。
4. 用行号确定片段：每行起始字节偏移等于它之前所有行的字节长度之和；半开区间的结束偏移等于最后一行结束处（若采用“包含行尾换行”的约定，就包含该行 `\n` 的字节）。
5. 校验 `0 <= start_byte < end_byte <= len(data)`，并用 `data[start_byte:end_byte]` 确认截取的正是预期文本。
6. 把区间写入 span，并在读取或评估时重新核对文件哈希与区间切片；任一项不符就拒绝该 span，而不是截断或近似匹配。

下面的代码只使用 Python 标准库，完整复现上述两个虚构文件，计算文件哈希、公共来源区间与复制区间，并打印结果。它演示标注和字节定位，不是训练器或特征提取实现。

```python
import hashlib

S1 = '''# 课程作业模板 v3：数据分析
from statistics import mean

def common_normalize(values):
    """公共工具函数：去掉负值并保持顺序。"""
    return [item for item in values if item >= 0]

def score_sequence(values):
    cleaned = common_normalize(values)
    total = 0.0
    for index, item in enumerate(cleaned):
        weight = 2.0 if item > 10 else 1.0
        total += weight * item
    return total / max(len(cleaned), 1)
'''

S2 = '''# 课程作业模板 v3：数据分析
from statistics import mean

def common_normalize(values):
    """公共工具函数：去掉负值并保持顺序。"""
    return [item for item in values if item >= 0]

def score_sequence(nums):
    filtered = common_normalize(nums)
    acc = 0.0
    for pos, val in enumerate(filtered):
        factor = 2.0 if val > 10 else 1.0
        acc += factor*val
    return acc / max(len(filtered), 1)
'''

def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()

def line_span(data: bytes, first_line: int, last_line: int) -> tuple[int, int]:
    lines = data.splitlines(keepends=True)
    start = sum(len(line) for line in lines[: first_line - 1])
    end = sum(len(line) for line in lines[:last_line])
    return start, end

for name, text in (("S1", S1), ("S2", S2)):
    data = text.encode("utf-8")
    header_start, header_end = line_span(data, 1, 2)
    common_start, common_end = line_span(data, 4, 6)
    copied_start, copied_end = line_span(data, 8, 14)
    assert data[header_start:header_end].startswith(b"# ")
    assert b"common_normalize" in data[common_start:common_end]
    assert b"score_sequence" in data[copied_start:copied_end]
    print(name, "bytes=", len(data), "sha256=", sha256_hex(data))
    print("  header[1-2]=", (header_start, header_end), "sha256=", sha256_hex(data[header_start:header_end]))
    print("  common[4-6]=", (common_start, common_end), "sha256=", sha256_hex(data[common_start:common_end]))
    print("  copied[8-14]=", (copied_start, copied_end), "sha256=", sha256_hex(data[copied_start:copied_end]))

s2_bytes = S2.encode("utf-8")
anchor = "factor = 2.0 if val > 10 else 1.0".encode("utf-8")
anchor_at = s2_bytes.find(anchor)
assert anchor_at >= 0
print("S2 anchor_start=", anchor_at, "anchor_end=", anchor_at + len(anchor))
print("中文 '数' UTF-8 字节数=", len("数".encode("utf-8")))
```

这段代码在保留末尾换行的确切文本上输出：

```text
S1 bytes= 451 sha256= 5528f11fef427af4948c131b0f4077b23f5a70d515b35df8994383f8add0d0f1
  header[1-2]= (0, 67) sha256= b0e9466b111a9a187dd313327020780c131ef8f31d38ace289793e299affc5de
  common[4-6]= (68, 210) sha256= d6c595b04b76533f8d4042c2e4af0eafcc3734b82c044134254ece810f46decf
  copied[8-14]= (211, 451) sha256= bc8a45df4c74fda59714a28fd6149516bd12b73e7b3b710d1cd132cb7ae7604e
S2 bytes= 437 sha256= 3aafbccffc2d4b6b397b92bb46dfd3c6bc7ba5a3cc8bf5f1241d975fa5b93a9b
  header[1-2]= (0, 67) sha256= b0e9466b111a9a187dd313327020780c131ef8f31d38ace289793e299affc5de
  common[4-6]= (68, 210) sha256= d6c595b04b76533f8d4042c2e4af0eafcc3734b82c044134254ece810f46decf
  copied[8-14]= (211, 437) sha256= 290c356e8b9eff5ce72f5c6d1b63af585de7070b1b6ef6f020264173572518b6
S2 anchor_start= 338 anchor_end= 371
中文 '数' UTF-8 字节数= 3
```

由此得到的文件哈希与 span 是：

- S1 文件哈希：`5528f11fef427af4948c131b0f4077b23f5a70d515b35df8994383f8add0d0f1`；第 8–14 行对应 `[211, 451)`。
- S2 文件哈希：`3aafbccffc2d4b6b397b92bb46dfd3c6bc7ba5a3cc8bf5f1241d975fa5b93a9b`；第 8–14 行对应 `[211, 437)`。
- 两侧第 1–2 行都是 `[0, 67)`，第 4–6 行都是 `[68, 210)`，且对应字节完全相同；它们是共享来源，不是复制正例的证据。

只要换行从 `\n` 变成 `\r\n`、末尾多一个空行或中文标点被替换，文件 SHA-256 就会改变，字节长度与相关偏移也可能改变；因此标注必须针对实际保存的原始字节，而不是编辑器里看到的文本。

## 从人工裁决到六字段交换、Companion Metadata 与特征

标注完成后，不同用途的信息分开保存，互不混写：

- **六字段 exchange** 只表达样本身份、标签和划分，供训练、校准和评估共同使用。
- **annotations.json** 保存人工裁决、理由、定义版本和 gold spans，用来追溯标签和核验证据，不进入特征。
- **受限 companion metadata** 按 `example_id` 保存 `hard_negative_class`、`synthetic`、`adjudication_id`、评估分层与校准 `calibration_part`，用于切片、补充样本核算和校准分区，不改变 exchange 字段，也不进入特征。
- **特征向量** 只由不可变原始内容和声明的上下文计算，再按 `example_id` 与样本关联。

例子中 S1–S2 的六字段记录是：

```json
{"example_id":"ex-fic-s1s2","left_id":"sub-fic-s1","right_id":"sub-fic-s2","label":"copying_positive","split":"train","source_group_id":"grp-fic-1"}
```

对应的人工裁决记录（保存在 `annotations.json` 中）是：

```json
{
  "adjudication_id": "adj-fic-s1s2-001",
  "adjudicator": "reviewer-fic-1",
  "adjudicated_on": "2026-01-15",
  "definition_version": "ontology-v1",
  "label": "copying_positive",
  "rationale": "S1 与 S2 的 analysis.py 第 8-14 行在控制流、常量 2.0/10/1.0 与处理顺序上对应；S2 仅修改变量名并调整空白。第 1-6 行为课程 starter 模板与公共工具函数，已作为共享来源排除。",
  "supporting_spans": [
    {
      "side": "left",
      "file_id": "file-fic-s1-analysis",
      "content_sha256": "5528f11fef427af4948c131b0f4077b23f5a70d515b35df8994383f8add0d0f1",
      "start_byte": 211,
      "end_byte": 451
    },
    {
      "side": "right",
      "file_id": "file-fic-s2-analysis",
      "content_sha256": "3aafbccffc2d4b6b397b92bb46dfd3c6bc7ba5a3cc8bf5f1241d975fa5b93a9b",
      "start_byte": 211,
      "end_byte": 437
    }
  ]
}
```

同一个 `example_id` 的 companion metadata 可以包含：

```json
{
  "hard_negative_class": null,
  "synthetic": true,
  "adjudication_id": "adj-fic-s1s2-001"
}
```

这两个虚构示例文件是为说明结构而生成的 synthetic 数据，因此 `synthetic` 为 `true`。正式训练会由上游排除 synthetic；上面的 exchange 行仅用于演示字段格式与监督目标映射，不代表实际训练样本。

本例是正例，因此没有负例类别；如果它是只有模板重叠的负例，这里会记录 `StarterFileOrTemplate` 或 `CommonLibraryOrBoilerplate`。如果它属于 `calibration` 划分，还会在 companion metadata 中记录 `calibration_part` 是 `fit` 还是 `check`；exchange 的 `split` 仍只是 `calibration`。

特征也在之后单独计算。下面是一个**虚构的示意特征向量**，仅用于说明字段与隔离关系：其中的 3 个 chunk/侧是另一个假设输入，并非前述两段完整示例文件的实际分块结果，数值也不是实际特征计算输出。这个假设输入中两侧各有 1 个匹配 chunk，因此 `bilateral_min_coverage` 为 `1 / 3 ≈ 0.33`：

```json
{
  "bilateral_min_coverage": 0.33,
  "max_char5_jaccard": 0.62,
  "max_cosine": 0.87,
  "robust_cohort_anomaly": 1.40,
  "missingness_flag": 0.0
}
```

这五行特征不包含 `label`、裁决理由、`supporting_spans`、`hard_negative_class`、`adjudication_id`、`left_id`、`right_id`、文件名、提交时间或提交顺序。在正式训练数据中，样本的 `label` 只被转换成监督目标 `y`（本例 `y = 1` 仅用于说明该映射）；`example_id` 只用于把样本和特征表对应起来，不能进入特征值。companion metadata 只用于分层切片与校准分区，不能进入模型输入。

## 多个反例：相似、共享来源与真正复制的边界

下面这些反例都可能是高相似度样本，但标签与处理不同。

1. **只有模板和公共工具重叠（`shared_source_negative`）**  
   即上面例子的第 1–6 行。两份文件甚至可能大部分字节相同，`max_char5_jaccard` 与 `max_cosine` 都很高，但人工裁决清楚记录了 `StarterFileOrTemplate` 与 `CommonLibraryOrBoilerplate`，所以 `y = 0`。希望模型能够学习的是：没有局部复制证据时，高整体相似度不足以支持复制正例。

2. **允许的结对协作（`permitted_collaboration_negative`）**  
   课程政策明确允许两人共同完成该题时，两份相似的 `analysis.py` 可能共享同一套思路与代码结构。即使逐行接近，只要协作在作业政策范围内且经人工确认，仍标为负例，并记录 `PermittedGroupWork`。评估必须单独报告这一类的假阳性率，不能把它算进复制正例。

3. **往年授权复用（`PriorYearAuthorizedReuse`）**  
   教师允许学生复用往年公开的参考实现，或同一份往年代码被明确授权再次使用。跨提交、跨年份也可能出现高度相似的常量与顺序；但它有授权来源，标为共享来源负例，而不是复制正例。

4. **引用或许可资料（`CitedOrLicensedMaterial`）**  
   两名学生都引用了同一本教材中的标准算法，或使用了同一份许可代码库。重叠来自被引材料；即使证据 span 指向完全相同的一段代码，也应标为负例，并在裁决理由中说明引用或许可来源。

5. **生成代码（`GeneratedCode`）**  
   两名学生使用了同一个代码生成器、脚手架或模板生成函数，生成结果结构高度相似。如果人工裁决确认相似性完全由允许的生成来源解释，则记录 `GeneratedCode` 并归为相应 hard negative；否则必须依据课程政策与人工证据裁决。生成代码本身不会自动判正，也不会自动判负。

6. **表面相似但关键运算不同（可能是 `unrelated_negative`，也可能是 `uncertain`）**  
   例如两份独立提交都出现相同的循环和变量命名风格，但一份是：

   ```python
   total += 2.0 * item if item > 10 else item
   ```

   另一份是：

   ```python
   total += item / 2.0 if item > 10 else item
   ```

   两者词法、缩进和主干结构接近，`max_char5_jaccard` 与 `max_cosine` 可能不低，但 `* 2.0` 与 `/ 2.0` 改变语义，且没有证据表明它们共享具体来源。如果人工确认两人独立完成且没有共同来源，标为 `unrelated_negative`；如果证据不足以排除其他解释或裁决仍有分歧，必须标为 `uncertain`，不能因为相似度较高就强行归入正例或负例。

7. **不确定样本（`uncertain`）**  
   两名审查者对某段代码究竟属于公共库变体还是复制段落存在分歧，或原始证据不完整。此时保留 `uncertain`，不进入训练集的正负拟合，不进入正负指标的分母；它单独保留使后续可以补充证据和复审。相似度分数、置信度或模型排名都不能替代人工裁决来消除冲突标签。

这些反例共同说明：特征值可以提示“哪里值得看”，但标签只能来自人工对来源、政策、引用、生成方式和可定位 span 的判断。

## 从原始字节到五个特征：详细步骤

文本、代码和混合内容走同一套步骤。顺序如下：

### 步骤 1：保存不可变原始字节

读取原始 UTF-8 文件，计算整份文件的 SHA-256，并保留字节长度。原始字节不可改写、不可截断、不可在证据引用时重新编码。后续所有证据 span 都回到这份原始字节上核对。

### 步骤 2：分块并保留来源

按 Unicode scalar 计数切分文本，每个 chunk 256 个 scalar，步长 192，即相邻 chunk 重叠 64 个 scalar：

```text
chunk 0: [0, 256)
chunk 1: [192, 448)
chunk 2: [384, 600)
```

一个 600 scalar 的文件因此产生 3 个 chunk。每个 chunk 携带 `chunk_id`、`text`、`media_type`（`text`、`code` 或 `mixed`），并保留所属文件信息；分块顺序固定，交换左右侧不会改变 chunk 内容本身。

### 步骤 3：归一化比较视图

编码器使用自身冻结的预处理，对 chunk 文本生成比较视图：Unicode NFKC 规范化、casefold、空白折叠。归一化只用于让比较不受全角/半角与大小写差异干扰；空白折叠压缩连续空白，但不会移除运算符两侧的空格，因此 S1 的 `weight * item` 与 S2 的 `factor*val` 在编码器预处理后仍不相同；字符 5-gram 计算会另外去除空白。归一化不覆盖原始字节，也不能用来生成证据偏移；证据 span 始终回到两侧各自的原始字节。

### 步骤 4：共享编码器编码

两侧、所有媒体类型都使用同一份编码器 artifact：相同的权重、tokenizer、预处理与 pooling，映射到同一个向量空间。输出保持输入顺序与 `chunk_id`，每个向量分量为有限的 IEEE 754 binary32（`f32`），并附带 `artifact_id` 与 `artifact_sha256`。交换左右提交时相似度不变；文本与代码混合的配对只记录一个编码器标识。

### 步骤 5：计算五个固定特征

对左右两侧所有 chunk 计算余弦相似度矩阵。设左侧有 `L` 个 chunk、右侧有 `R` 个 chunk，矩阵元素为：

```text
cos(i, j) = dot(left_i, right_j) / (|left_i| * |right_j|)
```

然后计算五个特征。

**`max_cosine`**：矩阵中的最大值，即最相似的一对 chunk 的余弦相似度，越接近 1 越同向。

**`bilateral_min_coverage`**：先分别计算两侧被匹配覆盖的 chunk 比例，再取较小值。匹配阈值固定为 chunk 余弦相似度不低于 0.5：

```text
left_coverage  = 左侧存在 best_match >= 0.5 的 chunk 数 / L
right_coverage = 右侧存在 best_match >= 0.5 的 chunk 数 / R
bilateral_min_coverage = min(left_coverage, right_coverage)
```

例如左侧 3 个 chunk 有 2 个匹配、右侧 5 个 chunk 有 1 个匹配，则 `left_coverage = 2/3`、`right_coverage = 1/5`，最终取 `0.20`。取最小值可以阻止“较长的一侧几乎都被覆盖、另一侧只有很小一段”被误读为高覆盖。

**`max_char5_jaccard`**：对两侧归一化文本去掉空白后，分别构造字符 5-gram 集合，计算交集大小除以并集大小：

```text
J = |G(left) ∩ G(right)| / |G(left) ∪ G(right)|
```

如果并集为空，结果为 0。它是全局词面重叠的粗略信号，不能区分模板、公共代码与复制段落。

**`robust_cohort_anomaly`**：把当前配对的相似度（默认取 `max_cosine`，若有显式提供的 cohort 相似度则使用该值）与独立 peer 基线比较。peer 基线必须排除当前配对涉及的两份提交，例如计算 S1–S2 时不能使用包含 S1 或 S2 的配对；至少需要 10 个独立且有限的 peer 配对，否则该特征不可用。排除当前配对两份提交、保证 peer 独立性且来自允许的 cohort 是调用方与规范责任；当前特征提取函数只接收纯数值序列，无法自行验证这些条件。基线用中位数与中位数绝对偏差计算：

```text
anomaly = (value - median(peers)) / (1.4826 * MAD(peers))
MAD(peers) = median(|peer - median(peers)|)
```

例如 10 个 peer 相似度为 `0.10, 0.10, 0.11, 0.11, 0.11, 0.12, 0.12, 0.12, 0.13, 0.13`，中位数是 `0.115`，绝对偏差中位数是 `0.010`；若当前配对相似度为 `0.20`，则异常度为 `(0.20 - 0.115) / (1.4826 * 0.010) ≈ 5.73`。常见的共享模板会使当前配对与 peer 基线接近，异常度不会很高。

**`missingness_flag`**：显式表示特征是否缺失。当 peer 少于 10 个、存在非有限值、文本为空，或 `MAD = 0` 且当前值不等于中位数时，异常度不可用，`missingness_flag` 置为 1；若 `MAD = 0` 且当前值等于中位数，异常度为 0 且可使用。当前基线在不可用时把数值位置填 `0.0` 并同时把 `missingness_flag` 置为 1；消费方必须读取标记，不能把 `0.0` 当作正常值或静默补零。

五个特征都只由内容与声明的任务上下文产生；交换左右两侧，五个特征不变；重命名文件、打乱提交顺序或移除时间戳也不会改变分数。标签、裁决理由、gold spans、负例类别、作者、提交标识与审查者身份都不能进入特征。

## 防泄漏的按组切分：步骤与失败条件

如果同一个提交、同一个作者或同一个近重复簇同时出现在训练集和测试集，模型可能记住具体内容而不是学到可迁移证据，评估结果就会虚高。因此切分必须按独立单元进行。

### 步骤 1：先做内容近重复检测

在分配 split 之前，只用内容信号检测近重复，生成近重复簇。标识符、时间戳、文件名、作者键与提交顺序不能作为近重复检测信号；作者键等标识信息可在授权范围内用于泄漏图分组，但不能进入内容模型特征。检测结果用于建立泄漏图，而不是用来自动创建或修改标签。

### 步骤 2：建立泄漏图

图的节点是 example。两个 example 只要满足任一条件就连接一条边：

- 共享某个提交：`left_id` 或 `right_id` 相同；
- 共享 `source_group_id`；
- 共享作者或作者组；
- 属于同一复制簇；
- 属于同一近重复簇；
- 共享来源/模板；
- 共享相同内容 SHA-256（内容完全相同的提交仍保留不同提交标识和不同 example，但进入同一分量）。

### 步骤 3：连通分量作为原子单元

图中的每个连通分量不可拆分。例子中 S1–S2 与 S2–S3 两个 example 共享 S2，即使其他信号不同，也必须进入同一个 split。连通分量整体分配到 `train`、`calibration` 或 `test`；任何提交、作者、近重复簇、模板单元都不能跨 split，跨 split 的近重复边数必须为 0。

### 步骤 4：应用强制约束

synthetic 样本强制进入 `train`，不能进入 `calibration` 或 `test`；条件允许时，把按时间或 offering 留出的单元放入 `test`；如果强制约束导致某个分量同时要求进入不同 split，或使某个 split 无法满足非空要求，切分必须失败并返回类型化错误，不输出部分 exchange。

### 步骤 5：按独立分量分配 70/15/15

目标是在独立连通分量层面按 70% `train`、15% `calibration`、15% `test` 分配，而不是按提交数或 example 数硬凑比例。分量按记录的策略版本与种子确定性排序，平局时依次用最小的 `source_group_id`、最小的 `example_id` 打破；分配时最小化组数相对目标的偏差，并以 `train`、`calibration`、`test` 作为确定性平局顺序。只要至少存在 3 个可分配分量，就尽量保持三个 split 非空。实际组数、样本数、强制约束与偏差记录在 split proof 中。

### 步骤 6：校准分量再分 fit/check

`calibration` 中的独立分量再按 50/50 确定性分成 `fit` 与 `check`，同一分量不能同时出现在两边。这个分区记录在 split proof 与 companion metadata 的 `calibration_part` 中，六字段 exchange 的 `split` 仍为 `calibration`。任何策略版本、种子、标签定义版本或分组输入的变化都会产生新的划分版本，而不是改写旧划分。

### 步骤 7：验证并冻结

切分结果必须验证：零跨 split 共享提交、作者、复制簇、近重复簇、模板单元；零跨 split 近重复边；synthetic 只能在 `train`；校准 `fit`/`check` 分组不交叠；exchange、元数据、裁决、内容与 split proof 的摘要一致。`test` 在任何拟合、校准或阈值选择之前锁定并封存。

一个常见陷阱是：如果某一类的所有配对都共享同一个模板或同一个 `source_group_id`，它们会在泄漏图里连成一个巨大分量，导致三个 split 无法同时非空，或校准的 `fit`/`check` 拿不到各自的独立组。需要真正独立的作者、簇、模板或 offering 形成多个分量；不能为了凑比例拆开连通分量，也不能伪造独立组。

## 训练数学：从特征到 raw score、损失与梯度

当前基线在 `train` 划分上拟合带 L2 正则的 logistic 回归，输入是固定五特征。训练过程对异常输入严格拒绝：只接受 `train` 划分；拒绝 `calibration`、`test`、`uncertain`、重复 `example_id`、缺失或名称不一致的特征、非有限特征值，以及只有单一类别的训练集。`synthetic` 由上游排除，通用 trainer 不负责识别它。

对每条样本，五个特征依次记为 `x1` 到 `x5`。监督目标定义为：`copying_positive` 对应 `y = 1`，其余确定标签（`shared_source_negative`、`permitted_collaboration_negative`、`unrelated_negative`）对应 `y = 0`。`uncertain` 不参与拟合，也不进入正负指标分母。

### 线性分数与 sigmoid

线性 raw score 是：

```text
z = b + w1*x1 + w2*x2 + w3*x3 + w4*x4 + w5*x5
```

sigmoid 把任意实数 `z` 映射到 0 到 1：

```text
p = 1 / (1 + exp(-z))
```

### 损失函数

训练损失是平均 logistic loss 加上 L2 惩罚：

```text
L = (1/N) * Σ_i [ -y_i * ln(p_i) - (1 - y_i) * ln(1 - p_i) ] + (l2 / 2) * Σ_j w_j^2
```

其中 `N` 是训练样本数，外层 `Σ_i` 遍历样本，`Σ_j` 遍历五个权重。对单个样本，若 `y = 1`，损失项是 `-ln(p)`，会随 `p` 接近 1 而趋近 0；若 `y = 0`，损失项是 `-ln(1 - p)`，会随 `p` 接近 0 而趋近 0。预测越错，损失越大。L2 项让权重倾向于较小值，减少对单一特征的依赖；偏置 `b` 不被 L2 惩罚。

### 梯度与更新

对单个样本，sigmoid 的导数是 `dp/dz = p * (1 - p)`，代入 logistic loss 后得到 `dl/dz = p - y`。对全批取平均并加上 L2 正则的导数，得到：

```text
dL/db   = (1/N) * Σ_i (p_i - y_i)
dL/dw_j = (1/N) * Σ_i (p_i - y_i) * x_ij + l2 * w_j
```

更新规则为：

```text
b   <- b   - learning_rate * dL/db
w_j <- w_j - learning_rate * dL/dw_j
```

梯度直觉是：

- 正例的 `p` 太低时，`p - y` 为负；在其他因素不变时，该样本的梯度贡献倾向于提高 `z`，使 `p` 朝 1 移动；
- 负例的 `p` 太高时，`p - y` 为正；在其他因素不变时，该样本的梯度贡献倾向于压低 `z`，使 `p` 朝 0 移动；
- 共享来源负例往往具有不低的 `max_cosine` 与 `max_char5_jaccard`，却要求更低的分数；它们通过标签监督训练，使模型有机会降低对整体相似度的依赖。最终权重变化取决于整个批次的平均梯度与 L2 项，不能由单个样本或单个特征单独断定；
- L2 项在每个更新步骤把权重往 0 拉，但不会改变偏置的更新。

训练前按 `example_id` 排序，保证相同训练数据得到相同顺序和相同结果。当前基线默认重复 600 轮，`learning_rate = 1.0`，`l2 = 0.001`；权重从 0 开始，偏置用平滑 base rate 初始化：

```text
base_rate = (positives + 1) / (N + 2)
b = ln(base_rate / (1 - base_rate))
```

全批训练的伪代码是：

```text
按 example_id 排序 train 样本
w_j = 0
b = ln(base_rate / (1 - base_rate))
重复 600 轮：
    对每条样本计算 z_i 与 p_i
    g_b = (1/N) * Σ_i (p_i - y_i)
    g_j = (1/N) * Σ_i (p_i - y_i) * x_ij + l2 * w_j
    b   = b   - learning_rate * g_b
    w_j = w_j - learning_rate * g_j
冻结 w 与 b 作为 scorer artifact
```

### 一次数值更新示例

为了看清公式，假设只有一个训练样本，`y = 1`，特征为 `x = (0.5, 0.2, 0.8, 0.0, 0.0)`，初始 `w = (0, 0, 0, 0, 0)`、`b = 0`，`learning_rate = 0.1`，`l2 = 0.001`。这是单样本梯度示意，不能作为实际 trainer 的输入：`LinearTrainer` 要求训练集同时包含正负两类，且默认偏置不是 `0`，而是按平滑 base rate 初始化；下面的数字也不是实际训练结果。

```text
z = 0
p = 1 / (1 + exp(0)) = 0.5
L = -ln(0.5) ≈ 0.6931

dL/db   = 0.5 - 1 = -0.5
dL/dw1  = (0.5 - 1) * 0.5 + 0.001 * 0 = -0.25
dL/dw2  = (0.5 - 1) * 0.2 + 0.001 * 0 = -0.10
dL/dw3  = (0.5 - 1) * 0.8 + 0.001 * 0 = -0.40
dL/dw4  = 0
dL/dw5  = 0
```

一次更新后：`b = 0.05`，`w = (0.025, 0.01, 0.04, 0, 0)`。此时线性分数变为 `z = 0.05 + 0.025*0.5 + 0.01*0.2 + 0.04*0.8 = 0.0965`，`p` 从 0.5 上升到约 0.524。这只是沿着该单样本梯度方向的一次更新；全批训练中某个样本的分数是否真的上升或下降，还取决于同批其他样本的梯度与 L2 项。如果把同一条样本的 `y` 改为 0，该样本的梯度方向相反，会倾向于使 `p` 下降，这正是 hard negative 能校正“仅靠相似度”倾向的直觉来源。

训练结束后只冻结 `w` 与 `b` 为 scorer artifact；scorer 输出线性 raw score，不输出概率。评分满足顺序无关：传入特征的顺序不影响结果。重命名文件、打乱提交顺序或移除时间戳也不会改变分数。

## 校准：细节、支持度与阈值冻结

raw score 不是概率，不同特征尺度或 cohort 下的分数也不能直接当成风险百分比。校准只使用独立的 `calibration` 划分，并进一步分为 `fit` 与 `check` 两个不共享独立组的分区。

### 步骤 1：排除不可用样本并核对分区

校准输入必须是 `calibration` 样本；`uncertain` 与 synthetic 被排除。每条参与校准的样本必须通过 companion metadata 提供 `calibration_part`，取值为 `fit` 或 `check`；缺少分区或分区无效会报错。校准 `fit` 必须同时包含正负两类，否则无法拟合。

### 步骤 2：只在 fit 上拟合 Platt scaling

Platt 校准的公式是：

```text
p = 1 / (1 + exp(-(slope * raw_score + intercept)))
```

`slope` 与 `intercept` 只由 `fit` 分区的样本和标签拟合，通常使用标准化后的确定性 logistic 拟合；`check` 分区不参与参数拟合。拟合过程不需要也不允许使用 `test` 样本。

### 步骤 3：在 check 上检查校准质量

`check` 完全留出，用来计算并报告：

- Brier score：`(1/M) * Σ_i (p_i - y_i)^2`；
- log loss：`-(1/M) * Σ_i [ y_i * ln(p_i) + (1 - y_i) * ln(1 - p_i) ]`；
- 带 10 个等宽分箱与每箱计数的 ECE：`Σ_b (n_b / M) * |箱内平均预测 - 箱内实际正例率|`；
- 区间覆盖率：真实标签落在预测区间内的比例；
- 与常数 base-rate predictor 的 Brier 和 log loss 对比。

每个支持分层（模态、语言、长度档、cohort 规模档、作业族）必须在 `fit` 和 `check` 两侧各自满足：至少 20 个正例、20 个负例、5 个独立组；并且 `check` 上的 Brier 或 log loss 高于常数 base-rate predictor（超过容差）时，该分层不获得数值校准资格。未满足条件的分层只输出序数的 `uncalibrated` 状态，不给数值概率。这个门槛防止在样本太少或校准效果不如“永远报基准正例率”时伪装出精确概率。

### 步骤 4：概率区间、适用域与完全解释

校准后的概率区间用 `p ± 1.96 * sqrt(p * (1 - p) / n)` 计算并截断到 `[0, 1]`，其中 `n` 是该分层的支持样本数；它表达的是校准估计的不确定性，不是“抄袭概率”或法律结论。

每个受支持分层还记录适用域：拟合时观测到的 `raw_score` 最小值与最大值。调用时如果 `raw_score` 落在适用域之外，或缺少受支持的分层记录，输出 `uncalibrated`，而不是外推概率。对于完全由共享来源或允许协作解释的配对，校准器直接返回 `fully_explained`，不分配复制阳性的概率或风险带。

### 步骤 5：冻结阈值

面向 90% precision 的阈值只在 `calibration`/`check` 上选取并冻结，绝不在 `test` 上调整。阈值策略、校准 artifact、适用域和支持度记录都有版本与哈希；修改拟合数据、校准参数、支持度定义或阈值策略都会产生新的 artifact 版本，并使旧效果声明失效。

## 独立评估：盲法、指标、消融与限制

`test` 在锁定后只能用于最终评估，不得参与拟合、校准、模型选择、消融选择或阈值调整。评估由独立控制流程执行：先核对数据包、模型 artifact、编码器、tokenizer、归一化/分块版本、scorer、校准、阈值策略、evaluator、配置、种子与环境摘要，再在受限环境中读取封存的 `test`，不向模型开发侧反馈 `test` 内容或标签。

评估报告包含：

- 配对排序指标：AP/PR-AUC、每个 assignment 的 top-10 precision/recall、90% precision 下的 recall；同分时以稳定的规范配对 ID 排序，PR 曲线按同分阈值整组处理，不拆分并列；某个 assignment 的合格配对数少于 10 时使用全部合格配对并报告分母；没有合格正例时 recall 标为不可用；
- 校准质量：Brier、log loss、带分箱计数的 ECE、区间覆盖率；
- 每个 hard-negative 类别的 FPR，以及共享来源与获准协作的误报行为；
- 候选模式相对穷尽配对的覆盖与召回、漏掉的正例；
- 证据 span 相对人工 gold spans 的 precision/recall/IoU，以及 100% offset/hash 有效性；
- 群组误合并与群体误高风险、计算成本；
- 按模态、语言、长度、cohort 规模与群体规模的切片结果。

指标的置信区间按独立组做 95% cluster bootstrap（默认 1000 次、seed 42）；独立组不足时置信区间标为不可用，这不等于相应指标值本身不可用，也不得伪造区间。`uncertain` 与 synthetic 单独列出；synthetic 不能作为有效性证据；`uncertain` 不进入正负指标分母。评估还必须包含规定的消融对比：精确哈希基线、词法/模糊基线、整篇 pooling 与 chunked encoder、cohort 归一化开关、归一化视图变体、chunk 大小与重叠变体、top-1 与覆盖/top-k 聚合、共享来源处理开关、candidate 与 exhaustive 模式、小 cohort 回退，以及校准开关。

必须同时看到的限制包括：

- **候选模式覆盖不完整**：被跳过的配对不是“低风险”，只是没有被评估；要了解召回与盲区必须对照穷尽结果。
- **小 cohort 信息不足**：独立 peer 少于 10 个时，稳健 cohort 异常度不可用，应明确标记 `missingness_flag = 1` 或使用未校准的序数结果。
- **未校准领域不是概率**：不满足分层支持度或落在适用域之外的样本只提供序数信息，不能显示为校准后的概率。
- **高相似度不等于抄袭**：共享模板、公共库、获准协作、引用材料、往年复用和生成代码都可能产生高相似度；证据 span 仍需人工核对原始字节。
- **评估范围有限**：结果只在授权数据、标签定义、切分策略与校准适用域覆盖的范围内成立；模型不会触发自动处分，人工审查与申诉始终保留。

## 基线实现与实验候选

当前可离线运行的基线由确定性 hashed n-gram 共享编码器、固定五特征提取、带 L2 的 logistic scorer、Platt 校准器和冻结评估器组成。它不依赖外部服务或网络；相关 encoder、scorer 和 calibration artifacts 带版本与哈希，公开评分接口只返回裸 `float`，其版本与哈希由对应 artifact 与调用上下文提供。

`Qwen3-Embedding-0.6B` 及其可选 LoRA 是隔离的实验候选，不是部署依赖；base encoder、LoRA 与更简单的精确哈希/词法基线必须在同一 split、同一 manifest 与同一标签规则下比较，LoRA 只能使用训练/开发划分并记录数据版本、adapter 与超参数。替换或移除实验 adapter 不应破坏系统一致性；如果某个 adapter 被采用，它必须作为带标识与哈希的共享编码器版本的一部分，对所有内容一视同仁。无论采用哪种编码器或实验配置，以下边界不变：**相似度不能证明抄袭**，所有结论都由授权人工审查者在证据与限制范围内作出。

## 从标注到冻结：端到端操作顺序

把上面的环节串起来，完整流程是：

1. 确认数据授权范围、用途与批准的保留期限；保存原始 UTF-8 文件字节，计算整份文件 SHA-256，不截断、不改写原始内容。
2. 用不透明提交标识与文件标识组织提交，记录媒体类型与文件哈希；不包含直接身份或受保护属性。
3. 只依赖内容做近重复检测，准备泄漏图所需的共享提交、作者、复制簇、近重复簇、模板与内容哈希关系。
4. 由人工逐对裁决：确定五个标签之一，必要时记录六个 hard-negative 类别之一，写明裁决人、日期、定义版本与理由，对支持结论的片段计算原始字节区间并写入 `supporting_spans`；冲突标签重新裁决，`uncertain` 单独保留。
5. 分别整理 `manifest.json`、原始文件、`annotations.json`、受限 companion metadata、六字段 exchange、split proof 与 SHA-256 摘要清单；标签不得由相似度或模型分数自动生成。
6. 建立泄漏图，把连通分量作为不可拆分单元；按记录的策略版本与种子在分量层面分配 70/15/15，应用 synthetic 只进 `train`、时间或 offering 留出进 `test` 等强制约束，并把校准分量再分成互不共享组的 50/50 `fit`/`check`。
7. 验证零跨 split 泄漏单元、零跨 split 近重复边、synthetic 只在 `train`、校准 `fit`/`check` 不交叠；任何约束不可满足时失败，不输出部分切分；在拟合之前锁定 `test` 与 split proof。
8. 从不可变原始内容提取特征：按 256/64 分块、使用同一共享编码器 artifact、生成有限的 `f32` 向量，计算五个固定对称特征，并验证交换左右侧与移除标识信息后结果不变；特征中不出现标签、裁决、文件名、时间、顺序或身份。
9. 只用 `train` 划分拟合 logistic 打分器：正例 `y = 1`，确定负例 `y = 0`，排除 `uncertain` 与 synthetic；按 `example_id` 排序执行全批更新，冻结权重与偏置为 raw scorer。
10. 只用 `calibration` 的 `fit` 分区拟合 Platt 参数；在留出的 `check` 分区检查 Brier、log loss、ECE、区间覆盖率与分层支持度，记录适用域和不支持分层；完全共享来源或允许协作的配对返回 `fully_explained`；只在 `calibration`/`check` 上冻结 90% precision 阈值。
11. 冻结共享编码器、scorer、校准、特征栈、evaluator、阈值策略、消融配置、种子与环境摘要，记录每个 artifact 的标识与哈希。
12. 在 `test` 锁定后进行独立盲法评估，报告主要指标、硬负例 FPR、覆盖、证据定位、群组误报、切片、cluster-bootstrap 区间与限制；不在 `test` 上调整任何参数，评估后按授权规则保留或清理数据与派生结果。

## 动手训练：从虚构代码对到线性打分器

这一节把前文的标注、特征和训练数学串成一个可执行脚本。共享编码器、分块规则、五个固定特征、标签定义和划分契约都不通过拟合改变；训练只从 `train` 样本估计五个权重和一个偏置。脚本只调用公开的 `homework_model` API，不校准、不评估、不写产物。

### 准备脚本

先把前文“手工定位字节区间与计算哈希”一节中的完整 Python 代码块放在脚本最前面：它已经定义了精确的 `S1` 与 `S2` 字符串。再把下面的 Python 代码块直接追加在同一个文件后面，不要重新定义 `S1`/`S2`。在仓库的 `model/` 目录执行 `uv sync --locked` 准备 `model/.venv`（按锁文件同步，运行时依赖为空，不新增包），把整个文件保存为例如 `/tmp/train_walkthrough.py`，仍在 `model/` 下执行 `uv run --locked python /tmp/train_walkthrough.py`。项目没有训练 CLI；不要为这个练习执行 `uv add` 或 `pip install`。

### 完整脚本

```python
from pathlib import Path

from homework_model import (
    FEATURE_NAMES,
    DatasetExample,
    Label,
    LinearTrainer,
    MediaType,
    Split,
    TrainingConfig,
    extract_pair_features,
    load_encoder,
)

# 第一项复用前文代码块中已经定义的 S1、S2；其余项使用短字面量。
PAIR_DATA = (
    (
        "ex-fic-s1s2", "sub-fic-s1", "sub-fic-s2", S1, S2,
        Label.COPYING_POSITIVE, Split.TRAIN, "grp-fic-1",
    ),
    (
        "ex-fic-s4s5", "sub-fic-s4", "sub-fic-s5",
        "def common(x):\n    return x + 1\n\ndef total(xs):\n    return sum(common(x) for x in xs)\n",
        "def common(x):\n    return x + 1\n\ndef count(xs):\n    return len(xs)\n",
        Label.SHARED_SOURCE_NEGATIVE, Split.TRAIN, "grp-fic-2",
    ),
    (
        "ex-fic-s6s7", "sub-fic-s6", "sub-fic-s7",
        "def parse(rows):\n    return [float(row) for row in rows if row.strip()]\n",
        "def parse(rows):\n    return [float(row) for row in rows if row.strip()]\n",
        Label.PERMITTED_COLLABORATION_NEGATIVE, Split.TRAIN, "grp-fic-3",
    ),
    (
        "ex-fic-s8s9", "sub-fic-s8", "sub-fic-s9",
        "def normalize(name):\n    return ' '.join(name.split())\n",
        "def rolling(xs, width):\n    return [sum(xs[i:i + width]) / width for i in range(len(xs) - width + 1)]\n",
        Label.UNRELATED_NEGATIVE, Split.TRAIN, "grp-fic-4",
    ),
)

TARGET_BY_LABEL = {
    Label.COPYING_POSITIVE: 1.0,
    Label.SHARED_SOURCE_NEGATIVE: 0.0,
    Label.PERMITTED_COLLABORATION_NEGATIVE: 0.0,
    Label.UNRELATED_NEGATIVE: 0.0,
}

EXAMPLES = []
TEXTS = {}
for eid, left_id, right_id, left, right, label, split, group in PAIR_DATA:
    EXAMPLES.append(
        DatasetExample(
            example_id=eid, left_id=left_id, right_id=right_id,
            label=label, split=split, source_group_id=group,
        )
    )
    TEXTS[eid] = (left, right)
    print(f"{eid}: {left_id} vs {right_id} label={label.value} "
          f"split={split.value} group={group} target={TARGET_BY_LABEL[label]:.1f}")

encoder = load_encoder(Path("artifacts/encoder.json"))
print("encoder:", encoder.artifact_id, encoder.artifact_sha256)

features_by_example = {}
for eid, (left, right) in TEXTS.items():
    features = extract_pair_features(
        encoder, left, right, media_type=MediaType.CODE
    )
    assert set(features) == set(FEATURE_NAMES)
    assert features["missingness_flag"] == 1.0
    assert features["robust_cohort_anomaly"] == 0.0
    features_by_example[eid] = features
    print(eid, {name: round(value, 4) for name, value in features.items()})

config = TrainingConfig(learning_rate=1.0, iterations=600, l2=0.001)
scorer = LinearTrainer(features_by_example, config=config).train(EXAMPLES)
print("scorer:", scorer.artifact_id, scorer.artifact_sha256)
for name, weight in zip(scorer.artifact.features, scorer.artifact.weights, strict=True):
    print(f"{name:24s} weight={weight:+.6f}")
print(f"bias={scorer.artifact.bias:+.6f}")

raw_score = scorer.score(features_by_example["ex-fic-s1s2"])
print(f"ex-fic-s1s2 raw_score={raw_score:+.6f}")

lr = extract_pair_features(encoder, S1, S2, media_type=MediaType.CODE)
rl = extract_pair_features(encoder, S2, S1, media_type=MediaType.CODE)
reordered = {name: lr[name] for name in reversed(FEATURE_NAMES)}
assert lr == rl
assert scorer.score(lr) == scorer.score(rl)
assert scorer.score(lr) == scorer.score(reordered)
reversed_scorer = LinearTrainer(features_by_example, config=config).train(list(reversed(EXAMPLES)))
assert scorer.artifact_sha256 == reversed_scorer.artifact_sha256
print("order symmetry: ok")

for ex in sorted(EXAMPLES, key=lambda item: item.example_id):
    score = scorer.score(features_by_example[ex.example_id])
    print(f"{ex.example_id} target={TARGET_BY_LABEL[ex.label]:.1f} raw_score={score:+.6f}")
```

### 输出解读与泛化边界

- `PAIR_DATA` 第一项复用前面代码块定义的精确 `S1`、`S2` 和 `ex-fic-s1s2` 六字段样本；其余三项只用短字面量表示共享来源负例、允许协作负例和无关负例。`TARGET_BY_LABEL` 只映射四个确定标签；`uncertain` 没有映射，真实数据中需在训练前排除，`LinearTrainer.train` 也会拒绝它和非 `train` 样本。`synthetic` 同样由上游排除。
- `load_encoder(Path("artifacts/encoder.json"))` 读取固定共享编码器；`extract_pair_features` 只接收左右文本和 `media_type`，不接收 ID、文件名、标签或 metadata。这里故意不传 `cohort_reference`：没有 peer 基线时，所有样本的 `missingness_flag` 都应为 `1.0`，`robust_cohort_anomaly` 的 `0.0` 只是不可用时的占位值，不能当作真实异常度。真实 cohort 需提供排除当前配对两侧提交后的至少 10 个独立 peer 相似度；本节没有编造这些输入。
- `LinearTrainer(...).train(EXAMPLES)` 实际执行全批逻辑回归（`learning_rate=1.0`、`iterations=600`、`l2=0.001`），返回内存中的 `LinearScorer`。打印的权重、偏置和 `raw_score` 是这 4 条虚构样本在当前输入下的真实结果，不是概率或校准结果；`round(..., 4)` 与 `:.6f` 只影响显示，内存中保留完整浮点精度。
- 后面的 `assert` 检查三种顺序契约：交换 S1/S2 后五特征与 raw score 相等；反转特征字典插入顺序后 raw score 相等；反转训练样本列表后 artifact 哈希相等。若断言失败，应先检查输入是否被改动或公开 API 的确定性契约是否被破坏。
- 最后的行表全是 `train` 样本的 in-sample 分数。这里没有独立 `calibration`/`test`、没有按 `source_group_id` 隔离、没有评估指标、阈值或风险带；4 条虚构样本上的排序不能说明泛化。泛化判断必须在独立、按组隔离且有人工裁决的真实数据上，通过校准与锁定评估得出。
- 训练只估计五个权重和一个偏置；共享编码器、分块、前文已定义的五个固定特征、标签和划分契约都不变。不要把这里的内存 `scorer` 或打印出的权重当作正式模型或写入 `artifacts/`；也不要拿本节结果替代正式评估。
