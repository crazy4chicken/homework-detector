# 数据与训练：从一次人工标注到模型分数

这篇文档按两条实际工作路线展开：标注负责人怎样把一对原始提交判断成可复核的标注；训练负责人怎样用 B 交付的 `development_subset` 包训练和校准模型。读完后，你应该能说清楚每条标注字段对应哪份文件、怎样从原始字节创建证据 span、B 的 canonical 包放在哪里、`train-development-package` 写出哪些文件，以及怎样核对单独的 `calibration_report.json`。

仓库里提交了合成演练夹具 `datasets/fixtures/m1-synthetic-v2/` 和模型调试夹具 `model/fixtures/development.json`，用于结构验证和演练；真实训练使用 B 通过 Rust 库生成并交付的 canonical `development_subset` 包。下面所有路径、字段和命令都按仓库当前代码书写。

## 先看全局：谁负责什么、实际会打开哪些文件

标注负责人从**一个完整作业范围**出发：拿到作业政策、待审配对以及已有裁决/分组信息，逐对判断并写下证据和理由。B 把标注结果组装成带版本的 canonical 包，并把只含 `train` 和 `calibration` 的 `development_subset` 包交给训练负责人。训练负责人读取这个包，构建特征、拟合 scorer、拟合校准器，并写出冻结产物。独立评估方保留 `test` 划分，只在冻结后评估，不把 test 标签或内容交给训练负责人。

实际文件和代码位置是这些：

| 位置 | 里面是什么 | 谁需要 |
| --- | --- | --- |
| `datasets/fixtures/m1-synthetic-v2/` | 已提交的合成演练夹具 `syn2-ex-001`，含 `exchange.json`、`companion_metadata.json`、`adjudications.json`、`content_manifest.json`、`strata.json` 和 `content/` 原始文本 | 走一遍路线一的标注练习 |
| `datasets/src/package.rs`、`datasets/src/reader.rs` | B 侧 canonical 包的 Rust 库：`build_full_package_files`、`write_package_files`、`decode_package_files`、`build_development_subset_files` | 生成和校验包的人 |
| `$PACKAGE`（B 交付的 `development_subset` 目录） | 真实训练输入：`manifest.json`、`annotations.json`、`companion_metadata.json`、`content_manifest.json`、`exchange.json`、`split_proof.json`、`digests.json`，以及 manifest 声明的原始文件路径 | 训练负责人 |
| `model/src/homework_model/development_package.py` | `load_development_subset`、`build_development_artifacts`：读取 `development_subset`、训练 scorer、拟合校准器并生成单独的 `calibration_report.json` | 训练负责人 |
| `model/src/homework_model/debug.py` | CLI 接线，包括 `train-development-package` 和合成调试命令 | 训练负责人 |
| `model/fixtures/development.json`、`model/artifacts/` | 模型调试用合成夹具和默认合成产物，只做离线结构验证 | 想复现调试流程的人与原理解读 |
| `model/src/homework_model/` | 固定编码器、五特征提取、训练、校准、评估和包读取实现 | 想核对实际行为的人 |

B 侧生成真实包依靠 **Rust 库调用**，不是某个 CLI：先由 `datasets/src/package.rs` 的 `build_full_package_files` 生成完整包文件映射，再用 `write_package_files(root, &files)` 写入一个新目录；只含开发数据时由 `datasets/src/reader.rs` 的 `build_development_subset_files(&full_files, package_id, package_version)` 从完整包生成子集文件，再写入另一个目录。仓库里的 `cargo run --manifest-path datasets/Cargo.toml --bin generate-m1-fixture-v2 -- --write` 只重建合成夹具 `m1-synthetic-v2`，不生成真实训练包。A 侧读取和训练用 Python：CLI 命令是 `train-development-package`，库调用是 `load_development_subset` 和 `build_development_artifacts`。

正式包目录根下有七个固定产物：`manifest.json` 声明包版本、`package_kind`、`scope`、提交和原始文件路径（路径和 scope 在 manifest，不在 `content_manifest.json`）；`exchange.json` 保存每条配对的六字段 `example_id`、`left_id`、`right_id`、`label`、`split`、`source_group_id`；`annotations.json` 保存人工裁决与 `supporting_spans`；`companion_metadata.json` 补充硬负类、合成标记、组件、分层和校准分区；`content_manifest.json` 把每个 example/side/file 关联到整文件 SHA-256 和字节长度，不嵌入原文；`split_proof.json` 记录切分证明；`digests.json` 固定根文件和内容文件的摘要以及整体包校验值。原始 UTF-8 文件放在 manifest 为每个 `file_id` 声明的 `path` 下（常见形式是 `content/<submission_id>/<file_id>`）。模型侧的 `PilotPackageResolver` 按这个 trimmed 契约校验 `scope`、路径、摘要和 UTF-8，不需要旧式 `grants`/`expiry` 字段；`smoke --package` 也不接收 `--grants`。`smoke` 会遍历并解析 manifest 中声明的所有文件，因此只能指向不含 test 的开发包或单独样例包，不要对包含 held-out/test 文件的完整包运行。

## 路线一：标注负责人把一对提交变成可复核的记录

### 接手时先确认范围，再从文件开始看

接手一个作业时，先确认作业/cohort、原始文件目录和适用的评分政策。原始文件是唯一的内容来源：以只读方式读取原始字节，不要用会改写换行或编码的编辑器重新保存。候选队列可以决定先看哪一对，但队列排序和模型分数都不能直接成为标签。

下面用仓库里实际提交的合成示例 `syn2-ex-001` 走一遍。这里的文件位置都在 `datasets/fixtures/m1-synthetic-v2/` 下：

1. `exchange.json` 中这一行是 `{"example_id":"syn2-ex-001","left_id":"syn2-sub-001","right_id":"syn2-sub-002","label":"copying_positive","split":"train","source_group_id":"syn2-group-001"}`。`exchange.json` 负责“是哪一对、当前标签和划分”。
2. `companion_metadata.json` 中记录为 `{"hard_negative_class":null,"synthetic":true,"adjudication_id":"syn2-adj-001"}`。它把样例指向 `syn2-adj-001`，并说明是合成数据；历史夹具缺少正式包要求的 `component_id`、`stratum`、`calibration_part` 和 provenance，所以它只能作为历史参考。
3. `adjudications.json` 中的 `syn2-adj-001` 记录给出裁决者 `synthetic-fixture-generator`、日期 `2026-12-21`、定义版本 `homework-ontology/1` 和生成器理由。这个历史夹具没有 annotation 级的 `label` 字段，标签在 exchange 行里。
4. 左侧文件是 `content/syn2-sub-001/syn2-file-001.txt`，长度 1162 字节，整文件 SHA-256 为 `0d2127f64e9c9f990290629b69a115c513f2065674be4acd9468af9f639c98d5`；右侧文件是 `content/syn2-sub-002/syn2-file-002.txt`，长度 1086 字节，整文件 SHA-256 为 `156b14ed0db56bbf4b6deeec8ba90b3f7883ca3bbd6e9f3fc2d38b78a4c1e648`。
5. 两份文件第 7 行都是同一段 280 个 ASCII 字符的关于 salt marsh 的正文，两侧对应的原始字节区间分别是 `[662, 942)` 和 `[572, 852)`；切片长度都是 280 字节，切片 SHA-256 都是 `e8ceaacec39477ce5becbbd004d188f25e91cc7835f71997105d0f441b11610d`。两侧整文件不同，但这一段逐字相同。

**怎样从相似段落走向判断。** 高相似度只是线索。你要逐段查重合内容是不是来自课程 starter、模板、公共库/样板、引用或许可材料、允许的小组协作、往年授权复用或生成器。**某一段重合有合法来源，只解释这一段，不能据此把整对判成负例**：还要复核其余重合有没有无法解释的实质复制；剩余内容仍有实质复制时才判 `copying_positive`，全部重合都能由合法/允许来源解释后才按来源判 `shared_source_negative` 或 `permitted_collaboration_negative`，并在确有对应混淆来源时填写准确的 `hard_negative_class`（`StarterFileOrTemplate`、`CommonLibraryOrBoilerplate`、`CitedOrLicensedMaterial`、`PermittedGroupWork`、`PriorYearAuthorizedReuse`、`GeneratedCode`）。如果没有值得标注的相关证据、重合与任务无关且没有相反证据，判 `unrelated_negative`；如果确实有需要确认的重合，但来源、许可或允许性查不清，或证据互相矛盾，判 `uncertain`。不要用“相似度不低”或单一来源解释来猜正例或负例。

`syn2-ex-001` 的共享内容是一整段连续性正文，不是 starter 骨架或模板占位；两侧文件在共享段落之外也不同。仓库中的生成器理由也明确说明它是合成开发样例，而不是人工裁决真实作业。它适合用来练习字段和字节定位；真实作业仍要按照政策和来源独立判断。

### 怎样把判断写进标注字段

在正式 annotation 记录中，你的判断对应这些字段：

- `adjudication_id`、`left_id`、`right_id`、`group_id`：标识这次裁决和涉及的提交；`group_id` 在无法确定时可以为 `null`。
- `label`：五个规范值之一是 `copying_positive`、`shared_source_negative`、`permitted_collaboration_negative`、`unrelated_negative`、`uncertain`。
- `hard_negative_class`：只有确知是模板、公共库、许可、允许协作、往年复用或生成内容时才填写上面六个准确字符串；`copying_positive` 和 `uncertain` 应为 `null`。
- `adjudicator`、`adjudicated_on`、`definition_version`、`rationale`：写谁裁决、裁决日期、采用的定义版本，以及具体比较了什么、为什么政策上落在该标签。`rationale` 应描述证据和解释，不要把整段原文或模型分数粘进理由。
- `supporting_spans`：每侧至少一个标准 span，字段固定为 `side`、`file_id`、`content_sha256`、`start_byte`、`end_byte`。`content_sha256` 是整份原始文件的哈希；`start_byte` 是零基起点，`end_byte` 是开放终点，必须满足 `start_byte < end_byte`。span 不是行号，也不是字符数。

### 从行和字符列创建原始字节坐标

真实工作里你通常先看到“左边第 7 行从开头到结尾”或“右边某段文字”，并不知道 `start_byte`。做法是：先固定原始文件，再记录坐标的**行号和 Unicode scalar 列**，从原始字节算出区间，最后确认切片哈希和文件哈希。行号是 1-based；`column` 是该行正文的 0-based Unicode scalar 索引，不含行结束符；`start` 包含、`end` 不包含。CRLF 的两个字节仍计入原始字节偏移，若范围跨行并在下一行 `column = 0` 结束，前一行的完整换行会包含在区间中。重复文本不会自动选择第一次出现，必须写出目标出现的行和列；脚本会列出同一原始片段的全部字节偏移供你确认。

下面脚本只使用 Python 标准库，不读取历史 `adjudications.json`，也不需要预先知道字节偏移。它从 `Path.read_bytes()` 建立行、Unicode scalar 和原始字节的映射，核对文件长度和 SHA-256、严格 UTF-8、CRLF 边界，并输出标准 `supporting_spans`；诊断写到 stderr，JSON 写到 stdout。当前 `CASES` 是 `syn2-ex-001` 的两侧：两文件第 7 行正文都是 280 个 ASCII 字符，所以第 7 行 `column` 0 到 280 分别得到 `[662, 942)` 和 `[572, 852)`。真实任务只需替换路径、`file_id`、期望哈希、长度、起止行列；输出可与 `content_manifest.json` 和已有裁决记录核对。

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

确认选中内容时，在查看器打开对应文件的同一行/列，或比较脚本输出的 `slice_sha256`。遇到重复行或重复短语时，先把要标注的那一次出现的行号/列写进 `CASES`，再看 `repeats` 是否列出多个字节位置；遇到非 ASCII 文本时，`column` 按 Unicode scalar 计数（多代码点 emoji 序列和分解形式的重音字符会占多个 scalar，不能按 grapheme cluster 当作一个），`start_byte`/`end_byte` 才是 UTF-8 字节数。文件只要被重存、换行被改写或哈希变了，旧坐标和旧 span 就失效，必须重新读取原始字节并重新生成。

### 交付前把理由、异常和冲突写清楚

`uncertain` 也是一条完整裁决：保留可解析的 supporting spans、日期、裁决者和理由，说明还缺什么证据，后续才能复查；它不进入训练拟合或正负指标分母。冲突指同一个无序提交对（交换左右仍是同一对）或同一 `group_id` 出现不同标签；不要按分数选一个。人工复核后写入新的裁决记录，并在冲突解决记录里保留所有旧 `adjudication_id`、最终标签、解决人、日期、版本和理由；旧记录不原地修改。导出 `development_subset` 时还必须保留完整的冲突历史：如果某条 resolution 的 `prior_adjudication_ids` 指向的旧裁决只关联 test 或没有被保留的 train/calibration 行引用，子集构建会丢掉该旧裁决却保留 resolution，校验会报 `unknown_prior_adjudication`。这是显式的完整性错误：修复方式是保留 resolution 所需的全部历史裁决并重算摘要，停止导出并修复来源；绝不能删除 resolution、清空 prior ID，或把 test 裁决/行加回子集来强行通过。

交付给 B 组装包时，带上原始文件、对应的 exchange 行、annotation 记录、companion metadata，以及包的根产物；标注负责人可以交付一整批作业的标注并生成完整包，但交给训练负责人的是 `development_subset`，不包含 `test` 的标签、gold spans 或内容引用。

## 交接：标注记录怎样进入训练

B 按分组把同一作者、共享来源、近重复文本和同一来源模板放进同一个不可拆分的组，再按组划出 `train`、`calibration`、`test`。完整包先由 `build_full_package_files` 生成文件映射，再用 `write_package_files` 写出；开发子集由 `build_development_subset_files(&full_files, package_id, package_version)` 生成，再用 `write_package_files` 写到另一个新目录：

- 只保留 `exchange.json` 中 `split` 为 `train` 或 `calibration` 的行；
- 只保留这些行引用的 `companion_metadata.json` 记录、对应的 `annotations.json` 裁决、`content_manifest.json` 条目、manifest 中的提交/文件，以及原始内容文件；
- `split_proof.json` 删除所有 `test` key（`counts_by_split`、组计数、样本计数、`unit_assignments`、硬负类计数等），保留 `train`/`calibration` 的计数和校准 `fit`/`check` 组件 ID，并写入原完整包的 `source_package_sha256` 与 `source_split_proof_sha256`；
- `manifest.json` 变成新的 `package_id`/`package_version`，`package_kind` 为 `"development_subset"`；所有根产物和内容文件重新计算摘要到 `digests.json`。

**不能只在 `exchange.json` 里过滤 test 行。** 只被 test 引用的提交、文件、metadata、标签和引用都必须从整个包中移除；否则 `digests.json`、`split_proof.json` 和内容清单会互相矛盾，或者把测试信息留在开发包里。模型侧 `load_development_subset` 也会再次检查：`manifest.json` 的 `package_kind` 必须是 `development_subset`，`exchange.json` 中任一行的 `split` 不是 `train`/`calibration` 就报 `test_split_not_allowed` 或 `split_lock_violation`，`split_proof.json` 中出现 `test` key 就报 `test_split_not_allowed`，校准 `fit`/`check` 的 `component_id` 若有交叉或与 `split_proof.json` 的组件 ID、计数不一致就报 `calibration_partition_crossing` 或 `calibration_partition_mismatch`。

`development_subset` 的 `companion_metadata.json` 必须为每个 example 提供完整字段：`hard_negative_class`（六个硬负类字符串或 `null`）、`synthetic`（布尔值）、`adjudication_id`（非空字符串）、`component_id`（非空字符串）、`stratum` 和 `calibration_part`。`stratum` 固定包含 `modality`、`language`、`length_regime`、`cohort_size_regime`、`group_size_regime`、`assignment_family` 六个键，值可以是字符串或 `null`；`calibration_part` 对 `calibration` 行必须是 `fit` 或 `check`，对 `train` 行必须是 `null`。训练侧在报告里把 `length_regime`、`cohort_size_regime`、`group_size_regime` 记为 `length`、`cohort_size`、`group_size`，所以报告里的分层键形如 `modality=text`、`length=medium`。

模型读取 `exchange.json` 的标签和划分、`companion_metadata.json` 的组件/分层/校准分区，以及 `content_manifest.json` 和 manifest 指向的原始 UTF-8 内容；`annotations.json` 是包必需的根产物并由 `digests.json` 校验，但 `train-development-package` 不从它取训练标签。训练特征只从内容文本计算，提交 ID、作者、时间、文件名、队列排名和标签本身不进入特征。

## 路线二：训练负责人从 B 的 `development_subset` 包训练和校准

### 先设包路径，运行正式训练/校准并核对输出

把 `PACKAGE` 设为 B 交付的 `development_subset` 包目录的**绝对路径**（路径由 B 给出；目录下应有 `manifest.json`）。输出放到新的 `/tmp` 目录，避免覆盖仓库里的 `model/artifacts/`。下面这一整段从仓库根目录执行，依次运行正式入口、`verify-handoff`，再解析 `manifest.json`、核对四个 payload 条目的哈希与绑定，并加载单独的 `calibration_report.json`：

```sh
: "${PACKAGE:?PACKAGE must be set to the absolute path of the B-provided development_subset package}"
case "$PACKAGE" in
  /*) ;;
  *) printf '%s\n' "PACKAGE must be an absolute path" >&2; exit 1 ;;
esac
if [ ! -f "$PACKAGE/manifest.json" ]; then
  printf '%s\n' "missing $PACKAGE/manifest.json" >&2
  exit 1
fi
OUT="$(mktemp -d /tmp/homework-model-development.XXXXXX)" || exit 1
if [ -z "$OUT" ] || [ ! -d "$OUT" ]; then
  printf '%s\n' "mktemp failed; refusing to run" >&2
  exit 1
fi

(
  set -eu
  cd model || exit 1
  uv run --locked --no-sync python -m homework_model train-development-package \
    --package "$PACKAGE" \
    --artifacts "$OUT/artifacts"

  uv run --locked --no-sync python -m homework_model verify-handoff \
    --artifacts "$OUT/artifacts"

  uv run --locked --no-sync python - "$OUT/artifacts" <<'PY'
import hashlib, json, sys
from pathlib import Path
from homework_model import load_verified_calibration

root = Path(sys.argv[1]).resolve()
manifest = json.loads((root / "manifest.json").read_text(encoding="utf-8"))
if manifest.get("schema") != "homework-model.artifact-manifest/1":
    raise SystemExit("unexpected manifest schema")
if "train/calibration only" not in str(manifest.get("scope", "")):
    raise SystemExit("unexpected artifact scope")
artifacts = manifest["artifacts"]
for name in ("encoder", "scorer", "calibrator", "calibration_report"):
    entry = artifacts[name]
    raw = (root / entry["file"]).read_bytes()
    if hashlib.sha256(raw).hexdigest() != entry["sha256"]:
        raise SystemExit(f"{name} file hash does not match manifest")
    if name != "calibration_report":
        if json.loads(raw.decode("utf-8")).get("artifact_id") != entry["artifact_id"]:
            raise SystemExit(f"{name} artifact_id does not match manifest")

report_entry = artifacts["calibration_report"]
calibrator_entry = artifacts["calibrator"]
if report_entry.get("schema") != "homework-model.calibration-report/1":
    raise SystemExit("unexpected calibration report schema")
if report_entry.get("artifact_id") != calibrator_entry["artifact_id"]:
    raise SystemExit("calibration report artifact_id does not match calibrator")
if report_entry.get("artifact_sha256") != calibrator_entry["sha256"]:
    raise SystemExit("calibration report artifact_sha256 does not match calibrator file")
report = json.loads((root / report_entry["file"]).read_text(encoding="utf-8"))
if report.get("schema") != report_entry["schema"]:
    raise SystemExit("calibration report schema mismatch")
if (
    report.get("artifact_id") != calibrator_entry["artifact_id"]
    or report.get("artifact_sha256") != calibrator_entry["sha256"]
):
    raise SystemExit("calibration report binding mismatch")

verified = load_verified_calibration(
    root / calibrator_entry["file"],
    expected_artifact_sha256=calibrator_entry["sha256"],
    report_path=root / report_entry["file"],
    expected_report_sha256=report_entry["sha256"],
    scorer_path=root / artifacts["scorer"]["file"],
    expected_scorer_sha256=artifacts["scorer"]["sha256"],
)
if verified.scorer_status != "verified":
    raise SystemExit("scorer binding is not verified")
if verified.report is None:
    raise SystemExit("calibration report was not loaded")

summary = {
    "ok": True,
    "package_id": manifest["fixture_id"],
    "scope": manifest["scope"],
    "output_files": sorted(entry["file"] for entry in artifacts.values()),
    "quality_status": verified.quality_status,
    "scorer_status": verified.scorer_status,
    "threshold_status": verified.threshold_status,
    "target": verified.report.target,
    "threshold": verified.report.threshold.to_dict(),
    "interval_coverage": verified.report.quality.interval_coverage,
    "supported_strata": list(verified.report.supported_strata),
    "unsupported_strata": list(verified.report.unsupported_strata),
    "global_support": verified.report.support["global"].to_dict(),
    "applicability_domain": {
        key: list(value) for key, value in verified.report.applicability_domain.items()
    },
    "excluded": dict(verified.report.excluded),
}
print(json.dumps(summary, ensure_ascii=False, indent=2, sort_keys=True))
PY
) || exit 1
```

运行时 `model/.venv` 应按 `model/uv.lock` 准备好；已有环境时 `--locked --no-sync` 让命令离线运行且不自动改动环境。`train-development-package` 只读 `$PACKAGE`，输出目录是 `$OUT/artifacts`，共写出 `manifest.json` 和四个 payload 文件：`encoder.json`、`scorer.json`、`calibrator.json`、`calibration_report.json`。CLI 在 stdout 返回 JSON，包含 `ok`、`package_id`、`artifacts_dir`、`scorer_artifact_id`、`calibrator_artifact_id`、`calibration_quality_status`、`supported_strata` 和 `unsupported_strata`；如果包不是 `development_subset`、包含 test 行/键、缺少 `component_id` 或校准 fit/check 分区不一致，会以非零退出并把错误码放在 `error.code`。

`manifest.json` 记录四个产物条目的 `file`、`artifact_id` 和 `sha256`：`encoder`、`scorer`、`calibrator` 以及单独的 `calibration_report`。其中 `calibration_report` 条目还记录 `schema: "homework-model.calibration-report/1"`，它的 `artifact_id` 和 `artifact_sha256` 指向对应的 `calibrator.json`（即报告绑定的校准产物），而它自己的 `sha256` 是 `calibration_report.json` 文件字节的哈希。`calibrator.json` 保存 Platt 参数、支持记录和适用分数范围；`calibration_report.json` 保存目标、质量指标、分层支持、阈值和覆盖率，两者分开存放。

`verify-handoff` 复用同一个 `homework-model.artifact-manifest/1` 清单格式，因此也能读取开发包训练写出的目录，检查 manifest、`encoder.json`、`scorer.json`、`calibrator.json`、评估器版本、容差、`uv.lock` 和评估协议摘要；它不读取 `calibration_report.json`，也不校验开发包特有的 `scope` 语义或报告内容。因此上面的核对段除了调用 `verify-handoff`，还会解析 `manifest.json` 并逐个计算 `manifest["artifacts"]` 中四个 payload 文件（`encoder.json`、`scorer.json`、`calibrator.json`、`calibration_report.json`）的 SHA-256 与对应条目比对；`manifest.json` 自身不是其中的条目，也没有自哈希。随后检查 scope 字符串和 `calibration_report.json` 的 `schema`、`artifact_id`、`artifact_sha256`，再用 `load_verified_calibration` 验证报告与校准器、scorer 的绑定；脚本输出的 `output_files` 也只列四个 payload，不列 `manifest.json`。`verify-handoff` 通过只说明清单与三个模型产物内部一致；整段通过也仅表示文件/绑定一致，不保证存在可用校准或阈值（`quality_status`、`threshold_status` 可为 `unavailable`），也不等于真实评估通过或 `calibration_report.json` 已由 `verify-handoff` 校验。

如果从 Python 调用同一流程而不是走 CLI：`load_development_subset(package_dir)` 读取并校验包，`build_development_artifacts(package_dir)` 训练/校准并返回带 `manifest` 和 `file_bytes` 的对象，再用 `homework_model.debug.write_artifacts(built, out_dir)` 写盘。B 的 Rust 库调用（`datasets/`）负责生成/校验输入包，不调用 Python CLI；Core 的可选 PyO3 适配器会在 Rust 进程中加载 Python encoder/scorer 对象。但当前 `ScoringArtifact`（包括 `train-development-package` 和合成 `freeze` 写出的 `scorer.json`）只包含 `features`、`weights`、`bias` 等字段，没有声明 `feature_schema_version` 和 `missingness_rule`；Core 的 v1 scorer 检查要求这两个字段，因此当前这些 `scorer.json` 不会被 Core 判为 v1-compatible scorer，不能声称 Rust/Core 已接受该 scorer 作为 v1 模型。

### 怎样读 `calibration_report.json`：目标可用性与覆盖

- **目标阈值可用性**看 `threshold.status`。默认目标精确率是 `target_precision: 0.90`，只在 `calibration` 的 `check` 分区上拟合，不会用 `test`。当 `status` 为 `"available"` 时，报告给出 `raw_score_threshold`、`achieved_check_precision`、`check_positive_recall`、`check_pairs_at_or_above`、`check_positives_at_or_above`，`reason` 为 `null`；当 `status` 为 `"unavailable"` 时，这些指标为 `null` 或 `0`，并给出 `reason`（例如 `calibration_quality_unavailable`、`insufficient_check_support`、`target_precision_unavailable_on_calibration`）。`load_verified_calibration` 的 `threshold_status` 只有在 `quality_status` 为 `"verified"` 且阈值 `status` 为 `"available"` 时才是 `"verified"`；否则为 `"unavailable"`，并且不会给出可用的冻结阈值。
- **校准质量与区间覆盖**看 `quality` 和 `stratum_quality`。两者都包含 `status`（`"ok"` 或 `"insufficient_data"`）、`n_held_out`、`brier`、`log_loss`、`ece`、`interval_coverage`、`reliability_bins`（10 个分箱及每箱计数）和常数 base-rate predictor 的 Brier/log loss。`interval_coverage` 是 `check` 分区上的预测区间经验覆盖率；`status` 为 `"insufficient_data"` 时相关数值为 `null`，不是零。质量规则要求 Brier 和 log loss 不比 base-rate predictor 差，且分箱计数完整；不通过时该分层不输出数值概率。
- **支持覆盖**看 `support`、`supported_strata` 和 `unsupported_strata`。`support` 至少包含 `global`，以及每个 `name=value` 分层（名称按 `modality`、`language`、`length`、`cohort_size`、`group_size`、`assignment_family`）。每条记录有 `fit_positives`、`fit_negatives`、`fit_groups`、`check_positives`、`check_negatives`、`check_groups`、`supported` 和 `reason`。每个支持分层（含 `global`）必须在 `fit` 和 `check` 两侧各至少有 20 个正例、20 个负例和 5 个按 `component_id` 计的独立组，并满足质量规则，否则 `supported` 为 `false`，该分层只输出 `uncalibrated`。`unsupported_strata` 列出这些没有数值校准的分层；`applicability_domain` 给出每个支持分层在 `fit` 分区上的原始分数范围。
- **排除与适用范围**看 `excluded` 和 `applicability_domain`。`excluded` 是校准样例排除计数；`train-development-package` 调用 `fit_calibrator` 时没有传入 `synthetic` 或 `not_evaluated` 映射，所以 CLI 路径只把 `uncertain` 计入 `excluded["uncertain"]`，`synthetic` 与 `not_evaluated` 保持 0（不能据此认为过滤已验证）；`applicability_domain` 由 `fit` 分区的原始分数最小值/最大值组成。原始分数落在范围外、分层不支持或质量规则失败时，`Calibrator.calibrate` 返回 `uncalibrated` 且 `probability` 为 `None`；`shared_source_negative` 和 `permitted_collaboration_negative` 等完全解释对走 `fully_explained`，不生成复制阳性概率。`quality_status` 只有在 scorer 绑定验证通过、全局质量规则通过且 `global` 分层支持时才为 `"verified"`，否则为 `"unavailable"`。

训练入口只接受 `train` 和 `calibration`：`LinearTrainer` 拒绝 `calibration`、`test` 和 `uncertain` 训练样例；校准器拒绝非 `calibration` 样例，跳过 `uncertain` 并拒绝跨越 `fit`/`check` 的组件。因此训练负责人拿到的开发包不包含 test 内容、test 标签或 test gold spans；如果包或命令报告 test 相关错误，应停止并回到 B 的数据交接，不要绕过检查。正式锁定 test 独立评估目前仍待完成：按计划它由 B 在冻结后使用完整包的 `test` 执行，训练侧不读取 test，也不在 test 上调阈值或选模型；但当前 Core 的 evaluation adapter 会拒绝 `Split::Test` 或含 test 行的 bundle（错误码 `evaluation_test_split_rejected`），所以现在不能把任何本地流程当作正式 test 评估结果。

### 固定编码器、特征和 scorer

`train-development-package` 里的编码器是**固定**的共享编码器：它由代码内的 `HashingEncoder` 配置构建（64 维，token 1–2-gram、char 3–5-gram，`hash_person="hm-shared-v1"`），文本、代码和混合内容走同一路径；归一化是 NFKC、完整 casefold 和 Unicode 空白折叠/裁剪，向量按 token/char n-gram 加权、sublinear tf 和 L2 归一化平均池化得到。编码器本身不靠这批训练数据学习权重，转换时不看左右身份、文件名或排序。

随后 `LinearTrainer` 只在 `train` 样例上学习**线性 scorer** 的权重和偏置。特征提取调用 `extract_pair_features(encoder, left_text, right_text, ...)`，当前实现计算：

- `max_cosine`：左右所有 256-scalar 分块（overlap 64）之间最大的共享编码器余弦；
- `bilateral_min_coverage`：至少 5 个归一化非空白 scalar 的精确匹配运行在两侧去重覆盖的比例，取较小值；
- `max_char5_jaccard`：所有分块对之间归一化去空白字符 5-gram 集合 Jaccard 的最大值；
- `robust_cohort_anomaly`：有至少 10 个互不重叠 peer 相似度时用中位数/MAD 计算异常度；开发包训练路径没有传入 peer 参考，所以当前是 `0` 且 `missingness_flag = 1`；
- `missingness_flag`：标记异常度等信号不可用，不把不可用值伪装成“低风险”。

原始配对文本、标签和证据 span 在这里分工不同：span 用来让人复核和后续评估定位；训练特征只从内容文本计算，提交 ID、作者、时间、文件名和标签不进入特征。`LinearScorer.score(features)` 把五个特征按名字排序后计算 `raw_score = bias + sum(weight * feature)`，返回原始浮点数，不直接返回概率；未知、缺失或非有限特征会报错，而不是静默补零。

训练目标用简化公式说明：`train` 中 `copying_positive` 记 `y = 1`，其余可训练负例记 `y = 0`，`uncertain` 不进入训练。训练前按 `example_id` 排序并确定性地初始化：权重为 0，偏置为平滑 base rate `(正例数 + 1) / (样例数 + 2)` 的 logit。每轮全批量计算所有训练样例的 `p = sigmoid(bias + sum(weight_i * feature_i))` 和误差 `p - y`，然后更新：

```text
bias   <- bias   - learning_rate * mean(p - y)
weight <- weight - learning_rate * (mean((p - y) * feature) + l2 * weight)
```

`train-development-package` 使用当前训练配置 `learning_rate = 2.0`、`iterations = 900`、`l2 = 0.001`；迭代结束后权重和偏置写入 `scorer.json`，之后打分只做确定的线性求和。这里的损失是平均 logistic loss 加 L2 正则，所以“训练”做的是调整每个特征对原始分数的贡献，而不是调整固定编码器。仓库当前 `model/artifacts/` 是合成 parity 参照；真实数据训练出的 scorer、calibrator 和报告应来自对 B `development_subset` 包运行上述命令的结果，不要把仓库默认合成权重当作真实模型。当前 `ScoringArtifact.to_dict()` 不写出 `feature_schema_version` 和 `missingness_rule`，所以无论合成 `model/artifacts/scorer.json` 还是 `train-development-package` 新写出的 `scorer.json`，按当前代码都不会通过 Core 的 v1-compatible scorer 检查；只能说它是 Python 侧训练/校准产物和报告绑定对象，不能宣称它已被 Rust/Core 接受为 v1 scorer。

校准器只看 `calibration` 划分，并由 `calibration_part` 分成互不交叉的 `fit` 和 `check`：`fit` 上拟合 Platt 映射 `p = sigmoid(slope * raw_score + intercept)`，`check` 上计算 Brier、log loss、带分箱的 ECE、区间覆盖率和目标精确率阈值。独立组按 `companion_metadata.json` 的 `component_id` 计数；`fit` 和 `check` 的组件集合必须不相交，且与 `split_proof.json` 中的组件 ID 和计数一致。

### 独立评估与合成调试（次要）

最后的独立评估由不参与拟合、选模或调阈值的人执行：在冻结的 scorer、校准器、特征和阈值之后，只在保留的 `test` 上计算排序指标（如 average precision、recall@K、precision@capacity）、按类别难负例误报、校准结果、证据偏移/哈希、覆盖率、分组切片和消融比较。训练负责人只交付冻结产物和 `calibration_report.json`，不读取 test。当前 Core 的 evaluation adapter 仍拒绝 `Split::Test` 或含 test 行的 bundle（`evaluation_test_split_rejected`），因此正式锁定 test 独立评估目前待完成。仓库里的 `model/fixtures/development.json` 和 `report` 只是合成调试入口：`freeze` 会读取合成 test 来生成 fixture 的 `expected`，`report` 的合成报告也不是独立评估结果，不能当作真实模型效果。

下面的合成流程是次要练习，用于在没有 B 真实包时检查模型代码和离线命令行；它把 fixture 复制到 `/tmp` 下的新临时目录，再把 `--fixture` 和 `--artifacts` 都指向副本，避免覆盖仓库里的默认文件：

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

四条命令读取和写出的东西不同：

- `freeze` 读取临时 fixture，从其中的合成提交重新构建固定编码器，在 `train` 上训练线性 scorer，在 `calibration` 上拟合校准器；它会把新的 `expected` 写回临时 fixture，并把 `encoder.json`、`scorer.json`、`calibrator.json`、`manifest.json` 写到临时 artifacts 目录。把两个路径都显式传入时不会改仓库默认产物。注意：当前合成 `freeze` 会读取 `test` 来生成 fixture 的 `expected`，只是合成调试命令，不能作为正式冻结入口；正式入口是上面的 `train-development-package`。
- `debug` 读取临时 fixture 和临时 artifacts，重新计算哈希、相似度、原始分数、校准和合成评估摘要，并与 fixture 的 `expected` 及错误用例比较；它不写文件。返回 JSON 里的 `ok` 表示检查是否通过，`checks` 是逐项结果，`evaluation_summary` 是合成测试摘要。
- `verify-handoff` 只读取冻结 artifacts 目录中的 manifest 和产物，并检查评估器版本、哈希、容差、`uv.lock` 与评估协议摘要；它不读 fixture。合成 `freeze` 写出的 manifest 只有 `encoder.json`、`scorer.json`、`calibrator.json` 三个产物条目，没有单独的 `calibration_report.json`。
- `report` 读取临时 fixture 和临时 artifacts 中的冻结模型，在合成 `test` 划分上生成 `synthetic: true` 的调试报告；外层带 `scope`，里面是 `report.metrics`、`report.calibration`、`report.evidence`、`report.coverage` 和 `report.ablations`。合成夹具里的 `null`/`unavailable` 表示输入不足或尚未提供，不是数值零；`ablation_matrix_missing` 会列出尚未提供运行结果的消融族。它不是独立评估报告。

把整套流程压缩成一句话：标注负责人用原始文件的字节区间和人工理由把“为什么这样判”固定下来；B 用 Rust 库把这些记录组装成 canonical 包并导出只含 `train`/`calibration` 的 `development_subset`；训练负责人用 `train-development-package` 训练和校准并核对 `calibration_report.json`；独立评估方在冻结后使用未参与开发的 `test` 做正式锁定评估（当前 Core 拒绝 test 行，该流程仍待完成）。任何时候，只要忘记当前用的是哪个划分、哪份内容哈希或哪个标签来源，就回到上面两条路线对应的文件和字段重新核对。
