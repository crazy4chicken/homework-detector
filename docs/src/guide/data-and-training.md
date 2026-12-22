# 数据与训练：从一次人工标注到模型分数

这篇文档按两条实际工作路线展开：标注负责人怎样把一对原始提交判断成可复核的标注；训练负责人怎样用开发数据训练、校准并评估模型。读完后，你应该能说清楚每条标注字段对应哪份文件、怎样从原始字节创建证据 span，以及一条配对怎样经过共享编码器、特征、线性 scorer、Platt 校准和独立评估。

当前仓库能直接运行的是合成夹具和离线调试入口，没有真实学生作业、人工裁决或锁定测试集。下面出现的数字、路径和输出都来自仓库里的合成数据，只用于说明流程和做结构验证，不能当作真实模型效果。

## 先看全局：谁负责什么、实际会打开哪些文件

标注负责人从**一个完整作业范围**出发：拿到授权文件、作业政策、待审配对以及已有裁决/分组信息，逐对判断并写下证据和理由。训练负责人从标注后的开发数据出发：取训练和校准划分，构建特征、拟合 scorer、拟合校准器，并把冻结产物交给独立评估方。独立评估方保留 `test` 划分，只在冻结后评估，不把 test 标签或内容交给训练负责人。

实际文件大致是这些：

| 位置 | 里面是什么 | 谁需要 |
| --- | --- | --- |
| `datasets/raw/`、`datasets/private/` | 授权原始文件和私有标注工作区；被根 `.gitignore` 排除，只能留在本地受控环境 | 标注负责人、评估方 |
| `datasets/fixtures/m1-synthetic-v2/` | 已提交的合成示例 `syn2-ex-001`，含原始文本、历史 `exchange.json`、`companion_metadata.json`、`adjudications.json` 和 `content_manifest.json` | 想把流程走一遍的人 |
| `model/fixtures/development.json` | 模型调试用合成数据：提交文本、配对、划分、companion metadata、strata、evidence 和 `expected` 检查值 | 训练负责人 |
| `model/artifacts/` | 当前合成编码器、scorer、calibrator 和 manifest，是离线调试的冻结参照 | 训练负责人 |
| `model/src/homework_model/` | 固定编码器、特征提取、训练、校准、评估和调试命令的实现 | 想核对实际行为的人 |

正式手工标注交付时，数据会落在带版本的包目录里：`manifest.json` 声明包版本、`scope`、提交和原始文件路径（路径和 scope 在 manifest，不在 `content_manifest.json`）；原始 UTF-8 文件放在 manifest 指定的内容路径（通常 `content/<submission_id>/<file_id>`）；`exchange.json` 保存每条配对的 `example_id`、左右 ID、标签、划分和 `source_group_id`；`annotations.json` 保存人工裁决与 `supporting_spans`；`companion_metadata.json` 补充硬负类、合成标记、组件和分层信息；`content_manifest.json` 把每个 example/side/file 关联到整文件 SHA-256 和字节长度，不嵌入原文；`split_proof.json` 证明切分；`digests.json` 固定根文件与内容文件的摘要和整体包校验值。

## 路线一：标注负责人把一对提交变成可复核的记录

### 接手时先确认范围，再从文件开始看

接手一个作业时，先确认授权范围、作业/cohort、原始文件目录和适用的评分政策。原始文件是唯一的内容来源：以只读方式读取原始字节，不要用会改写换行或编码的编辑器重新保存。候选队列可以决定先看哪一对，但队列排序和模型分数都不能直接成为标签。

下面用仓库里实际提交的合成示例 `syn2-ex-001` 走一遍。这里的文件位置都在 `datasets/fixtures/m1-synthetic-v2/` 下：

1. `exchange.json` 中这一行是 `{"example_id":"syn2-ex-001","left_id":"syn2-sub-001","right_id":"syn2-sub-002","label":"copying_positive","split":"train","source_group_id":"syn2-group-001"}`。`exchange.json` 负责“是哪一对、当前标签和划分”。
2. `companion_metadata.json` 中记录为 `{"hard_negative_class":null,"synthetic":true,"adjudication_id":"syn2-adj-001"}`。它把样例指向 `syn2-adj-001`，并说明是合成数据；历史夹具缺少正式包要求的 `component_id`、`stratum`、`calibration_part` 和 provenance，所以它只能作为历史参考。
3. `adjudications.json` 中的 `syn2-adj-001` 记录给出裁决者 `synthetic-fixture-generator`、日期 `2026-12-21`、定义版本 `homework-ontology/1` 和生成器理由。这个历史夹具没有 annotation 级的 `label` 字段，标签在 exchange 行里。
4. 左侧文件是 `content/syn2-sub-001/syn2-file-001.txt`，长度 1162 字节，整文件 SHA-256 为 `0d2127f64e9c9f990290629b69a115c513f2065674be4acd9468af9f639c98d5`；右侧文件是 `content/syn2-sub-002/syn2-file-002.txt`，长度 1086 字节，整文件 SHA-256 为 `156b14ed0db56bbf4b6deeec8ba90b3f7883ca3bbd6e9f3fc2d38b78a4c1e648`。
5. 两份文件第 7 行都是同一段 280 个 ASCII 字符的关于 salt marsh 的正文，两侧对应的原始字节区间分别是 `[662, 942)` 和 `[572, 852)`；切片长度都是 280 字节，切片 SHA-256 都是 `e8ceaacec39477ce5becbbd004d188f25e91cc7835f71997105d0f441b11610d`。两侧整文件不同，但这一段逐字相同。

**怎样从相似段落走向判断。** 高相似度只是线索。你要逐段查重合内容是不是来自课程 starter、模板、公共库/样板、引用或许可材料、允许的小组协作、往年授权复用或生成器。**某一段重合有合法来源，只解释这一段，不能据此把整对判成负例**：还要复核其余重合有没有无法解释的实质复制；剩余内容仍有实质复制时才判 `copying_positive`，全部重合都能由合法/允许来源解释后才按来源判 `shared_source_negative` 或 `permitted_collaboration_negative`，并在确有对应混淆来源时填写准确的 `hard_negative_class`（`StarterFileOrTemplate`、`CommonLibraryOrBoilerplate`、`CitedOrLicensedMaterial`、`PermittedGroupWork`、`PriorYearAuthorizedReuse`、`GeneratedCode`）。如果没有值得标注的相关证据、重合与任务无关且没有相反证据，判 `unrelated_negative`；如果确实有需要确认的重合，但来源、许可或允许性查不清，或证据互相矛盾，判 `uncertain`。不要用“相似度不低”或单一来源解释来猜正例或负例。

`syn2-ex-001` 的共享内容是一整段连续性正文，不是 starter 骨架或模板占位；两侧文件在共享段落之外也不同。仓库中的生成器理由也明确说明它是合成开发样例，而不是人工裁决真实作业。它适合用来练习字段和字节定位；真实作业仍要按照政策和授权来源独立判断。

### 怎样把判断写进标注字段

在正式 annotation 记录中，你的判断对应这些字段：

- `adjudication_id`、`left_id`、`right_id`、`group_id`：标识这次裁决和涉及的提交；`group_id` 在无法确定时可以为 `null`。
- `label`：五个规范值之一是 `copying_positive`、`shared_source_negative`、`permitted_collaboration_negative`、`unrelated_negative`、`uncertain`。
- `hard_negative_class`：只有确知是模板、公共库、许可、允许协作、往年复用或生成内容时才填写上面六个准确字符串；`copying_positive` 和 `uncertain` 应为 `null`。
- `adjudicator`、`adjudicated_on`、`definition_version`、`rationale`：写谁裁决、裁决日期、采用的定义版本，以及具体比较了什么、为什么政策上落在该标签。`rationale` 应描述证据和解释，不要把整段原文、无关身份信息或模型分数粘进理由。
- `supporting_spans`：每侧至少一个标准 span，字段固定为 `side`、`file_id`、`content_sha256`、`start_byte`、`end_byte`。`content_sha256` 是整份原始文件的哈希；`start_byte` 是零基起点，`end_byte` 是开放终点，必须满足 `start_byte < end_byte`。span 不是行号，也不是字符数。

### 从行和字符列创建原始字节坐标

真实工作里你通常先看到“左边第 7 行从开头到结尾”或“右边某段文字”，并不知道 `start_byte`。做法是：先固定原始文件，再记录坐标的**行号和 Unicode scalar 列**，从原始字节算出区间，最后确认切片哈希和文件哈希。行号是 1-based；`column` 是该行正文的 0-based Unicode scalar 索引，不含行结束符；`start` 包含、`end` 不包含。CRLF 的两个字节仍计入原始字节偏移，若范围跨行并在下一行 `column = 0` 结束，前一行的完整换行会包含在区间中。重复文本不会自动选择第一次出现，必须写出目标出现的行和列；脚本会列出同一原始片段的全部字节偏移供你确认。

下面脚本只使用 Python 标准库，不读取历史 `adjudications.json`，也不需要预先知道字节偏移。它从 `Path.read_bytes()` 建立行、Unicode scalar 和原始字节的映射，核对文件长度和 SHA-256、严格 UTF-8、CRLF 边界，并输出标准 `supporting_spans`；不会把原文打印到终端或写入日志。当前 `CASES` 是 `syn2-ex-001` 的两侧：两文件第 7 行正文都是 280 个 ASCII 字符，所以第 7 行 `column` 0 到 280 分别得到 `[662, 942)` 和 `[572, 852)`。真实任务只需替换路径、`file_id`、期望哈希、长度、起止行列；输出可与 `content_manifest.json` 和已有裁决记录核对。

::: details 展开：可运行的原始字节坐标检查（`Path.read_bytes`，从仓库根目录执行）
```sh
cd model || exit 1
uv run --locked --no-sync python - <<'PY'
import hashlib, json, sys
from pathlib import Path

ROOT = Path.cwd().parent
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

确认选中内容时，在授权私有查看器中打开对应文件的同一行/列，或比较脚本输出的 `slice_sha256`；脚本故意不打印原文，所以不要把包含原文的搜索词放进命令行历史。遇到重复行或重复短语时，先把要标注的那一次出现的行号/列写进 `CASES`，再看 `repeats` 是否列出多个字节位置；遇到非 ASCII 文本时，`column` 按 Unicode scalar 计数（一个 emoji 或带重音字符算一个 scalar），`start_byte`/`end_byte` 才是 UTF-8 字节数。文件只要被重存、换行被改写或哈希变了，旧坐标和旧 span 就失效，必须重新读取原始字节并重新生成。

### 交付前把理由、异常和冲突写清楚

`uncertain` 也是一条完整裁决：保留可解析的 supporting spans、日期、裁决者和理由，说明还缺什么证据，后续才能复查；它不进入训练拟合或正负指标分母。冲突指同一个无序提交对（交换左右仍是同一对）或同一 `group_id` 出现不同标签；不要按分数选一个。人工复核后写入新的裁决记录，并在冲突解决记录里保留所有旧 `adjudication_id`、最终标签、解决人、日期、版本和理由；旧记录不原地修改。

交付给下游时，带上原始文件、对应的 exchange 行、annotation 记录、companion metadata、`manifest.json`、`content_manifest.json`、`split_proof.json` 和 `digests.json`，并确保原始文本没有进入公开仓库或日志。标注负责人可以交付一整批作业的标注，但不把 `test` 的标签、gold spans 或内容引用交给训练负责人；训练侧只需要开发子集。

## 交接：标注记录怎样进入训练

数据保管方按分组把同一作者、共享来源、近重复文本和同一来源模板放进同一个不可拆分的组，再按组划出 `train`、`calibration`、`test`。训练负责人拿到的是重新封存的 `development_subset` 独立包：只保留 `train` 和 `calibration` 的行及其对应 annotation/companion metadata、分层、校准分区和内容；`test` 的行、标签、gold spans、内容引用留在独立评估方。制作子集时必须排除只被 test 引用的提交/文件及其 metadata、标签和引用，重新生成新的 `package_id`/`package_version`、`manifest.json`、`content_manifest.json`、`split_proof.json` 和 `digests.json`，**不能只在 `exchange.json` 里过滤 test 行**。包内的 `annotations.json` 告诉你为什么这条是正例或负例，`exchange.json` 提供模型读取的配对字段，`content_manifest.json` 固定原文件字节和 SHA-256；训练侧用这些内容计算特征，而不是用文件名、提交时间、作者身份、队列排名或标签本身当特征。

当前模型的离线 CLI 还不接收 `development_subset`；下面的命令只用于 `model/fixtures/development.json` 的合成调试，不能当作正式训练入口。

## 路线二：训练负责人从原始成对文本走到模型

当前训练/调试数据是 `model/fixtures/development.json`。它包含合成 `submissions` 的文本和 `media_type`、`examples` 的 `train`/`calibration`/`test` 配对、`companion_metadata`、`strata`、`calibration_parts`、`evidence`，以及 `freeze`/`debug` 使用的 `expected` 检查值。`model/artifacts/` 是仓库当前冻结的合成产物；它不是真实数据训练出的最终模型。

### 先安全地跑通当前合成流程

从仓库根目录执行下面序列。它先把 fixture 复制到 `/tmp` 下的新临时目录，再把 `--fixture` 和 `--artifacts` 都指向副本，避免覆盖仓库里的默认文件；`mktemp` 失败或没有返回目录时会立即退出，不会继续复制或运行：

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

运行时 `model/.venv` 应按 `model/uv.lock` 准备好；已有环境时 `--locked --no-sync` 让命令离线运行且不自动改动环境。四条命令读取和写出的东西不同：

- `freeze` 读取临时 fixture，从其中的合成提交重新构建固定编码器，在 `train` 上训练线性 scorer，在 `calibration` 上拟合校准器；它会把新的 `expected` 写回临时 fixture，并把 `encoder.json`、`scorer.json`、`calibrator.json`、`manifest.json` 写到临时 artifacts 目录。把两个路径都显式传入时不会改仓库默认产物。注意：当前合成 `freeze` 会读取 `test` 来生成 fixture 的 `expected`，只是合成调试命令，不能作为正式冻结入口；正式冻结不能读取 `test`。
- `debug` 读取临时 fixture 和临时 artifacts，重新计算哈希、相似度、原始分数、校准和合成评估摘要，并与 fixture 的 `expected` 及错误用例比较；它不写文件。返回 JSON 里的 `ok` 表示检查是否通过，`checks` 是逐项结果，`evaluation_summary` 是合成测试摘要。
- `verify-handoff` 只读取冻结 artifacts 目录中的 manifest 和产物，并检查评估器版本、哈希、容差、`uv.lock` 与评估协议摘要；它不读 fixture。这样可以把“能运行”与“交给下游的冻结包未被改动”分开核对。
- `report` 读取 fixture，在内存中重建模型并评估合成 `test` 划分，写出或打印 `synthetic: true` 的调试报告；当前实现接受 `--artifacts` 参数，但 `run_report` 实际从 fixture 重建，不使用该目录。它不是独立评估报告，报告中的部分指标可能为 `null` 或 `unavailable`，`ablation_matrix_missing` 会列出尚未提供运行结果的消融族。

实际核对输出时，先看 `debug` 的 `ok` 是否为 true，再看 `evaluation_summary` 的 `coverage_status`、`evidence_status` 和 `ablation_matrix_missing`：它们说明这次合成运行覆盖了什么、还缺什么。`report` 外层带 `synthetic: true` 和 `scope`，里面才是 `report.metrics`、`report.calibration`、`report.evidence`、`report.coverage` 和 `report.ablations`；合成夹具里的 `null`/`unavailable` 表示输入不足或尚未提供，不是数值零。`verify-handoff` 通过只说明冻结包内部一致，不等于真实评估通过。

### 固定编码器和学到的 scorer

`freeze` 里的编码器是**固定**的共享编码器：它使用哈希 n-gram 把文本映射到 64 维向量，文本和代码都走同一条路径；归一化是 NFKC、casefold 和空白折叠，向量按 token/char n-gram 加权、sublinear tf 和 L2 归一化平均池化得到。编码器本身不靠这批训练数据学习权重，转换时不看左右身份，也不看文件名或排序。

随后 `LinearTrainer` 在 `train` 的合成样例上学习**线性 scorer** 的权重和偏置。特征提取调用 `extract_pair_features(encoder, left_text, right_text, ...)`，当前实现实际计算：

- `max_cosine`：左右所有 256-scalar 分块（overlap 64）之间最大的共享编码器余弦；
- `bilateral_min_coverage`：当前实现用分块余弦至少 0.5 的双侧覆盖比例取较小值；已批准的目标契约把这里定义为至少 5 个归一化非空白 scalar 的精确匹配覆盖；
- `max_char5_jaccard`：当前实现是整份归一化去空白文本的字符 5-gram Jaccard；目标契约取分块对之间的最大值；
- `robust_cohort_anomaly`：有至少 10 个互不重叠 peer 相似度时用中位数/MAD 计算异常度；`debug` 的配对特征提取没有传入 peer，因此当前调试数据里它是 `0` 且 `missingness_flag = 1`；
- `missingness_flag`：标记异常度等信号不可用，不把不可用值伪装成“低风险”。

原始配对文本、标签和证据 span 在这里分工不同：span 用来让人复核和后续评估定位；训练特征只从内容文本（以及声明的内容上下文）计算，提交 ID、作者、时间、文件名和标签不进入特征。`LinearScorer.score(features)` 把五个特征按名字排序后计算 `raw_score = bias + sum(weight * feature)`，返回原始浮点数，不直接返回概率；未知、缺失或非有限特征会报错，而不是静默补零。

仓库当前 `model/artifacts/scorer.json` 是旧特征定义上的合成 parity 产物，与已批准的 v1 特征契约不是同一版；真实数据训练前应按 v1 重新拟合并重建版本化 scorer，不要把合成权重直接当作真实模型。

### 从特征到损失、更新、校准和独立评估

训练目标可以用一个简化公式说明：`train` 中 `copying_positive` 记 `y = 1`，其余可训练负例记 `y = 0`，`uncertain` 不进入训练；校准和测试样例会被拒绝。训练前按 `example_id` 排序并确定性地初始化：权重为 0，偏置为平滑 base rate `(正例数 + 1) / (样例数 + 2)` 的 logit。每轮全批量计算所有训练样例的 `p = sigmoid(bias + sum(weight_i * feature_i))` 和误差 `p - y`，然后更新：

```text
bias   <- bias   - learning_rate * mean(p - y)
weight <- weight - learning_rate * (mean((p - y) * feature) + l2 * weight)
```

当前 `debug` 使用的训练配置是 `learning_rate = 2.0`、`iterations = 900`、`l2 = 0.001`；迭代结束后权重和偏置写入 `scorer.json`，之后打分只做确定的线性求和。这里的损失是平均 logistic loss 加 L2 正则，所以“训练”做的是调整每个特征对原始分数的贡献，而不是调整固定编码器。

校准器只看 `calibration` 划分，并由 `calibration_parts` 分成 `fit` 和 `check`：`fit` 上拟合 Platt 映射 `p = sigmoid(slope * raw_score + intercept)`，`check` 上计算 Brier、log loss、带分箱的 ECE 和区间覆盖率。每个支持分层和保护全局层都需要在 fit 与 check 两侧各达到足够的正例、负例和独立组（当前门槛是各 20 个正例、20 个负例、5 个独立组），且质量不差于常数 base-rate predictor；不满足就输出 `uncalibrated`，不伪造概率。当前实现按 `source_group_id` 数独立组，目标契约要求使用 `component_id`；当前合成夹具的校准支持不足，所以调试报告里不会有可用的数值校准概率。`copying_positive` 以外、被完全解释的共同来源或允许协作对走 `fully_explained`，不生成复制阳性概率。

最后的独立评估由不参与拟合、选模或调阈值的人执行：在冻结的 scorer、校准器、特征和阈值之后，只在保留的 `test` 上计算排序指标（如 average precision、recall@K、precision@capacity）、按类别难负例误报、校准结果、证据偏移/哈希、覆盖率、分组切片和消融比较。当前仓库的 `report` 会在内存中重新拟合模型，并从 `test` 的 gold labels 构造 `fully_explained_ids`，只是在合成 `test` 上检查输出结构和可重复性：默认 `coverage` 是 `exhaustive`，部分指标为 `null`，证据和消融状态可能是 `unavailable`/缺失；它不是独立评估入口，也不能作为正式评估结果。真实工作里，应该用正式包的 `development_subset` 训练和校准，冻结后再由独立评估方读取完整 `test` 完成评估；当前 CLI 不接收 `development_subset`，如果训练侧试图读取 test 内容、test 标签或据此调阈值，应当停止并回到交接边界。

把整套流程压缩成一句话：标注负责人用原始文件的字节区间和人工理由把“为什么这样判”固定下来；训练负责人只在开发数据上把内容变成特征、把特征变成可复核的原始分数和校准概率；独立评估方最后在未参与开发的 `test` 上看排序、证据、分组和覆盖。任何时候，只要忘记当前用的是哪个划分、哪份内容哈希或哪个标签来源，就回到上面两条路线对应的文件和字段重新核对。
