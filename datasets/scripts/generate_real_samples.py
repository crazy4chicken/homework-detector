#!/usr/bin/env python3
"""Build the real-samples-v1 development fixture in the unified new format.

The fixture manifest uses schema_version "2", fixture_version "2.0.0", and
only the four permitted non-strata artifacts plus required artifact hashes.
It is not a canonical dataset package. The generator slices source bytes,
hashes, formats, and checks that the committed values still reproduce. The
AI coding agent generated the initial similarity comparison and suggested
labels; human adjudicator majunshiwoer reviewed and confirmed all 19 pairs
on 2026-12-22. Each rationale retains that AI assistance and human
confirmation explicitly. Only the fixture content files and the permitted
JSON artifacts are written; source inputs and provenance notes are never
copied into the fixture.

Usage (from the repository root):
  python datasets/scripts/generate_real_samples.py --write --source-dir D:/qq/files
  python datasets/scripts/generate_real_samples.py --check
"""

from __future__ import annotations

import argparse
import difflib
import hashlib
import json
import os
import re
import sys
from pathlib import Path

FIXTURE_VERSION = "2.0.0"
FIXTURE_DIRECTORY = "real-samples-v1"
SCHEMA_VERSION = "2"
ONTOLOGY_VERSION = "homework-ontology/1"
ADJUDICATOR = "majunshiwoer"
ADJUDICATED_ON = "2026-12-22"

# Initial comparison thresholds used for the AI-assisted suggestions that the
# human adjudicator reviewed. They are documented here for reproducibility and
# are not labels emitted automatically at check time.
COPYING_RATIO_THRESHOLD = 0.90
COPYING_COMMON_RUN_THRESHOLD = 200
UNCERTAIN_RATIO_THRESHOLD = 0.50

RAW_SOURCES = {
    "original": "原答案.txt",
    "comparison": "对比.txt",
}

# 1-based inclusive line ranges in 原答案.txt (LF line endings).
REFERENCE_SLICES = [
    ("ref-q1-1", "original", 4, 18, "text"),
    ("ref-q1-2", "original", 21, 30, "text"),
    ("ref-q1-3", "original", 33, 43, "text"),
    ("ref-q2-1", "original", 57, 92, "code"),
    ("ref-q2-2", "original", 95, 123, "code"),
    ("ref-q2-3", "original", 126, 158, "code"),
    ("ref-q2-4", "original", 161, 179, "code"),
]

# 1-based inclusive line ranges in 对比.txt (CRLF line endings).
CANDIDATE_SLICES = [
    ("cmp-q1-1-1", "ref-q1-1", "Q1.1", "text", 4, 16),
    ("cmp-q1-1-2", "ref-q1-1", "Q1.1", "text", 18, 26),
    ("cmp-q1-1-3", "ref-q1-1", "Q1.1", "text", 28, 40),
    ("cmp-q1-2-1", "ref-q1-2", "Q1.2", "text", 43, 47),
    ("cmp-q1-2-2", "ref-q1-2", "Q1.2", "text", 50, 54),
    ("cmp-q1-2-3", "ref-q1-2", "Q1.2", "text", 57, 60),
    ("cmp-q1-3-1", "ref-q1-3", "Q1.3", "text", 63, 68),
    ("cmp-q1-3-2", "ref-q1-3", "Q1.3", "text", 71, 74),
    ("cmp-q1-3-3", "ref-q1-3", "Q1.3", "text", 77, 79),
    ("cmp-q2-1-1", "ref-q2-1", "Q2.1", "code", 96, 121),
    ("cmp-q2-1-2", "ref-q2-1", "Q2.1", "code", 124, 153),
    ("cmp-q2-2-1", "ref-q2-2", "Q2.2", "code", 156, 186),
    ("cmp-q2-2-2", "ref-q2-2", "Q2.2", "code", 188, 219),
    ("cmp-q2-2-3", "ref-q2-2", "Q2.2", "code", 221, 249),
    ("cmp-q2-3-1", "ref-q2-3", "Q2.3", "code", 254, 288),
    ("cmp-q2-3-2", "ref-q2-3", "Q2.3", "code", 290, 321),
    ("cmp-q2-4-1", "ref-q2-4", "Q2.4", "code", 325, 351),
    ("cmp-q2-4-2", "ref-q2-4", "Q2.4", "code", 353, 380),
    ("cmp-q2-4-3", "ref-q2-4", "Q2.4", "code", 382, 411),
]


def sha256_hex(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def json_bytes(value: object) -> bytes:
    return (json.dumps(value, ensure_ascii=False, indent=2) + "\n").encode("utf-8")


def exchange_bytes(exchange: dict[str, object]) -> bytes:
    """Render exchange rows compactly, matching the committed lean fixtures."""
    rows = exchange["examples"]
    assert isinstance(rows, list)
    lines = ["{", "  \"examples\": ["]
    for index, row in enumerate(rows):
        suffix = "," if index + 1 < len(rows) else ""
        lines.append("    " + json.dumps(row, ensure_ascii=False) + suffix)
    lines.extend(["  ]", "}"])
    return ("\n".join(lines) + "\n").encode("utf-8")


def slice_lines(raw: bytes, first: int, last: int) -> bytes:
    """Return the exact raw bytes of inclusive 1-based lines [first, last]."""
    lines = raw.splitlines(keepends=True)
    if not (1 <= first <= last <= len(lines)):
        raise ValueError(f"line range {first}..{last} outside 1..{len(lines)}")
    chunk = b"".join(lines[first - 1 : last])
    if not chunk.endswith((b"\n", b"\r")):
        chunk += b"\n"
    return chunk


def normalize_text(text: str) -> str:
    """Lowercase and keep only Unicode alphanumeric characters."""
    return "".join(ch for ch in text.lower() if ch.isalnum())


def strip_cpp_comments_and_space(text: str) -> str:
    no_block = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    no_line = re.sub(r"//[^\n]*", "", no_block)
    return re.sub(r"\s+", "", no_line)


def cpp_tokens(text: str) -> list[str]:
    no_block = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    no_line = re.sub(r"//[^\n]*", "", no_block)
    return re.findall(r"[A-Za-z_]\w*|\d+|[^\sA-Za-z_\d]", no_line)


def longest_common_substring_length(a: str, b: str) -> int:
    match = difflib.SequenceMatcher(None, a, b, autojunk=False).find_longest_match(
        0, len(a), 0, len(b)
    )
    return match.size


def comparison_metrics(kind: str, reference: str, candidate: str) -> dict[str, object]:
    if kind == "text":
        a = normalize_text(reference)
        b = normalize_text(candidate)
        ratio = difflib.SequenceMatcher(None, a, b, autojunk=False).ratio()
        grams_a = {a[i : i + 5] for i in range(max(0, len(a) - 4))}
        grams_b = {b[i : i + 5] for i in range(max(0, len(b) - 4))}
        union = grams_a | grams_b
        return {
            "method": "text_alnum_lowercase",
            "reference_normalized_chars": len(a),
            "candidate_normalized_chars": len(b),
            "normalized_sequence_ratio": round(ratio, 6),
            "longest_common_normalized_substring_chars": longest_common_substring_length(a, b),
            "char_5gram_jaccard": round(len(grams_a & grams_b) / len(union), 6) if union else 0.0,
            "char_5gram_containment": round(
                len(grams_a & grams_b) / min(len(grams_a), len(grams_b)), 6
            )
            if grams_a and grams_b
            else 0.0,
        }
    a = strip_cpp_comments_and_space(reference)
    b = strip_cpp_comments_and_space(candidate)
    tokens_a = cpp_tokens(reference)
    tokens_b = cpp_tokens(candidate)
    ratio = difflib.SequenceMatcher(None, a, b, autojunk=False).ratio()
    token_ratio = difflib.SequenceMatcher(None, tokens_a, tokens_b, autojunk=False).ratio()
    grams_a = {a[i : i + 5] for i in range(max(0, len(a) - 4))}
    grams_b = {b[i : i + 5] for i in range(max(0, len(b) - 4))}
    union = grams_a | grams_b
    return {
        "method": "cpp_comments_and_whitespace_stripped",
        "reference_normalized_chars": len(a),
        "candidate_normalized_chars": len(b),
        "normalized_sequence_ratio": round(ratio, 6),
        "token_sequence_ratio": round(token_ratio, 6),
        "reference_token_count": len(tokens_a),
        "candidate_token_count": len(tokens_b),
        "longest_common_normalized_substring_chars": longest_common_substring_length(a, b),
        "char_5gram_jaccard": round(len(grams_a & grams_b) / len(union), 6) if union else 0.0,
        "char_5gram_containment": round(
            len(grams_a & grams_b) / min(len(grams_a), len(grams_b)), 6
        )
        if grams_a and grams_b
        else 0.0,
    }


def classify(kind: str, metrics: dict[str, object]) -> tuple[str, str | None]:
    ratio = float(metrics["normalized_sequence_ratio"])
    common_run = int(metrics["longest_common_normalized_substring_chars"])
    if ratio >= COPYING_RATIO_THRESHOLD and common_run >= COPYING_COMMON_RUN_THRESHOLD:
        return "copying_positive", None
    if ratio >= UNCERTAIN_RATIO_THRESHOLD:
        return "uncertain", None
    if kind == "code":
        return "shared_source_negative", "CommonLibraryOrBoilerplate"
    return "unrelated_negative", None


def rationale_for(
    kind: str, label: str, hard_negative: str | None, metrics: dict[str, object]
) -> str:
    prefix = (
        f"AI-assisted initial comparison generated the suggested label and metrics; "
        f"human adjudicator {ADJUDICATOR} reviewed and confirmed this label on {ADJUDICATED_ON}. "
    )
    ratio = f"{float(metrics['normalized_sequence_ratio']):.3f}"
    run = int(metrics["longest_common_normalized_substring_chars"])
    if label == "copying_positive":
        return prefix + (
            f"Normalized sequence ratio {ratio} and longest common normalized run {run} chars "
            "meet both copying-review thresholds; this is a review cue, not proof of misconduct."
        )
    if label == "uncertain":
        if kind == "text":
            return prefix + (
                f"The two Chinese answers to the same sub-question have normalized sequence ratio {ratio} "
                f"(longest common normalized run {run} chars), above the 0.50 review threshold. "
                "The shared structure and wording may reflect the same textbook explanation, a close "
                "paraphrase, or copying; the supplied files contain no source or collaboration evidence. "
                "The confirmed adjudication keeps this pair uncertain."
            )
        return prefix + (
            f"Normalized C++ sequence ratio {ratio} (token sequence ratio "
            f"{float(metrics['token_sequence_ratio']):.3f}; longest common normalized run {run} chars) "
            "is above the 0.50 review threshold. Beyond the required class/method signature and null "
            "checks, this candidate shares algorithm structure or wording with the paired reference. "
            "The supplied files cannot distinguish independent standard solutions from copying. "
            "The confirmed adjudication keeps this pair uncertain."
        )
    if label == "shared_source_negative":
        return prefix + (
            f"Normalized C++ sequence ratio {ratio} is below the 0.50 review threshold. "
            "The observed overlap is confined to C++ interface boilerplate required by the exercise "
            "(class Solution, ListNode* rotateRight(ListNode*, int), nullptr/NULL checks and standard "
            "linked-list idioms), which is explainable by a common starter or common library idiom. "
            "No evidence beyond that boilerplate warrants copying review; hard class CommonLibraryOrBoilerplate."
        )
    return prefix + (
        f"Normalized text sequence ratio {ratio} is below the 0.50 review threshold and the longest "
        f"common normalized run is only {run} chars. Both answers explain the same textbook concepts "
        "in largely different wording; no notable verbatim overlap or contrary evidence was found."
    )


def build(source_root: Path) -> dict[str, bytes]:
    raw: dict[str, bytes] = {}
    for key, name in RAW_SOURCES.items():
        data = (source_root / name).read_bytes()
        data.decode("utf-8")
        if not data:
            raise ValueError(f"empty source: {name}")
        raw[key] = data

    refs: dict[str, dict[str, object]] = {}
    for submission_id, src, first, last, kind in REFERENCE_SLICES:
        content = slice_lines(raw[src], first, last)
        refs[submission_id] = {
            "submission_id": submission_id,
            "kind": kind,
            "content": content,
        }
    candidates: list[dict[str, object]] = []
    for submission_id, ref_id, topic, kind, first, last in CANDIDATE_SLICES:
        content = slice_lines(raw["comparison"], first, last)
        candidates.append(
            {
                "submission_id": submission_id,
                "ref_id": ref_id,
                "topic": topic,
                "kind": kind,
                "content": content,
            }
        )

    # Deterministic file numbering in ascending submission_id order.
    submissions = sorted(
        [*refs.values(), *candidates], key=lambda item: str(item["submission_id"])
    )
    content_manifest_files: list[dict[str, object]] = []
    fixture_content: dict[str, bytes] = {}
    for index, item in enumerate(submissions, 1):
        submission_id = str(item["submission_id"])
        file_id = f"real-file-{index:03d}"
        extension = "cpp" if item["kind"] == "code" else "txt"
        package_path = f"content/{submission_id}/{file_id}.{extension}"
        content = bytes(item["content"])
        digest = sha256_hex(content)
        content_manifest_files.append(
            {
                "file_id": file_id,
                "submission_id": submission_id,
                "path": package_path,
                "media_type": item["kind"],
                "language": "zh-CN",
                "content_sha256": digest,
                "byte_length": len(content),
                "synthetic": False,
            }
        )
        fixture_content[package_path] = content
        item["file_id"] = file_id
        item["sha256"] = digest
        item["byte_length"] = len(content)
    content_manifest = {"files": content_manifest_files}

    exchange_rows: list[dict[str, object]] = []
    companion: dict[str, object] = {}
    adjudications: dict[str, object] = {}
    for row_index, candidate in enumerate(candidates, 1):
        example_id = f"real-ex-{row_index:03d}"
        adjudication_id = f"real-adj-{row_index:03d}"
        ref = refs[str(candidate["ref_id"])]
        kind = str(candidate["kind"])
        reference_text = bytes(ref["content"]).decode("utf-8")
        candidate_text = bytes(candidate["content"]).decode("utf-8")
        metrics = comparison_metrics(kind, reference_text, candidate_text)
        label, hard_negative = classify(kind, metrics)
        source_group_id = f"real-group-{str(candidate['topic']).lower().replace('.', '-')}"
        exchange_rows.append(
            {
                "example_id": example_id,
                "left_id": ref["submission_id"],
                "right_id": candidate["submission_id"],
                "label": label,
                "split": "train",
                "source_group_id": source_group_id,
            }
        )
        companion[example_id] = {
            "hard_negative_class": hard_negative,
            "synthetic": False,
            "adjudication_id": adjudication_id,
        }
        spans = [
            {
                "side": side,
                "file_id": item["file_id"],
                "content_sha256": item["sha256"],
                "start_byte": 0,
                "end_byte": item["byte_length"],
            }
            for side, item in (("left", ref), ("right", candidate))
        ]
        adjudications[adjudication_id] = {
            "adjudication_id": adjudication_id,
            "definition_version": ONTOLOGY_VERSION,
            "rationale": rationale_for(kind, label, hard_negative, metrics),
            "supporting_spans": spans,
            "group_id": None,
        }
    exchange = {"examples": exchange_rows}

    artifact_payloads: dict[str, bytes] = {
        "exchange.json": exchange_bytes(exchange),
        "companion_metadata.json": json_bytes(companion),
        "adjudications.json": json_bytes(adjudications),
        "content_manifest.json": json_bytes(content_manifest),
    }
    manifest = {
        "schema_version": SCHEMA_VERSION,
        "fixture_version": FIXTURE_VERSION,
        "ontology_version": ONTOLOGY_VERSION,
        "artifact_sha256": {
            name: sha256_hex(artifact_payloads[name]) for name in sorted(artifact_payloads)
        },
    }
    files: dict[str, bytes] = {}
    files.update(artifact_payloads)
    files["manifest.json"] = json_bytes(manifest)
    files.update(fixture_content)
    return files


# SHA-256 of every committed fixture file. The new fixture is self-contained:
# raw source copies are not shipped, so `--check` validates the committed bytes
# against these pins without requiring access to the original source files.
EXPECTED_SHA256: dict[str, str] = {
    'adjudications.json': "1b4e5a3301633444d9c9a332ff19922acad9beb5d966c829c214be378f8cf0e3",
    'companion_metadata.json': "2ab87a17bfda7590593fe56afe6c5bd2248b7c558e0f19eb3c9f9d98ee0820fd",
    "content/cmp-q1-1-1/real-file-001.txt": "ceffcd72cfed1d3c8b7915d364b47d641deb9edb63b0caba6d5120eebaf4ebb4",
    "content/cmp-q1-1-2/real-file-002.txt": "63fe07e48b3ee89fb86906812cb12dbc3bdde3272e53dbb0131a0ab4a319f2a7",
    "content/cmp-q1-1-3/real-file-003.txt": "182c097267168896a17d3cce54fa9d86379837a5991c771b9f1031b1d922f7b0",
    "content/cmp-q1-2-1/real-file-004.txt": "0462bdeb07c9fa55166719320c1c6ba30b03a067253bbfa4965a34ca40efb214",
    "content/cmp-q1-2-2/real-file-005.txt": "dbf5cbe1c92f81b863f22b18bc29623acc7e365ae681620b771c1e2442e3d624",
    "content/cmp-q1-2-3/real-file-006.txt": "bbf3e9bd6225acf555617840bc88e2b92696b64f3179f64ae99b45ddd667e3b7",
    "content/cmp-q1-3-1/real-file-007.txt": "4a2258d9150b74d7d3286614f6abde587aadd8c887904249159324ea7e55de6e",
    "content/cmp-q1-3-2/real-file-008.txt": "8bd850722aec852d832c9ed166c48cac92a1e8b1bb8206f815610466abb0307e",
    "content/cmp-q1-3-3/real-file-009.txt": "ee5705d279f011b2626f8bfb0518e7c3ad09f9c59bb6ace84aec632729016f92",
    "content/cmp-q2-1-1/real-file-010.cpp": "ec517f93e38f179f0ede23c1b6c3499d273d778aa4929c83188a84293ce32338",
    "content/cmp-q2-1-2/real-file-011.cpp": "663bbedd40affd46076813fb96f9f04cb3ea7cfb92e54d528b544a20599b5c75",
    "content/cmp-q2-2-1/real-file-012.cpp": "9df1b758a217e0b50499d70b1e2efae36d42ed44fbc5ef44524fb89aedd6920b",
    "content/cmp-q2-2-2/real-file-013.cpp": "1c50f46a157371a7c2c55725b3775d66d076863e1e413e1155bd59f60e5fc04d",
    "content/cmp-q2-2-3/real-file-014.cpp": "19beb47baf642d3057f92416b72960d3aac7305938384a89bd159a3c3b613581",
    "content/cmp-q2-3-1/real-file-015.cpp": "2d7c738839e2621510ce2f033c68dac533b6637be1b4c4a0cc4f85a4dd0c8373",
    "content/cmp-q2-3-2/real-file-016.cpp": "9bbaeb3b744606ec64f383e3cc15750d378bd5ade19bb5fc9cce4ad9a7ce83b8",
    "content/cmp-q2-4-1/real-file-017.cpp": "74b61298535705913b9cf78e07d85ad4f1761b15dbfbfb6dc18e2aec44e626d3",
    "content/cmp-q2-4-2/real-file-018.cpp": "a0f907bd7fe9a0d4e38f3f91f2d7c3810ac4ff9332d1465f0654dcd3dc8d0afa",
    "content/cmp-q2-4-3/real-file-019.cpp": "dfc52d4f477bd9976f10f68b5c7af73899ebf2c2550532a8f7726fb689787bf5",
    "content/ref-q1-1/real-file-020.txt": "42a7b3336f5a7ea05a6af4a8612ee85997cbc7364e1d9f3b86c9cdb523afc8bf",
    "content/ref-q1-2/real-file-021.txt": "818d8720a07cc9b5a89832185a7891b81fcd602bb4ae7de7a24f9fa025c7d285",
    "content/ref-q1-3/real-file-022.txt": "dd5f0d7bdb8373525d44f6c2f704773a96d80d71879dbb42aec33331a63c13ce",
    "content/ref-q2-1/real-file-023.cpp": "ca7616c08f7ab9e265828773d926e8b29687fe71ee12172d79785432d471911f",
    "content/ref-q2-2/real-file-024.cpp": "48fe18d6e585dd1723d54755a43190ff6b042dc1b05ae8da9763795dad299bce",
    "content/ref-q2-3/real-file-025.cpp": "c3f90948c056d4bc395927353cebb5cd9bd74aecca676570a2ad2bb9ef39569e",
    "content/ref-q2-4/real-file-026.cpp": "b2e183afd1670c2c3467f1115cf485d22c4103084b0a4e896ac8af48587d276b",
    'content_manifest.json': "df6ef998f07d8fca169a8e4f8586967c943a36859287ef36147b66f6b2778cc8",
    'exchange.json': "5e622a8acf3ab6adde5dcef6c80346a4627ad54c3212fc55194a1891e8060d0c",
    'manifest.json': "c1ed0f051f9923233af6975529293ba07a887d1272899a4007344dda86f657b7",
}


def check_pinned(root: Path) -> list[str]:
    problems: list[str] = []
    if not root.is_dir():
        return [f"fixture directory is missing: {root}"]
    actual = {
        path.relative_to(root).as_posix(): path
        for path in root.rglob("*")
        if path.is_file()
    }
    for relative, digest in sorted(EXPECTED_SHA256.items()):
        path = actual.get(relative)
        if path is None:
            problems.append(f"missing fixture file: {relative}")
        elif sha256_hex(path.read_bytes()) != digest:
            problems.append(f"content differs from pinned generator output: {relative}")
    for relative in sorted(set(actual) - set(EXPECTED_SHA256)):
        problems.append(f"unexpected file in fixture: {relative}")
    return problems


def write_files(expected: dict[str, bytes], root: Path) -> None:
    """Write only expected new-format files, deleting stale files and empty directories."""
    if root.exists():
        for current, _directories, files in os.walk(root, topdown=False):
            directory = Path(current)
            for name in files:
                path = directory / name
                if path.relative_to(root).as_posix() not in expected:
                    path.unlink()
            if directory != root and not any(directory.iterdir()):
                directory.rmdir()
    root.mkdir(parents=True, exist_ok=True)
    for relative, content in sorted(expected.items()):
        target = root / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(content)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-dir", type=Path, default=None)
    parser.add_argument("--write", action="store_true")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    if args.write == args.check:
        parser.error("choose exactly one of --write or --check")
    repo_root = Path(__file__).resolve().parents[2]
    root = repo_root / "datasets" / "fixtures" / FIXTURE_DIRECTORY
    if args.check:
        if args.source_dir is not None:
            parser.error("--source-dir is only valid with --write")
        problems = check_pinned(root)
        if problems:
            for problem in problems:
                print(problem, file=sys.stderr)
            print(f"fixture check failed with {len(problems)} problem(s)", file=sys.stderr)
            return 1
        print(f"fixture check passed: {len(EXPECTED_SHA256)} files match pinned new-format output")
        return 0
    if args.source_dir is None:
        parser.error("--write requires --source-dir pointing at the original source files")
    expected = build(args.source_dir)
    write_files(expected, root)
    problems = check_pinned(root)
    if problems:
        for problem in problems:
            print(problem, file=sys.stderr)
        print("pinned output is stale; regenerate EXPECTED_SHA256 before committing", file=sys.stderr)
        return 1
    print(f"wrote {len(expected)} files to {root}; verified against pinned new-format output")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
