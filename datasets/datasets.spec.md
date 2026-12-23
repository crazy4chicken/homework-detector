# Datasets Subproject Specification

Canonical design: [architecture.spec.md](../architecture.spec.md). Execution tracker: [datasets.task.md](datasets.task.md).

`datasets/` is the offline Rust subproject that converts human-authored raw homework material into one compact, reproducible UTF-8 train/validation package. It owns raw authoring conventions, annotation validation, whole-batch grouping and deterministic split, derivation of raw byte spans and hashes, the package writer, and the package validator. It does not define models, fit or score, compute metrics, serve HTTP, or write public documentation. Earlier seven-file full/development packages, test and calibration splits, fit/check partitions, conflict-history artifacts, and evaluation reports are superseded and are not part of this format. All work is local and offline: no network access, permission, approval, privacy gate, or research authorization applies; raw data and generated packages are public and may be committed and redistributed.

Terms used throughout this specification: an **assignment** is the directory `<raw_root>/<assignment_id>` containing `assignment.json`; a **batch** is the directory `<raw_root>/<assignment_id>/<batch_id>` containing `submissions/`, optional `references/`, and `annotations.jsonl`; a **pair** is two distinct submissions of one batch with canonical `left` and `right` ordering by ascending UTF-8 byte order of submission ID; a **group** is a connected component of batches coalesced by declared or automatic leakage relations and is an indivisible split unit.

## Requirements

### REQ-027 — Label ontology

**REQ-027 — Label ontology.** Supervised components and evaluation use exactly five label values: `copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, and `uncertain`, written as those exact snake_case strings. Every annotation references its pair by submission IDs, carries a non-empty `rationale`, and derives its definition version from the package `ontology_version`; only `copying_positive` requires supporting evidence. Raw similarity, risk, or any automated score MUST NEVER create or upgrade a label.

*Acceptance:* every packaged row traces to one human annotation line with pair identity, label, rationale, and definition version; rows without an annotation never appear; labels never come from content comparison or scoring; `uncertain` rows stay `uncertain` and consumers exclude them from training targets and positive/negative metrics; conflicting labels are resolved in the raw annotation before packaging, and duplicate annotations for the same unordered pair are rejected.

Local details:

- One annotation line exists per annotated unordered submission pair within a batch. The packager ignores no line silently: invalid fields, non-existing submissions, identical `left` and `right`, or a second line for the same unordered pair (same, reversed, or conflicting) fail packaging with a typed reason.
- An unannotated pair is unknown and is never emitted or treated as a negative. Annotators include all known positives and a human-chosen set of negatives and confusables; the packager performs no pair sampling and no score-driven label inference.
- `uncertain` is retained as a `pairs.jsonl` row with class `null`, and is excluded by training and evaluation consumers from positive/negative targets and metrics. It is never converted to a negative class.
- There is no per-row adjudication ID, conflict-resolution record, adjudicator, or date field; the raw annotation is the decision record, and duplicate submissions of a pair are rejected instead of accumulated.

### REQ-028 — Common-source and collaboration confounds

**REQ-028 — Common-source and collaboration confounds.** Training and validation data retain hard-negative classes: starter files and templates, common libraries and boilerplate, cited or licensed material, permitted group work, prior-year authorized reuse, and generated code. `shared_source_negative` and `permitted_collaboration_negative` remain distinct labels and MUST NOT be merged into `copying_positive`. Shared-source and permitted-collaboration negatives carry a class from the fixed set and a rationale; `unrelated_negative` records confirmed independent work with class null and a rationale; supporting evidence is optional for negatives, not obligatory.

*Acceptance:* annotations with a label/class mismatch are rejected; all six classes survive packaging unchanged; per-split class coverage is reported and absent classes are listed as insufficient rather than treated as zero-error results; no negative is ever emitted as a positive.

Local details:

- Hard-negative class names are exactly `StarterFileOrTemplate`, `CommonLibraryOrBoilerplate`, `CitedOrLicensedMaterial`, `PermittedGroupWork`, `PriorYearAuthorizedReuse`, and `GeneratedCode`.
- `class` is required and non-null for `shared_source_negative` and `permitted_collaboration_negative`; it is null for `copying_positive`, `uncertain`, and `unrelated_negative`. The packager accepts any of the six classes on either of the two classed negative labels without reinterpreting the label.
- A negative annotation requires `rationale`; `shared_source_negative` and `permitted_collaboration_negative` also require `class`, while `unrelated_negative` requires `class` null and a rationale describing confirmed independent work. `evidence` may be omitted or empty and the packaged row then has an empty `spans` array. If a negative includes evidence, it uses the same region schema and conversion as a positive.
- The packaging summary reports per-split counts for every label and every hard-negative class and lists labels or classes with no rows in train or validation. Missing usable positive or negative support fails packaging before publication under REQ-030; other absent classes are reported as insufficient class coverage. No rows or counts are fabricated.

### REQ-030 — Split hygiene

**REQ-030 — Split hygiene.** The `train` and `validation` splits MUST be separated by whole batches and their coalesced leakage groups: no batch, group, author link, known copy/duplicate link, or non-reference duplicate content may cross splits. Grouping and split assignment run on batches and provenance before pair expansion. The split target is 80/20 by whole groups with deterministic seeded selection: default seed 42 and default `--validation-ratio` 0.2. A group MUST NOT be split, and there is no pair-level fallback. Packaging MUST fail before publishing when fewer than two groups exist, when a split cannot be filled, or when either split lacks at least one usable real positive or at least one usable real negative; other insufficient class coverage is reported explicitly. Only `train` and `validation` splits exist.

*Acceptance:* manifest groups and rows show every batch in exactly one group and one split, every pair in the split of its batch's group, zero cross-split identical non-reference submission content, deterministic reproduction for the same raw input, seed, and ratio, a typed `split_impossible` failure when fewer than two groups exist, a typed `split_insufficient_support` failure with no published package when either split lacks a usable real positive or a usable real negative after the training residual rule, and deterministic whole-line residual exclusion with retained raw offsets and no substring matching.

Local details:

- **Grouping graph.** Nodes are batches qualified as `<assignment_id>/<batch_id>`. Undirected edges connect two distinct batches when any of these holds: (a) a submission in each batch has the same non-empty `author` key from its assignment's `authors` map (author keys compare globally within the raw root); (b) a declared `leak_links` entry of kind `copy` or `duplicate` references a submission in each batch of that assignment; or (c) any file in a submission of one batch has the same SHA-256 as a file in a submission of the other batch, unless that SHA-256 equals the SHA-256 of any file under any `references/` directory in the raw root. Reference files themselves are never nodes, edges, or pairs. Files byte-identical to a reference file are treated as shared reference material and never create a duplicate edge.
- Connected components of this graph are the split groups. Each component is one group; an isolated batch is a single-batch group. Each group receives `group_id` = `group-` followed by the lowercase hex SHA-256 of the UTF-8 concatenation of `<assignment_id>/<batch_id>\n` for every member batch in ascending UTF-8 byte order. Group membership and split are recorded in the manifest.
- **Ratio and insufficient data.** Let `G` be the number of groups. `G < 2` fails with typed reason `split_impossible` and writes no package. `seed` must be a non-negative integer; `validation_ratio` must be a finite number strictly between 0 and 1. The validation group count is `V = clamp(floor(validation_ratio * G + 0.5), 1, G - 1)`, so halves round up, both splits receive at least one group, and the remaining `G - V` groups go to train. The achieved group counts and pair counts are reported; the packager never splits a group or rebalances individual pairs to approach the ratio more closely.
- **Seeded selection.** Order groups by ascending `group_id`. For each group compute the selection key = lowercase hex SHA-256 of the UTF-8 bytes `<seed>\n<group_id>`; sort groups by ascending selection key with ascending `group_id` as tie-break. The first `V` groups go to `validation`; the rest go to `train`.
- **Pre-expansion and output.** Assignment happens on batches before annotations are expanded into pair rows. Each batch is copied whole into its split's content tree with all submission files and reference files. Pair rows are then emitted only into their batch's split. At least one annotation line is required per batch, so both non-empty splits contain at least one pair row.
- **Support gate (fail before publishing).** Usability uses the training residual rule below, not whole-file equality. A positive row is usable when its label is `copying_positive` and at least one declared `spans` region is usable: both its left span and right span have a nonempty normalized residual in their files. A negative row is usable when its label is one of the three negative labels and the whole pair has a nonempty normalized residual on both left and right submissions; evidence is not required. `uncertain` rows are never usable. Before any package file is published, each of `train` and `validation` MUST contain at least one usable real positive and at least one usable real negative; otherwise packaging fails with typed reason `split_insufficient_support` and writes no package. Real input means authored raw data; converted synthetic fixture corpora are development fixtures and are never published as real packages or used as real-metric evidence.
- **Training residual rule (owned by `datasets/`, consumed by the model by reference).** The rule is deterministic and uses only that batch's `references/` files and the same batch's submission files, never another batch's references or files. (1) For every UTF-8 file under the batch's `references/` tree, split raw bytes into lines using the line conversion rule and trim leading and trailing Unicode `White_Space` scalars from each line's content; discard lines whose trimmed content is empty. The batch reference line set is the set of distinct non-empty trimmed line strings. (2) For every submission line in that batch, exclude the whole line only when its trimmed content is non-empty and exactly equals a string in that batch reference line set. No substring, token, lexical, case-fold, normalization-form, or partial-line match is allowed. Blank and trimmed-empty lines never match and never count as residual content. (3) Original package bytes stay unchanged; each retained or excluded line keeps its original raw byte range and line-to-byte mapping, with no re-encoding, reordering, or concatenation; an exclusion map records original raw spans of excluded lines. (4) The normalized residual of a raw byte span is the ordered collection of retained lines intersecting that span whose trimmed content is non-empty; it is nonempty when at least one such line exists. (5) A `copying_positive` supervised region is usable only when both its left span and its right span have nonempty normalized residual; only usable regions are supervised, and a positive row with zero usable regions is not usable for the support gate. (6) A negative row's whole pair is usable only when all submission files of the left submission together have nonempty normalized residual and all submission files of the right submission together have nonempty normalized residual. (7) `uncertain` rows are never usable. The model consumes this exact rule and its line ranges without redefining or loosening it.
- **Replay checks.** Package validation recomputes group-to-batch and batch-to-split consistency from the manifest, verifies every pair belongs to the split of its batch's group, recomputes cross-batch identical content SHA-256 among non-reference submission files, and rejects any cross-split duplicate edge. Author keys and declared leak links are raw input and are enforced by the writer; they are not copied into the package.
- **Deterministic identity.** Group IDs and pair IDs are derived, never written by hand. Batch order, file order, group order, and pair row order are deterministic: rows sorted by `pair_id`; manifest `files` sorted by package-relative path; `groups` sorted by `group_id`; `batches` sorted by qualified name; `scope` sorted by assignment ID.

### REQ-031 — Development lifecycle and synthetic data

**REQ-031 — Development lifecycle and synthetic data.** `datasets/` emits only `train` and `validation` and does not fit, select, calibrate, score, or compute metrics; split usage, selection, and reporting are owned by [model/model.spec.md](../model/model.spec.md). There is no test split, calibration split, fit/check partition, inner partition file, derived export, or hidden split.

*Acceptance:* a package contains only `train/` and `validation/`; no file, manifest field, or command option creates test, calibration, inner, or exported split data; the same raw root, seed, and ratio reproduce byte-identical package output; synthetic fixture content is development-only and is never presented as real dataset or metric evidence.

Local details:

- `datasets/` provides content, pair rows, labels, groups, spans, and digests only; `train` and `validation` semantics for consumers are owned by [model/model.spec.md](../model/model.spec.md).
- The compact format has no `synthetic` field; synthetic content lives in development fixture corpora and is used for structural unit checks only, never in real reported metrics.
- Existing fixture corpora under `datasets/fixtures/` convert into the raw authoring layout by retaining original file bytes, recorded labels, rationales, and adjudication decisions; no gold span or label is invented where the source lacks one, and synthetic fixture bytes remain development-only. Converted fixtures are validated as development fixtures and are never published as real packages.
- A changed raw input, seed, or ratio yields a new package; existing package directories are never mutated in place.

### REQ-065 — Reproducible dataset package and authoring contract

**REQ-065 — Reproducible dataset package and authoring contract.** `datasets/` MUST provide one compact raw authoring format, one package schema, a deterministic offline packager CLI, and an independent package validator. Human authors write assignments, batches, submissions, optional references, and annotation lines with useful IDs only; the packager derives pair/group IDs, raw byte spans, line-to-byte conversions, file hashes, and digests. Only the exact format below is accepted; legacy seven-file packages, unknown or missing fields, and unknown `format_version` values are rejected with typed reasons and no fallback reader.

*Acceptance:* a raw root following the layout packages reproducibly with the documented defaults or flags; the manifest, both `pairs.jsonl` files, and both content trees match the contracts and pass independent validation; line ranges convert to exact raw byte spans including CRLF, EOF, empty files, and multi-file evidence; the training residual rule excludes only whole lines equal to nonblank complete trimmed batch-reference lines, keeps raw offsets, and yields both-sided nonempty normalized residual for every usable positive region and negative whole pair; either split lacking a usable real positive or usable real negative fails before publication with no package; the per-batch projection carries assignment-qualified `batch_id`, `cohort_ids`/`cohort_id`, optional reference `registry_id`/`provenance` entries, resolves scoped file IDs, paths, media types, and sources for one batch at a time, excludes all gold and other batches, and maps pairs by assignment-qualified batch plus unordered submission pair; failures are typed, write no partial package, and never truncate or invent data.

#### Raw root layout

| Path | Meaning |
| --- | --- |
| `<raw_root>/<assignment_id>/assignment.json` | UTF-8 JSON object with assignment scope and known cross-batch relations; `assignment_id` equals the folder name. |
| `<raw_root>/<assignment_id>/<batch_id>/submissions/<submission_id>/<relative file>` | Original UTF-8 submission files; one or more files per submission; nested relative directories allowed. |
| `<raw_root>/<assignment_id>/<batch_id>/references/<relative file>` | Optional shared reference/template material for the batch; never paired and never a grouping node. |
| `<raw_root>/<assignment_id>/<batch_id>/annotations.jsonl` | One UTF-8 JSON object per line, one line per annotated pair of the batch; at least one line per batch. |

Authoring conventions:

- `assignment_id`, `batch_id`, and `submission_id` are single directory names: non-empty UTF-8, not `.` or `..`, containing no `/`, `\`, NUL, or control characters; compared and sorted by exact UTF-8 bytes. They are the only entity IDs a human supplies. Pair IDs, group IDs, byte offsets, hashes, digests, and package file paths are derived by the packager and MUST NOT be authored by hand.
- All content and annotation files are UTF-8. Original file bytes are copied byte-exact; no newline conversion, BOM stripping, or whitespace normalization occurs. JSON objects have exact known fields; missing or extra fields reject the input.
- Paths in annotations are POSIX relative paths inside the referenced submission folder; absolute paths, empty segments, `.`, `..`, and symlinks or non-regular files reject the input.
- `annotations.jsonl` has one object per line; blank lines are rejected. Its pair sides are unordered in input: when `left` sorts after `right` in UTF-8 byte order, the packager swaps sides and swaps each evidence region's left/right file and line fields together. Output is always canonical `left` < `right`.

`assignment.json` fields:

| Field | Domain and requirement |
| --- | --- |
| `assignment_id` | Required non-empty string equal to the assignment folder name. |
| `authors` | Required object, possibly empty. Keys are qualified submission references `<batch_id>/<submission_id>` naming an existing submission in this assignment; values are non-empty author key strings. Two submissions anywhere in the raw root with the same author key coalesce their batches. |
| `leak_links` | Required array, possibly empty. Each entry is an object with `kind` in `copy` or `duplicate`, and qualified submission references `a` and `b` naming two distinct existing submissions of this assignment. The entry declares known cross-batch copying or duplication and coalesces the two batches. |

`annotations.jsonl` line fields:

| Field | Domain and requirement |
| --- | --- |
| `left` | Required submission ID of this batch. |
| `right` | Required distinct submission ID of this batch. |
| `label` | Required one of `copying_positive`, `shared_source_negative`, `permitted_collaboration_negative`, `unrelated_negative`, `uncertain`. |
| `class` | Required: one of the six REQ-028 class names for `shared_source_negative` and `permitted_collaboration_negative`; null for `copying_positive`, `unrelated_negative`, and `uncertain`. |
| `rationale` | Required non-empty string; required on every label. |
| `evidence` | Array of regions. Required non-empty for `copying_positive`; optional for negative and uncertain labels (omit or use empty array when absent). |

Each `evidence` region has exactly these fields:

| Field | Domain and requirement |
| --- | --- |
| `left_file` | Required submission-relative path of an existing UTF-8 file in the `left` submission. |
| `right_file` | Required submission-relative path of an existing UTF-8 file in the `right` submission. |
| `full` | Required boolean. True means the whole files are paired; `left_lines` and `right_lines` must then be absent. False means partial copy; both line ranges are required. |
| `left_lines` | Present iff `full` is false: two integers `[first, last]`, 1-based inclusive line numbers in `left_file`, with `1 <= first <= last <= line count`. |
| `right_lines` | Present iff `full` is false: same rule for `right_file`. |

Multiple regions in one annotation cover multi-file evidence; each region pairs one left file with one right file. A whole-submission copy lists one region per copied file pair with `full` true. Partial-copy line ranges may differ in start and end on the two sides.

#### Line-to-byte conversion

Line numbering is computed on raw file bytes before any transformation. A line terminator is LF (`\n`, byte 0x0A) or CRLF (`\r\n`, bytes 0x0D 0x0A); the terminator bytes are not part of line content, and a lone CR is ordinary content. Line 1 begins at byte 0. Each line begins at the first byte after the previous terminator and ends immediately before the next terminator or at EOF. A trailing terminator does not create an extra empty line; an empty file has zero lines. A range `[first, last]` converts to the contiguous raw half-open byte span from the first byte of line `first` through the byte before the terminator of line `last`, including all interior terminators (LF or CRLF bytes) between lines. `full` true converts to `[0, byte_length)`.

Worked byte examples: for a file with bytes `a\nb\nc\n` (length 6), line 1 is `[0,1)`, line 2 is `[2,3)`, line 3 is `[4,5)`; range `[2,3]` yields `[2,5)` and `full` yields `[0,6)`. For bytes `a\r\nb\r\n` (length 6), line 1 is `[0,1)`, line 2 is `[3,4)`; range `[1,2]` yields `[0,4)` and `full` yields `[0,6)`. A whole-file span maps to `[0, byte_length)`; for an empty file this is `[0,0)`. An empty file has no valid line range. Every non-empty whole-file span and every line-derived span satisfies `start < end`.

#### Complete tiny two-independent-group example

All files below are UTF-8 with LF terminators and one trailing LF per line unless stated; every sample line ends with LF. The concrete raw root is `datasets/raw/demo-assignment/`.

| Raw path | Content or purpose |
| --- | --- |
| `datasets/raw/demo-assignment/assignment.json` | `assignment_id` = `demo-assignment`, `authors` = empty object, `leak_links` = empty array. No cross-batch leakage is declared. |
| `datasets/raw/demo-assignment/b1/submissions/s1/main.py` | Four lines: line 1 `a = 1`, line 2 `def f():`, line 3 `    return shared_helper()`, line 4 `print(f())`. Total 53 bytes. |
| `datasets/raw/demo-assignment/b1/submissions/s2/main.py` | Four lines: line 1 `x = 22`, line 2 `def f():`, line 3 `    return shared_helper()`, line 4 `print(f())`. Total 54 bytes. |
| `datasets/raw/demo-assignment/b1/submissions/s3/main.py` | Four lines: line 1 `def g():`, line 2 `    return 7`, line 3 `x = 3`, line 4 `print(g())`. |
| `datasets/raw/demo-assignment/b1/references/starter.py` | Two lines: line 1 `def clamp(x):`, line 2 `    return max(0, min(1, x))`. |
| `datasets/raw/demo-assignment/b2/submissions/t1/main.py` | Four lines: line 1 `b = 5`, line 2 `def h():`, line 3 `    return other_helper()`, line 4 `print(h())`. Total 52 bytes. |
| `datasets/raw/demo-assignment/b2/submissions/t2/main.py` | Four lines: line 1 `y = 55`, line 2 `def h():`, line 3 `    return other_helper()`, line 4 `print(h())`. Total 53 bytes. |
| `datasets/raw/demo-assignment/b2/submissions/t3/main.py` | Four lines: line 1 `def k():`, line 2 `    return 9`, line 3 `z = 7`, line 4 `print(k())`. |
| `datasets/raw/demo-assignment/b2/references/starter.py` | Identical bytes to `b1/references/starter.py`; references are shared material and never create cross-batch edges. |

No two submission files have identical bytes, and no submission line equals a nonblank trimmed reference line (`def clamp(x):` or `    return max(0, min(1, x))` after whitespace trim). Under the training residual rule every submission line is retained with its original raw offset, so every positive region has a nonempty normalized residual on both sides and every negative whole pair has nonempty normalized residual on both submissions. The two negative rows are confirmed independent work with no shared source or copied lines; they claim no unverified starter dependence.

Human annotation lines:

| Raw file and line | Annotation fields |
| --- | --- |
| `b1/annotations.jsonl` line 1 | `left` = `s1`, `right` = `s2`, `label` = `copying_positive`, `class` = null, `rationale` = `copied helper body`, `evidence` = one region with `left_file` = `main.py`, `right_file` = `main.py`, `full` = false, `left_lines` = `[2,3]`, `right_lines` = `[2,3]`. |
| `b1/annotations.jsonl` line 2 | `left` = `s1`, `right` = `s3`, `label` = `unrelated_negative`, `class` = null, `rationale` = `confirmed independent work; no shared source or copied lines`, `evidence` omitted. |
| `b2/annotations.jsonl` line 1 | `left` = `t2`, `right` = `t1` (deliberately reversed), `label` = `copying_positive`, `class` = null, `rationale` = `copied helper body`, `evidence` = one region with `left_file` = `main.py`, `right_file` = `main.py`, `full` = false, `left_lines` = `[2,3]`, `right_lines` = `[2,3]`. |
| `b2/annotations.jsonl` line 2 | `left` = `t1`, `right` = `t3`, `label` = `unrelated_negative`, `class` = null, `rationale` = `confirmed independent work; no shared source or copied lines`, `evidence` omitted. |

Grouping and split with default seed 42 and ratio 0.2: the two batches have no author edge, no leak link, and no identical non-reference submission content; the identical reference files do not create an edge. They are two independent singleton groups. `G = 2`, so `V = clamp(floor(0.2 * 2 + 0.5), 1, 1) = 1`. Group selection keys put `b2` in validation and `b1` in train:

| Group | Batches | Selection key prefix | Split |
| --- | --- | --- | --- |
| `group-2feca1d3b107c5ea8965c8f6ed984008c6878c81d370a422e16cb7079db8d0a0` | `demo-assignment/b1` | `dbf0abd4c615...` | `train` |
| `group-efaf979ffb9cee44691a8ecc7253217ef66ad0bd076d0ac032f80aec623aa8ba` | `demo-assignment/b2` | `79621e981719...` | `validation` |

Each split contains one usable positive and one usable negative, every positive region has both-sided nonempty normalized residual, and every negative whole pair has both-sided nonempty normalized residual, so the support gate passes. The packaged rows are:

| Output file | Row summary |
| --- | --- |
| `train/pairs.jsonl` row 1 | `pair_id` = `pair-1e01086fa87266548570108c165eed7e567215f2cbceb791592c28e3f5bce39d`, `assignment` = `demo-assignment`, `batch` = `b1`, `left` = `s1`, `right` = `s2`, `label` = `copying_positive`, `class` = null, `group` = `group-2feca1d3b107c5ea8965c8f6ed984008c6878c81d370a422e16cb7079db8d0a0`, `rationale` = `copied helper body`; one span with `left_path` = `train/content/demo-assignment/b1/submissions/s1/main.py`, bytes `[6,41)`, and `right_path` = `train/content/demo-assignment/b1/submissions/s2/main.py`, bytes `[7,42)`. Those offsets are line 2 start through line 3 end for `s1` (53 bytes) and `s2` (54 bytes). |
| `train/pairs.jsonl` row 2 | `pair_id` = `pair-c22c27cdbde57fe8d611d158a6a53daa8f01826bf854379faec02503dbcfcb86`, `assignment` = `demo-assignment`, `batch` = `b1`, `left` = `s1`, `right` = `s3`, `label` = `unrelated_negative`, `class` = null, `group` = `group-2feca1d3b107c5ea8965c8f6ed984008c6878c81d370a422e16cb7079db8d0a0`, `rationale` = `confirmed independent work; no shared source or copied lines`, `spans` = empty array. |
| `validation/pairs.jsonl` row 1 | `pair_id` = `pair-0261c57d529252193b695d8d63399da002d70b42daff95c832113648cd013b06`, `assignment` = `demo-assignment`, `batch` = `b2`, `left` = `t1`, `right` = `t2`, `label` = `copying_positive`, `class` = null, `group` = `group-efaf979ffb9cee44691a8ecc7253217ef66ad0bd076d0ac032f80aec623aa8ba`, `rationale` = `copied helper body`; input sides `left` = `t2`, `right` = `t1` were canonicalized to `t1` then `t2`; one span with `left_path` = `validation/content/demo-assignment/b2/submissions/t1/main.py`, bytes `[6,40)`, and `right_path` = `validation/content/demo-assignment/b2/submissions/t2/main.py`, bytes `[7,41)`. |
| `validation/pairs.jsonl` row 2 | `pair_id` = `pair-9b2469a7fbe9ad2ea7cfd68213b1e65b44c6b1f7faf3e59b7f8ffd5b934ed196`, `assignment` = `demo-assignment`, `batch` = `b2`, `left` = `t1`, `right` = `t3`, `label` = `unrelated_negative`, `class` = null, `group` = `group-efaf979ffb9cee44691a8ecc7253217ef66ad0bd076d0ac032f80aec623aa8ba`, `rationale` = `confirmed independent work; no shared source or copied lines`, `spans` = empty array. |

The manifest `files` index lists both `pairs.jsonl` files and the eight content files (`b1` and `b2` each have three submission files and one reference file) with SHA-256 and byte lengths; `groups` lists the two groups in ascending `group_id` order as shown in the grouping table.

#### Package output layout

| Path | Content |
| --- | --- |
| `manifest.json` | Root metadata, scope, split policy, groups, and complete file index with digests. |
| `train/pairs.jsonl` | One JSON object per line per annotated pair in train, sorted by `pair_id`. |
| `train/content/...` | Byte-exact UTF-8 copies of every submission and reference file of train batches. |
| `validation/pairs.jsonl` | Same row schema for validation, sorted by `pair_id`. |
| `validation/content/...` | Byte-exact UTF-8 copies of every submission and reference file of validation batches. |

Content paths are `<split>/content/<assignment_id>/<batch_id>/submissions/<submission_id>/<relative file>` and `<split>/content/<assignment_id>/<batch_id>/references/<relative file>`. A batch's content appears in exactly one split. No other files, directories, or symlinks are allowed in the package.

`manifest.json` fields:

| Field | Domain and requirement |
| --- | --- |
| `format_version` | Required exact string `1`; any other value, missing, null, or extra format marker rejects the package. |
| `ontology_version` | Required exact string `1`; the definition version inherited by every pair row. |
| `seed` | Required non-negative integer used for the split; default from the CLI is 42. |
| `validation_ratio` | Required finite number strictly between 0 and 1; default from the CLI is 0.2. |
| `scope` | Required array of assignment IDs in the package, sorted ascending UTF-8 bytes, unique, non-empty. |
| `groups` | Required array sorted by `group_id`; each object has `group_id`, `split` (`train` or `validation`), and `batches`, a sorted unique array of `<assignment_id>/<batch_id>` member batches. Each batch appears exactly once across all groups. |
| `files` | Required array sorted by `path`; each object has package-relative POSIX `path`, lowercase hex `sha256` of the exact file bytes, and `byte_length` in bytes. It indexes every file except `manifest.json` itself: both `pairs.jsonl` files and every file under both content trees. No file is unindexed and no index entry is absent from disk. No hidden, held-out, or test entries exist. |

`pairs.jsonl` row fields:

| Field | Domain and requirement |
| --- | --- |
| `pair_id` | Required derived ID: `pair-` plus lowercase hex SHA-256 of the UTF-8 bytes `<assignment>\n<batch>\n<left>\n<right>\n` where `left` < `right` by UTF-8 bytes. |
| `assignment` | Required assignment ID containing the batch. |
| `batch` | Required batch ID. |
| `left` | Required submission ID; `left` < `right` by ascending UTF-8 bytes. |
| `right` | Required distinct submission ID in the same batch. |
| `label` | Required one of the five REQ-027 labels. |
| `class` | Required six-class name or null with the REQ-028 label/class consistency rule. |
| `group` | Required `group_id` from the manifest; equals the group of `batch`. |
| `rationale` | Required non-empty string copied from the annotation. |
| `spans` | Required array of converted regions, sorted by `(left_path, left_start_byte, right_path, right_start_byte)`; empty when the annotation has no evidence. Each entry has `left_path`, `left_start_byte`, `left_end_byte`, `right_path`, `right_start_byte`, `right_end_byte`: package-relative content paths and zero-based half-open byte offsets into those exact files, satisfying `0 <= start < end <= byte_length`, except a whole-file span of an empty file is `[0,0)`; file SHA-256 values are in manifest `files`. |

The split of a row is its directory (`train` or `validation`); no `split` field is stored in the row. A package has exactly one row per annotated unordered pair, and no pair row may repeat a batch/submission pair.

#### Per-batch projection to native detection

This projection is deterministic and read-only over a validated package. It applies identically to `train` and `validation`. A projection input is one package split, one batch `(assignment_id, batch_id)` assigned to that split in manifest `groups`, and that batch's content tree plus rows from the split `pairs.jsonl`. Native detection receives exactly one batch at a time, even when one assignment spans several batches; it never sees another batch's submissions, peers, or references.

- **Assignment-qualified batch and cohort scope.** The payload carries `assignment_id` and the qualified `batch_id` = `<assignment_id>/<batch_id>`, so repeated local batch folder names across assignments never collide. The declared cohort scope is the batch itself: the payload carries `cohort_ids`, a sorted singleton array containing the qualified `batch_id`; every submission in the batch carries `cohort_id` equal to that qualified `batch_id`. Declared assignment and cohort identifiers are grouping keys, not authorization. This qualified `batch_id` is the batch key for this offline projection; the server's live batch key remains its run identifier.
- **Submissions.** The payload carries every submission directory under `<split>/content/<assignment_id>/<batch_id>/submissions/`, including submissions that appear in no annotated pair (unlabeled peers). Each submission carries its local `submission_id` (unique within the batch), `cohort_id` = qualified `batch_id`, and all its files.
- **Scoped file resolution.** Every submission file resolves to `file_id` = `<assignment_id>/<batch_id>/submissions/<submission_id>/<relative file>`, `path` = package-relative `<split>/content/<assignment_id>/<batch_id>/submissions/<submission_id>/<relative file>`, `source` = `submission`, `media_type`, `sha256`, and `byte_length` from manifest `files`. Every file under `<split>/content/<assignment_id>/<batch_id>/references/` resolves to `file_id` = `<assignment_id>/<batch_id>/references/<relative file>`, its package-relative `path`, `source` = `reference`, `media_type`, `sha256`, and `byte_length`. All scoped file IDs, paths, media types, and sources are resolved before entering native detection.
- **Optional batch reference registry entry.** When a batch has one or more reference files, the projection emits one in-scope shared-source entry with the Core fields `registry_id`, `provenance`, `assignment_id`, `cohort_id`, and `files`. This format sets `registry_id` = `<assignment_id>/<batch_id>/references`, `provenance` = `template`, `assignment_id` = the batch assignment ID, `cohort_id` = the qualified `batch_id`, and `files` = the resolved reference file records above. When a batch has no reference files, no shared-source entry and no `registry_id` or `provenance` field are emitted. The entry is eligible only for this batch; no external source is named beyond the emitted registry identity.
- **Media type.** Match the lowercase ASCII suffix of the final path component: `code` for `.c`, `.cc`, `.cpp`, `.cs`, `.go`, `.h`, `.hpp`, `.java`, `.js`, `.jsx`, `.kt`, `.kts`, `.py`, `.rb`, `.rs`, `.scala`, `.sh`, `.swift`, `.ts`, `.tsx`; `text` for `.csv`, `.md`, `.rst`, `.txt`; `mixed` for every other suffix or no suffix.
- **No gold and no cross-batch data.** The native payload excludes pair rows, labels, classes, rationales, spans, groups, package `pair_id`, annotations, all other batches, and all files or references of other batches. Gold stays in the dataset/evaluation layer outside native detection. The peer pool and reference set are exactly the submissions and references of this batch. The training residual rule is applied by the model through the shared dataset definition, not passed as gold into Core.
- **Evaluation pair join.** Each row of the split `pairs.jsonl` whose batch equals this batch has `example_id` = package `pair_id` in the evaluation layer, and its compared unordered pair key is `(batch_id, left, right)` where `batch_id` is the assignment-qualified `<assignment_id>/<batch_id>` and `left`/`right` are the row's canonical local submission IDs in ascending UTF-8 byte order; this is equivalent to `(assignment_id, batch, left, right)`. Native detection's own pair ID is separate and is never used as the dataset key. The mapping from native pair ID to dataset `example_id` is maintained outside native detection by the projection/evaluation layer and keyed by this qualified batch plus unordered submission pair, so duplicate local batch names across assignments cannot collide. Native detection features, ordering, scores, and evidence never use dataset `pair_id`, labels, or gold.

#### Command-line contract

All commands run from the repository `datasets/` directory. The only required subcommand is `package`: `cargo run --locked --bin homework-datasets -- package --input raw --output packages`. `--input` defaults to `raw`; `--output` defaults to `packages`; optional `--seed` (default 42) and `--validation-ratio` (default 0.2) override the split policy. There is no detection CLI and no export subcommand.

The command validates the raw root, computes groups and the split, checks the support gate, converts evidence, and writes the package atomically. `--output` must name a path that does not exist or an empty directory; a non-empty output path is refused. On any validation, split, or support failure (including `split_insufficient_support`), the command prints a typed reason code, exits non-zero, and writes no package files; correcting the raw input or removing the stale empty output and rerunning is the retry path. On success it prints a summary containing achieved group counts and pair counts per split, counts for each of the five labels and six hard-negative classes per split, and the sorted names of other labels or classes absent from either split as insufficient coverage. The summary is informational output only and is not stored in the package.

#### Validation and failure behavior

The package validator is owned by `datasets/` and independent of other subproject builds. It rejects, with a typed reason and no partial acceptance: non-UTF-8 or non-JSON input; unknown, missing, extra, or null-where-required manifest or row fields; any `format_version` other than `1`; missing or extra files and symlinks; file digest or byte-length mismatch; unsorted or duplicate index rows; pair `pair_id` mismatch; non-canonical `left`/`right` order; label/class mismatch; `group` not matching the batch group or split; span path outside the row's split content tree or absent from the manifest; non-UTF-8 span target; span offsets outside `[0, byte_length]`, or `start >= end` except a whole-file span `[0,0)` of an empty file; duplicate unordered pairs; cross-split identical SHA-256 among non-reference submission files; and either split lacking at least one usable positive or at least one usable negative under the REQ-030 support rule using the training residual rule (batch-reference nonblank trimmed whole-line exclusion and nonempty normalized residual on both sides). Empty raw files are allowed only as byte-exact content and cannot support a partial line span. Consumers resolve content by joining the package root with manifest `files` paths and row span paths; they must not restate or relax these checks. Consumers exclude `uncertain` rows from targets and metrics by REQ-027.

## Related component contracts

- Cross-cutting invariants, public-dataset handling, offline operation, project placement, typed boundaries, milestone product locks, and acceptance examples: [architecture.spec.md](../architecture.spec.md) and [architecture.task.md](../architecture.task.md).
- Model contracts and report ownership: [model/model.spec.md](../model/model.spec.md) and [model/model.task.md](../model/model.task.md); the model consumes this specification's package rows, content paths, labels, classes, groups, spans, per-batch projection, and training residual rule by reference without duplicating or loosening them.
- Runtime detection, evidence, coverage, cohort behavior, and in-memory integration: [core/core.spec.md](../core/core.spec.md) and [core/core.task.md](../core/core.task.md).
- Service routes, persistence, and authorization: [server/server.spec.md](../server/server.spec.md) and [server/server.task.md](../server/server.task.md); the WebUI consumes only the service: [web/web.spec.md](../web/web.spec.md) and [web/web.task.md](../web/web.task.md).
- Public documentation and generated reference: [docs/docs.spec.md](../docs/docs.spec.md) and [docs/docs.task.md](../docs/docs.task.md).
