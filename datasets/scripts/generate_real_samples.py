#!/usr/bin/env python3
"""Build the real-samples-v1 development fixture from the two supplied files.

The source files contain real answers to two data-structure exercises.  This
script only slices, hashes, compares, and formats them.  Its labels are a
provisional automated review by an AI coding agent; they are NOT human
adjudications and must not be presented as such.

Usage (from the repository root):
  python datasets/scripts/generate_real_samples.py --source-dir D:/qq/files --write
  python datasets/scripts/generate_real_samples.py --check
"""

from __future__ import annotations

import argparse
import difflib
import hashlib
import json
import re
import sys
from collections import Counter
from pathlib import Path

FIXTURE_ID = "real-homework-samples-v1"
FIXTURE_VERSION = "1.0.0"
FIXTURE_DIRECTORY = "real-samples-v1"
ONTOLOGY_VERSION = "homework-ontology/1"
REVIEW_DATE = "2026-12-22"
ADJUDICATOR = "ai-coding-agent-provisional-review"
GENERATOR_NAME = "homework-datasets/real-samples-importer/1"
GENERATOR_SOURCE_RELATIVE = "datasets/scripts/generate_real_samples.py"
COMMAND = "python datasets/scripts/generate_real_samples.py --check"

LABEL_VALUES = [
    "copying_positive",
    "shared_source_negative",
    "permitted_collaboration_negative",
    "unrelated_negative",
    "uncertain",
]
HARD_NEGATIVE_VALUES = [
    "StarterFileOrTemplate",
    "CommonLibraryOrBoilerplate",
    "CitedOrLicensedMaterial",
    "PermittedGroupWork",
    "PriorYearAuthorizedReuse",
    "GeneratedCode",
]

# Provisional review thresholds.  A copying_positive requires both a very high
# full-answer normalized similarity and a long verbatim normalized run; no pair
# in these files meets both.  Mid-range overlap stays uncertain.  Low-overlap
# text is unrelated; low-overlap code shares the required C++ API boilerplate.
COPYING_RATIO_THRESHOLD = 0.90
COPYING_COMMON_RUN_THRESHOLD = 200
UNCERTAIN_RATIO_THRESHOLD = 0.50

RAW_SOURCES = {
    "original": ("原答案.txt", "source/original-answer.txt"),
    "comparison": ("对比.txt", "source/comparison-answer.txt"),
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
# Each candidate is paired with the reference of the same sub-question/number.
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
        "Provisional automated comparison by an AI coding agent at the user's direction; "
        "this is not a human adjudication. "
    )
    ratio = f"{float(metrics['normalized_sequence_ratio']):.3f}"
    run = int(metrics["longest_common_normalized_substring_chars"])
    if label == "copying_positive":
        return prefix + (
            f"Normalized sequence ratio {ratio} and longest common normalized run {run} chars "
            "meet both copying-review thresholds; refer to a human reviewer before any action."
        )
    if label == "uncertain":
        if kind == "text":
            return prefix + (
                f"The two Chinese answers to the same sub-question have normalized sequence ratio {ratio} "
                f"(longest common normalized run {run} chars), above the 0.50 review threshold. "
                "The shared structure and wording may reflect the same textbook explanation, a close "
                "paraphrase, or copying; the supplied files contain no source or collaboration evidence. "
                "Keep uncertain pending human review."
            )
        return prefix + (
            f"Normalized C++ sequence ratio {ratio} (token sequence ratio "
            f"{float(metrics['token_sequence_ratio']):.3f}; longest common normalized run {run} chars) "
            "is above the 0.50 review threshold. Beyond the required class/method signature and null "
            "checks, this candidate shares algorithm structure or wording with the paired reference. "
            "The supplied files cannot distinguish independent standard solutions from copying. "
            "Keep uncertain pending human review."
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


def length_regime(kind: str, text: str) -> str:
    if kind == "code":
        return "long"
    chars = len(text)
    if chars <= 250:
        return "short"
    if chars <= 400:
        return "medium"
    return "long"


def strata_for(kind: str, text: str) -> dict[str, str]:
    return {
        "modality": kind,
        "language": "zh-CN",
        "length_regime": length_regime(kind, text),
        # The two supplied files do not disclose cohort size or assignment metadata.
        "cohort_size_regime": "unknown",
        "group_size_regime": "pair",
        "assignment_family": "programming" if kind == "code" else "short_answer",
    }


def build(source_root: Path) -> dict[str, bytes]:
    raw: dict[str, bytes] = {}
    for key, (name, package_path) in RAW_SOURCES.items():
        original_name = source_root / name
        packaged_name = source_root / Path(package_path).name
        raw[key] = (
            original_name.read_bytes()
            if original_name.is_file()
            else packaged_name.read_bytes()
        )
    for key, data in raw.items():
        data.decode("utf-8")
        if not data:
            raise ValueError(f"empty source: {RAW_SOURCES[key][0]}")
    refs: dict[str, dict[str, object]] = {}
    for submission_id, src, first, last, kind in REFERENCE_SLICES:
        content = slice_lines(raw[src], first, last)
        refs[submission_id] = {
            "submission_id": submission_id,
            "kind": kind,
            "content": content,
            "source_key": src,
            "lines": [first, last],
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
                "source_key": "comparison",
                "lines": [first, last],
            }
        )
    # Deterministic file numbering in ascending submission_id order.
    submissions = sorted(
        [*refs.values(), *candidates], key=lambda item: str(item["submission_id"])
    )
    file_by_submission: dict[str, dict[str, object]] = {}
    content_manifest_files: list[dict[str, object]] = []
    original_files: dict[str, bytes] = {}
    for index, item in enumerate(submissions, 1):
        submission_id = str(item["submission_id"])
        file_id = f"real-file-{index:03d}"
        extension = "cpp" if item["kind"] == "code" else "txt"
        package_path = f"content/{submission_id}/{file_id}.{extension}"
        content = bytes(item["content"])
        digest = sha256_hex(content)
        descriptor = {
            "file_id": file_id,
            "submission_id": submission_id,
            "path": package_path,
            "media_type": item["kind"],
            "language": "zh-CN",
            "content_sha256": digest,
            "byte_length": len(content),
            "synthetic": False,
        }
        file_by_submission[submission_id] = descriptor
        content_manifest_files.append(descriptor)
        original_files[package_path] = content
        item["file_id"] = file_id
        item["package_path"] = package_path
        item["sha256"] = digest
        item["byte_length"] = len(content)
    content_manifest = {"files": content_manifest_files}

    exchange_rows: list[dict[str, object]] = []
    companion: dict[str, object] = {}
    adjudications: dict[str, object] = {}
    strata: dict[str, object] = {}
    similarity_pairs: list[dict[str, object]] = []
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
        spans = []
        for side, item in (("left", ref), ("right", candidate)):
            spans.append(
                {
                    "side": side,
                    "file_id": item["file_id"],
                    "content_sha256": item["sha256"],
                    "start_byte": 0,
                    "end_byte": item["byte_length"],
                }
            )
        adj = {
            "adjudication_id": adjudication_id,
            "adjudicator": ADJUDICATOR,
            "adjudicated_on": REVIEW_DATE,
            "definition_version": ONTOLOGY_VERSION,
            "rationale": rationale_for(kind, label, hard_negative, metrics),
            "supporting_spans": spans,
            "group_id": None,
        }
        adjudications[adjudication_id] = adj
        strata[example_id] = strata_for(kind, candidate_text)
        similarity_pairs.append(
            {
                "example_id": example_id,
                "paired_reference_id": ref["submission_id"],
                "candidate_id": candidate["submission_id"],
                "topic": candidate["topic"],
                "label": label,
                "hard_negative_class": hard_negative,
                "metrics": metrics,
            }
        )
    exchange = {"examples": exchange_rows}

    label_counts = Counter(str(row["label"]) for row in exchange_rows)
    hard_counts = Counter(
        str(companion[str(row["example_id"])]["hard_negative_class"] or "none")  # type: ignore[index]
        for row in exchange_rows
    )
    by_modality = Counter(str(value["modality"]) for value in strata.values())  # type: ignore[index]
    by_language = Counter(str(value["language"]) for value in strata.values())  # type: ignore[index]
    by_length = Counter(str(value["length_regime"]) for value in strata.values())  # type: ignore[index]
    by_cohort = Counter(
        str(value["cohort_size_regime"]) for value in strata.values()  # type: ignore[index]
    )
    by_group = Counter(
        str(value["group_size_regime"]) for value in strata.values()  # type: ignore[index]
    )
    by_family = Counter(
        str(value["assignment_family"]) for value in strata.values()  # type: ignore[index]
    )
    artifact_sha: dict[str, str] = {}
    artifact_payloads = {
        "exchange.json": json_bytes(exchange),
        "companion_metadata.json": json_bytes(companion),
        "adjudications.json": json_bytes(adjudications),
        "content_manifest.json": json_bytes(content_manifest),
        "strata.json": json_bytes(strata),
    }
    for name, payload in artifact_payloads.items():
        artifact_sha[name] = sha256_hex(payload)
    checksum_note = (
        "SHA-256 over the exact bytes of this fixture file. Content is real, "
        "but labels are provisional automated review by an AI coding agent, not human adjudications."
    )
    artifact_sha["checksum_note"] = checksum_note

    generator_source = Path(__file__).read_bytes()
    manifest = {
        "fixture_id": FIXTURE_ID,
        "fixture_version": FIXTURE_VERSION,
        "fixture_directory": FIXTURE_DIRECTORY,
        "status": "provisional-agent-review",
        "synthetic": False,
        "real_content": True,
        "real_content_note": (
            "Unmodified excerpts from two user-supplied real answer files. "
            "No answer text was generated or rewritten by the importer. "
            "This is a development fixture, not a canonical locked package or acceptance evidence."
        ),
        "annotation_provenance": {
            "adjudicator": ADJUDICATOR,
            "adjudicated_on": REVIEW_DATE,
            "human_adjudication": False,
            "description": (
                "Labels and similarity measurements were produced by an AI coding agent comparing "
                "each candidate with the reference of the same sub-question/number, at the user's "
                "explicit direction. No human adjudication has occurred. Records are provisional "
                "and must be replaced or confirmed by human review before formal use."
            ),
            "thresholds": {
                "copying_positive": {
                    "normalized_sequence_ratio_at_least": COPYING_RATIO_THRESHOLD,
                    "longest_common_normalized_substring_chars_at_least": COPYING_COMMON_RUN_THRESHOLD,
                },
                "uncertain": {"normalized_sequence_ratio_at_least": UNCERTAIN_RATIO_THRESHOLD},
                "low_similarity_code": "shared_source_negative with hard_negative_class CommonLibraryOrBoilerplate",
                "low_similarity_text": "unrelated_negative",
            },
            "label_rule_note": (
                "This provisional rule was requested by the user for this fixture. It is not a "
                "replacement for the repository ontology and must never create or upgrade a label "
                "in a formally accepted dataset; copying_positive was not assigned to any pair."
            ),
        },
        "source_provenance": {
            "files": [
                {
                    "source_name": source_name,
                    "package_path": package_path,
                    "byte_length": len(raw[key]),
                    "content_sha256": sha256_hex(raw[key]),
                }
                for key, (source_name, package_path) in RAW_SOURCES.items()
            ],
            "extraction": (
                "Original answer bodies were sliced as exact LF lines 4-18, 21-30, 33-43, "
                "57-92, 95-123, 126-158 and 161-179 from 原答案.txt. Comparison candidates were "
                "sliced as exact CRLF lines 4-16, 18-26, 28-40, 43-47, 50-54, 57-60, 63-68, "
                "71-74, 77-79, 96-121, 124-153, 156-186, 188-219, 221-249, 254-288, 290-321, "
                "325-351, 353-380 and 382-411 from 对比.txt. Numbering-only lines and section "
                "separators were excluded. The unfinished starter stub and empty item '5.' were "
                "not turned into pairs. Each extracted file contains one complete answer or one "
                "complete class Solution implementation with its original line endings."
            ),
            "pairing": (
                "User-selected pairing: Q1 candidates by sub-question 1/2/3 against the original "
                "answer to the same sub-question (3+3+3=9 pairs); Q2 complete implementations by "
                "numbered section 1/2/3/4 against the original implementation with the same number "
                "(2+3+2+3=10 pairs). 19 pairs total; left is the original, right is the comparison candidate."
            ),
            "source_group_id_meaning": (
                "One group per paired reference (real-group-q1-1..3 and real-group-q2-1..4) "
                "denotes the shared reference used for comparison, not proven common authorship."
            ),
        },
        "generation_provenance": {
            "generator_name": GENERATOR_NAME,
            "generator_source": GENERATOR_SOURCE_RELATIVE,
            "generator_source_sha256": sha256_hex(generator_source),
            "command": COMMAND,
            "deterministic": True,
            "seed": None,
            "generated_on": REVIEW_DATE,
            "method": (
                "Deterministic extraction, hashing, formatting and similarity measurement over the "
                "two byte-exact real source files. Adjudication rationales are generated from the "
                "provisional label rule and measured values; answer content is never generated. "
                "Labels are provisional AI-agent comparisons and not a human adjudication."
            ),
        },
        "ontology_version": ONTOLOGY_VERSION,
        "label_values": LABEL_VALUES,
        "hard_negative_values": HARD_NEGATIVE_VALUES,
        "splits_present": ["train"],
        "split_scope_note": (
            "All rows are stage-marked train for development-only structural work. "
            "No grouped split lock, calibration partition, or test split is claimed for this fixture."
        ),
        "coverage_features": [
            "19 real answer pairs across 3 Chinese natural-language sub-questions and 4 C++ rotateRight implementations",
            "source bytes preserved from a UTF-8 LF original answer file and a UTF-8 CRLF comparison answer file",
            "provisional automated labels covering uncertain, unrelated_negative and shared_source_negative",
            "per-pair normalized similarity metrics recorded in similarity_analysis",
            "per-example strata tags with unavailable cohort and assignment metadata marked unknown/short_answer",
        ],
        "usage_restrictions": [
            "development-only provisional fixture; not M1/M2 acceptance evidence",
            "labels are AI-agent provisional review, not human adjudication; not for formal training, calibration, threshold fitting, or evaluation claims",
            "contains no copying_positive or permitted_collaboration_negative rows and covers none of those classes",
            "no locked-test data, no resolver access, and no claim that a score proves copying",
        ],
        "contents": {
            "exchange": "exchange.json",
            "companion_metadata": "companion_metadata.json",
            "adjudications": "adjudications.json",
            "content_manifest": "content_manifest.json",
            "strata": "strata.json",
            "content_root": "content",
            "source_root": "source",
            "readme": "README.md",
        },
        "similarity_analysis": {
            "scope": (
                "Each comparison candidate is measured only against its paired reference. "
                "Ratios are difflib.SequenceMatcher similarities on normalized sequences; they "
                "are analysis metadata, not model outputs or proof of misconduct."
            ),
            "text_normalization": "Unicode lowercase, keep only alphanumeric characters.",
            "code_normalization": (
                "Remove // and /* */ comments and all whitespace; token ratio uses identifiers, "
                "numbers and punctuation tokens after the same comment removal."
            ),
            "thresholds": {
                "copying_positive": {
                    "normalized_sequence_ratio_at_least": COPYING_RATIO_THRESHOLD,
                    "longest_common_normalized_substring_chars_at_least": COPYING_COMMON_RUN_THRESHOLD,
                },
                "uncertain": {"normalized_sequence_ratio_at_least": UNCERTAIN_RATIO_THRESHOLD},
            },
            "pairs": similarity_pairs,
        },
        "counts": {
            "total_examples": len(exchange_rows),
            "total_submissions": len(submissions),
            "total_content_files": len(content_manifest_files),
            "examples_by_label": {key: label_counts[key] for key in sorted(label_counts)},
            "examples_by_hard_negative_class": {
                **{name: hard_counts[name] for name in HARD_NEGATIVE_VALUES},
                "none": hard_counts["none"],
            },
            "examples_by_modality": {key: by_modality[key] for key in sorted(by_modality)},
            "examples_by_language": {key: by_language[key] for key in sorted(by_language)},
            "examples_by_length_regime": {key: by_length[key] for key in sorted(by_length)},
            "examples_by_cohort_size_regime": {key: by_cohort[key] for key in sorted(by_cohort)},
            "examples_by_group_size_regime": {key: by_group[key] for key in sorted(by_group)},
            "examples_by_assignment_family": {key: by_family[key] for key in sorted(by_family)},
        },
        "artifact_sha256": artifact_sha,
        "artifact_hash_verification": (
            "Recompute SHA-256 over the exact bytes of each named file and every content file; "
            "this manifest does not contain its own hash. Raw source hashes are in source_provenance."
        ),
    }
    files: dict[str, bytes] = {}
    for key, (_source_name, package_path) in RAW_SOURCES.items():
        files[package_path] = raw[key]
    files.update(artifact_payloads)
    files["manifest.json"] = json_bytes(manifest)
    files["README.md"] = readme_text(label_counts, hard_counts).encode("utf-8")
    files.update(original_files)
    return files


def readme_text(label_counts: Counter[str], hard_counts: Counter[str]) -> str:
    uncertain = label_counts["uncertain"]
    unrelated = label_counts["unrelated_negative"]
    shared = label_counts["shared_source_negative"]
    copying = label_counts["copying_positive"]
    collaboration = label_counts["permitted_collaboration_negative"]
    hard_used = ", ".join(
        f"`{name}` {hard_counts[name]} 对"
        for name in HARD_NEGATIVE_VALUES
        if hard_counts[name]
    )
    return f"""# {FIXTURE_DIRECTORY} —— 真实答题样本开发夹具（AI 初步对比标注）

状态：**真实内容、AI 代理初步标注、仅用于开发**。本夹具把两份真实答题文件整理到与同目录合成夹具相同的历史开发夹具格式中，便于模型侧按现有方式读取和核对。它不是正式 canonical 数据包，不能作为 M1/M2 验收证据，也不能用于正式训练、校准、阈值拟合或评估结论。

## 数据来源与整理方式

- 原始文件按字节原样保存为 `source/original-answer.txt`（原文件名 `原答案.txt`，UTF-8、LF）和 `source/comparison-answer.txt`（原文件名 `对比.txt`，UTF-8、CRLF）；完整 SHA-256 与字节长度记录在 `manifest.json` 的 `source_provenance`。
- `原答案.txt` 中提取 3 段数据结构简答题参考答案和 4 份编号 C++ `rotateRight` 参考实现，作为每对的左侧提交；未完成的 starter 桩和末尾空占位 `5.` 不生成配对。
- `对比.txt` 中提取 3 个小问共 9 份完整备选文字答案，以及 4 个编号小节共 10 份完整 C++ 实现，作为每对的右侧提交。提取时去掉仅含编号的行和分隔线；文本保留原换行字节，因此来自 `对比.txt` 的内容文件保留 CRLF。
- 共 **19 对**：Q1 的 1/2/3 小问各有 3 份候选与同小问原答案配对（9 对）；Q2 的编号 1/2/3/4 各有 2/3/2/3 份候选实现与同编号原实现配对（10 对）。共 26 份提交、26 个内容文件，每份提交一个文件。
- `source_group_id`（`real-group-q1-1` … `real-group-q2-4`）只表示比较时共用的参照答案，不声称候选之间具有共同作者或共同来源。

## 标签与相似度：代理初步审查，不是人工裁决

标注由 AI 编码代理按用户明确要求，对每对“同小问/同编号的原答案—候选答案”做文本/代码对比后生成。`adjudications.json` 的裁决者为 `{ADJUDICATOR}`，并明确不是人工裁决；所有记录都是临时的，正式使用前必须由人工复核。相似度只是分析元数据，不是模型输出，也不能证明抄袭。

每对的指标完整记录在 `manifest.json` 的 `similarity_analysis.pairs`：

- 文本：Unicode 小写后只保留字母和数字，计算 `difflib.SequenceMatcher` 序列相似度、最长公共归一化子串、5-gram Jaccard 与包含率。
- 代码：去掉 `//`、`/* */` 注释及全部空白后的字符序列相似度、标识符/数字/标点 token 序列相似度、最长公共归一化子串、5-gram 指标。
- 临时阈值：归一化序列相似度 ≥ {COPYING_RATIO_THRESHOLD:.2f} 且最长公共归一化子串 ≥ {COPYING_COMMON_RUN_THRESHOLD} 字符才标 `copying_positive`（本题没有配对满足）；≥ {UNCERTAIN_RATIO_THRESHOLD:.2f} 标 `uncertain`；低于 {UNCERTAIN_RATIO_THRESHOLD:.2f} 的文本标 `unrelated_negative`，代码标 `shared_source_negative` 且硬负类为 `CommonLibraryOrBoilerplate`（重合限于题目要求的 C++ 接口和空指针检查等通用样板）。

本夹具实际标签分布：`uncertain` {uncertain} 对、`unrelated_negative` {unrelated} 对、`shared_source_negative` {shared} 对、`copying_positive` {copying} 对、`permitted_collaboration_negative` {collaboration} 对。硬负类仅使用 {hard_used or "无"}；其余硬负类未覆盖。`uncertain` 的中文近似改写或代码结构重合原因无法仅凭两份文件确认，保留待人工复核；没有任何一对达到正例阈值，也没有把相似度当作抄袭结论。

## 文件

- `manifest.json` —— 真实内容声明、来源与提取范围、AI 标注来源与阈值、相似度分析、计数与产物哈希。
- `exchange.json` —— 仅含六字段的 exchange 行：`example_id`、`left_id`、`right_id`、`label`、`split`、`source_group_id`。全部 `synthetic = false`；`split = train` 只是开发阶段的占位标记，不代表正式分组切分或测试隔离证明。
- `companion_metadata.json` —— 按 `example_id` 索引，含 `hard_negative_class`、`synthetic`（均为 `false`）和 `adjudication_id`。
- `adjudications.json` —— AI 代理的临时裁决记录，包含裁决者、日期、定义版本、理由及两侧整文件支撑 span（原始字节区间 `[0, byte_length)`）。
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
"""


def check_expected(expected: dict[str, bytes], root: Path) -> list[str]:
    problems: list[str] = []
    if not root.is_dir():
        return [f"fixture directory is missing: {root}"]
    for relative, content in expected.items():
        path = root / relative
        if not path.is_file():
            problems.append(f"missing generated file: {relative}")
        elif path.read_bytes() != content:
            problems.append(f"content differs: {relative}")
    actual = {
        path.relative_to(root).as_posix()
        for path in root.rglob("*")
        if path.is_file()
    }
    for relative in sorted(actual - set(expected)):
        problems.append(f"unexpected file in fixture: {relative}")
    return problems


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
    if args.write:
        if args.source_dir is not None:
            source_root = args.source_dir
        else:
            source_root = root / "source"
        expected = build(source_root)
        root.mkdir(parents=True, exist_ok=True)
        for relative, content in expected.items():
            target = root / relative
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(content)
        print(f"wrote {len(expected)} files to {root}")
        return 0
    if args.source_dir is not None:
        parser.error("--source-dir is only valid with --write")
    expected = build(root / "source")
    problems = check_expected(expected, root)
    if problems:
        for problem in problems:
            print(problem, file=sys.stderr)
        print(f"fixture check failed with {len(problems)} problem(s)", file=sys.stderr)
        return 1
    print(f"fixture check passed: {len(expected)} files match the deterministic generator")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
