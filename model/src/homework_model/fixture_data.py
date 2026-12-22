"""Deterministic synthetic development fixture for the standalone debug entry.

The fixture is entirely synthetic, carries no locked-test or real student
content, and exists only to exercise the public library functions.
"""

from __future__ import annotations

from hashlib import sha256
from typing import Any

__all__ = [
    "FIXTURE_ID",
    "FIXTURE_SCHEMA",
    "build_development_fixture",
]

FIXTURE_SCHEMA = "homework-model.debug-fixture/1"
FIXTURE_ID = "synthetic-development-v1"
TOLERANCE = {"cosine": 1e-6, "score": 1e-6, "probability": 1e-6}

_TEXT: dict[str, tuple[str, str]] = {
    "s01": ("code", "def total_score(values):\n    result = 0\n    for value in values:\n        result += value * 2\n    return result\n"),
    "s02": ("code", "def total_score(items):\n  result = 0\n  for item in items:\n      result += item * 2\n  return result\n"),
    "s03": ("code", "def total_score(entries):\n    result = 0\n    for entry in entries:\n        result += entry * 2\n    return result\n"),
    "s04": ("code", "def reverse_words(sentence):\n    words = sentence.split()\n    return \" \".join(reversed(words))\n"),
    "s05": ("code", "def fib(n):\n    a, b = 0, 1\n    for _ in range(n):\n        a, b = b, a + b\n    return a\n"),
    "s06": ("text", "The quick brown fox jumps over the lazy dog near the quiet river while the sun sets behind the hills."),
    "s07": ("text", "The quick brown fox jumps over the lazy dog near the quiet river while the sun slowly sets behind the green hills."),
    "s08": ("text", "A mathematical proof depends on clear definitions and carefully justified steps in every lemma."),
    "s09": ("text", "Project submission template: introduction, methodology, results, discussion, conclusion, references. All sections must be completed."),
    "s10": ("text", "Project submission template: introduction, methodology, results, discussion, conclusion, references. All sections must be filled out."),
    "s11": ("text", "Group worksheet answer: photosynthesis converts light energy into chemical energy stored in glucose."),
    "s12": ("text", "Group worksheet answer: photosynthesis converts light energy into chemical energy that is stored in glucose."),
    "s13": ("text", "Quarterly revenue increased by eight percent due to stronger summer sales in the northern region."),
    "s14": ("text", "Water boils at one hundred degrees Celsius at standard atmospheric pressure."),
    "s15": ("text", "The museum will open a new exhibition about ancient ceramics next spring."),
    "s16": ("text", "Machine learning models require representative data and careful evaluation before deployment."),
    "s17": ("text", "A balanced diet includes vegetables, fruit, whole grains, and adequate protein."),
    "s18": ("text", "The spacecraft completed its orbit around Mars and transmitted images to Earth."),
    "s19": ("text", "Volunteers cleaned the beach and collected more than two hundred kilograms of plastic waste."),
    "s20": ("text", "The city council approved a plan to build a new public library near the central station."),
    "s21": ("text", "Renewable energy sources such as wind and solar reduce dependence on fossil fuels."),
    "s22": ("text", "Good software documentation explains the purpose, usage, and limitations of each interface."),
    "s23": ("code", "def mean_price(prices):\n    total = sum(prices)\n    return total / len(prices) if prices else 0\n"),
    "s24": ("code", "def mean_price(prices):\n    total = sum(prices)\n    if not prices:\n        return 0\n    return total / len(prices)\n"),
    "s25": ("code", "def is_palindrome(word):\n    return word == word[::-1]\n"),
    "s26": ("code", "def sort_names(names):\n    cleaned = [name.strip().title() for name in names]\n    cleaned.sort()\n    return cleaned\n"),
    "s27": ("code", "def sort_names(values):\n    cleaned = [value.strip().title() for value in values]\n    cleaned.sort()\n    return cleaned\n"),
    "s28": ("code", "def even_numbers(values):\n    return [value for value in values if value % 2 == 0]\n"),
    "s29": ("text", "Database indexes speed up lookup queries by organizing records in a balanced tree structure."),
    "s30": ("text", "Database indexes speed up lookup queries by organizing records in a balanced tree layout."),
    "s31": ("code", "def count_words(text):\n    counts = {}\n    for word in text.split():\n        counts[word] = counts.get(word, 0) + 1\n    return counts\n"),
    "s32": ("code", "def count_words(document):\n    counts = {}\n    for token in document.split():\n        counts[token] = counts.get(token, 0) + 1\n    return counts\n"),
    "s33": ("code", "def word_lengths(sentence):\n    return [len(word) for word in sentence.split()]\n"),
    "s34": ("code", "def word_lengths(sentence):\n    lengths = []\n    for word in sentence.split():\n        lengths.append(len(word))\n    return lengths\n"),
    "s35": ("text", "Students should cite every external source and distinguish their own analysis from quoted material."),
    "s36": ("text", "Students should cite every external source and clearly distinguish their own analysis from quoted material."),
    "s37": ("text", "Glaciers retreat when melting exceeds snowfall accumulation over many consecutive years."),
    "s38": ("text", "Glaciers retreat when melting exceeds snowfall accumulation across many consecutive years."),
}

# (example_id, left_id, right_id, label, split, source_group_id)
_EXAMPLES: tuple[tuple[str, str, str, str, str, str], ...] = (
    ("t01", "s01", "s02", "copying_positive", "train", "cluster-code-loop-a"),
    ("t02", "s02", "s03", "copying_positive", "train", "cluster-code-loop-a"),
    ("t03", "s01", "s04", "unrelated_negative", "train", "unit-t03"),
    ("t04", "s05", "s13", "unrelated_negative", "train", "unit-t04"),
    ("t05", "s09", "s10", "shared_source_negative", "train", "unit-t05"),
    ("t06", "s11", "s12", "permitted_collaboration_negative", "train", "unit-t06"),
    ("t07", "s06", "s07", "copying_positive", "train", "cluster-text-fox"),
    ("t08", "s06", "s08", "unrelated_negative", "train", "unit-t08"),
    ("t09", "s11", "s14", "unrelated_negative", "train", "unit-t09"),
    ("t10", "s03", "s05", "unrelated_negative", "train", "unit-t10"),
    ("c01", "s23", "s24", "copying_positive", "calibration", "cal-g1"),
    ("c02", "s23", "s25", "unrelated_negative", "calibration", "cal-g1"),
    ("c03", "s26", "s27", "copying_positive", "calibration", "cal-g2"),
    ("c04", "s26", "s05", "unrelated_negative", "calibration", "cal-g2"),
    ("c05", "s29", "s30", "copying_positive", "calibration", "cal-g3"),
    ("c06", "s29", "s08", "unrelated_negative", "calibration", "cal-g3"),
    ("c07", "s31", "s32", "copying_positive", "calibration", "cal-g4"),
    ("c08", "s31", "s04", "unrelated_negative", "calibration", "cal-g4"),
    ("c09", "s09", "s10", "shared_source_negative", "calibration", "cal-g4"),
    ("c10", "s11", "s12", "permitted_collaboration_negative", "calibration", "cal-g4"),
    ("c11", "s13", "s14", "unrelated_negative", "calibration", "cal-g1"),
    ("c12", "s15", "s16", "unrelated_negative", "calibration", "cal-g2"),
    ("e01", "s33", "s34", "copying_positive", "test", "test-g1"),
    ("e02", "s33", "s14", "unrelated_negative", "test", "test-g1"),
    ("e03", "s09", "s10", "shared_source_negative", "test", "test-g2"),
    ("e04", "s15", "s17", "unrelated_negative", "test", "test-g2"),
    ("e05", "s35", "s36", "copying_positive", "test", "test-g3"),
    ("e06", "s18", "s19", "unrelated_negative", "test", "test-g3"),
    ("e07", "s20", "s21", "uncertain", "test", "test-g4"),
    ("e08", "s11", "s12", "permitted_collaboration_negative", "test", "test-g4"),
    ("e09", "s06", "s07", "copying_positive", "test", "test-g4"),
    ("e10", "s20", "s22", "unrelated_negative", "test", "test-g4"),
)

_HARD_NEGATIVE_BY_LABEL = {
    "shared_source_negative": "StarterFileOrTemplate",
    "permitted_collaboration_negative": "PermittedGroupWork",
}

_EVIDENCE_PHRASES: dict[str, str] = {
    "e01": "def word_lengths(sentence):",
    "e05": "cite every external source",
}


def _pair_modality(left: str, right: str) -> str:
    left_type = _TEXT[left][0]
    right_type = _TEXT[right][0]
    return left_type if left_type == right_type else "mixed"


def _length_bucket(left: str, right: str) -> str:
    longest = max(len(_TEXT[left][1]), len(_TEXT[right][1]))
    if longest <= 80:
        return "short"
    if longest <= 180:
        return "medium"
    return "long"


def _content_hash(data: bytes) -> str:
    return sha256(data).hexdigest()


def _build_evidence() -> dict[str, Any]:
    by_example = {item[0]: item for item in _EXAMPLES}
    gold: dict[str, list[dict[str, Any]]] = {}
    predicted: dict[str, list[dict[str, Any]]] = {}
    for example_id, phrase in _EVIDENCE_PHRASES.items():
        _, left_id, right_id, _, _, _ = by_example[example_id]
        gold_spans: list[dict[str, Any]] = []
        predicted_spans: list[dict[str, Any]] = []
        for side, submission_id in (("left", left_id), ("right", right_id)):
            data = _TEXT[submission_id][1].encode("utf-8")
            needle = phrase.encode("utf-8")
            start = data.find(needle)
            if start < 0:
                raise AssertionError(f"fixture evidence phrase missing for {example_id} {side}")
            end = start + len(needle)
            gold_spans.append(
                {"side": side, "start": start, "end": end, "content_hash": _content_hash(data), "file_id": submission_id}
            )
            predicted_spans.append(
                {"side": side, "start": start, "end": end, "content_hash": _content_hash(data), "file_id": submission_id}
            )
        gold[example_id] = gold_spans
        predicted[example_id] = predicted_spans
    return {"gold_spans": gold, "predicted_spans": predicted}


def build_development_fixture() -> dict[str, Any]:
    """Return the deterministic synthetic development fixture (before expectations)."""
    examples = []
    companion_metadata: dict[str, dict[str, Any]] = {}
    strata: dict[str, dict[str, str]] = {}
    assignments: dict[str, str] = {}
    calibration_parts: dict[str, str] = {}
    for example_id, left_id, right_id, label, split, group in _EXAMPLES:
        examples.append(
            {
                "example_id": example_id,
                "left_id": left_id,
                "right_id": right_id,
                "label": label,
                "split": split,
                "source_group_id": group,
            }
        )
        companion_metadata[example_id] = {
            "hard_negative_class": _HARD_NEGATIVE_BY_LABEL.get(label),
            "synthetic": True,
            "adjudication_id": f"adj-{example_id}",
            "component_id": group,
        }
        modality = _pair_modality(left_id, right_id)
        strata[example_id] = {
            "modality": modality,
            "language": "en",
            "length": _length_bucket(left_id, right_id),
            "cohort_size": "small" if modality == "text" else "large",
            "assignment_family": "writing" if modality == "text" else "programming",
        }
        assignments[example_id] = (
            "synthetic-assignment-writing" if modality == "text" else "synthetic-assignment-programming"
        )
        if split == "calibration":
            # Deterministic group-disjoint fit/check partition for the synthetic unit fixture.
            calibration_parts[example_id] = "fit" if group in ("cal-g1", "cal-g2") else "check"
    evidence = _build_evidence()
    return {
        "schema": FIXTURE_SCHEMA,
        "fixture_id": FIXTURE_ID,
        "synthetic": True,
        "description": (
            "Deterministic synthetic development fixture. No real student content, "
            "no locked-test data, no authorized dataset claim."
        ),
        "tolerance": dict(TOLERANCE),
        "submissions": {
            submission_id: {"media_type": media_type, "text": text}
            for submission_id, (media_type, text) in sorted(_TEXT.items())
        },
        "examples": examples,
        "companion_metadata": companion_metadata,
        "strata": strata,
        "assignments": assignments,
        "calibration_parts": calibration_parts,
        "evidence": evidence,
        "split_proof": {
            "kind": "synthetic-fixture",
            "note": "not a real custody record; synthetic development fixture only",
        },
        "expected": {},
    }
