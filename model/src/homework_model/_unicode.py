"""Standalone Unicode 15.1 NFKC/casefold parity with the datasets crate.

The frozen NFKD/CCC/COMPOSE/CASEFOLD tables live in ``_unicode_tables.py``
(generated from Unicode 15.1 and identical to ``datasets/src/unicode_tables.rs``).
This module never consults runtime ``unicodedata``; Python 3.11 and 3.12
therefore produce identical normalized content and near-duplicate edges.
"""

from __future__ import annotations

from ._unicode_tables import CASEFOLD, CCC, COMPOSE, NFKD

__all__ = ["casefold", "nfkc", "normalized_stripped_sequence"]

_WHITE_SPACE = frozenset(
    chr(code)
    for start, end in (
        (0x0009, 0x000D),
        (0x0020, 0x0020),
        (0x0085, 0x0085),
        (0x00A0, 0x00A0),
        (0x1680, 0x1680),
        (0x2000, 0x200A),
        (0x2028, 0x2029),
        (0x202F, 0x202F),
        (0x205F, 0x205F),
        (0x3000, 0x3000),
    )
    for code in range(start, end + 1)
)


def _nfkd_decompose(text: str, output: list[str]) -> None:
    for character in text:
        code = ord(character)
        if 0xAC00 <= code <= 0xD7A3:
            syllable = code - 0xAC00
            leading = 0x1100 + syllable // 588
            vowel = 0x1161 + (syllable % 588) // 28
            trailing = 0x11A7 + syllable % 28
            output.append(chr(leading))
            output.append(chr(vowel))
            if trailing != 0x11A7:
                output.append(chr(trailing))
            continue
        mapped = NFKD.get(code)
        if mapped is not None:
            output.extend(chr(scalar) for scalar in mapped)
        else:
            output.append(character)


def _canonical_combining_class(character: str) -> int:
    return CCC.get(ord(character), 0)


def _canonical_order(characters: list[str]) -> None:
    for index in range(1, len(characters)):
        combining_class = _canonical_combining_class(characters[index])
        if combining_class == 0:
            continue
        position = index
        while position > 0:
            previous_class = _canonical_combining_class(characters[position - 1])
            if previous_class == 0 or previous_class <= combining_class:
                break
            characters[position - 1], characters[position] = (
                characters[position],
                characters[position - 1],
            )
            position -= 1


def _compose_pair(left: str, right: str) -> str | None:
    left_code = ord(left)
    right_code = ord(right)
    if 0x1100 <= left_code <= 0x1112 and 0x1161 <= right_code <= 0x1175:
        syllable = 0xAC00 + (left_code - 0x1100) * 588 + (right_code - 0x1161) * 28
        return chr(syllable)
    if (
        0xAC00 <= left_code <= 0xD7A3
        and (left_code - 0xAC00) % 28 == 0
        and 0x11A8 <= right_code <= 0x11C2
    ):
        return chr(left_code + (right_code - 0x11A7))
    composed = COMPOSE.get((left_code, right_code))
    return chr(composed) if composed is not None else None


def _compose(characters: list[str]) -> list[str]:
    if not characters:
        return []
    output: list[str] = []
    starter_index = 0
    last_class = 0
    for character in characters:
        combining_class = _canonical_combining_class(character)
        if output and (last_class == 0 or last_class < combining_class):
            composed = _compose_pair(output[starter_index], character)
            if composed is not None:
                output[starter_index] = composed
                continue
        if combining_class == 0:
            starter_index = len(output)
            last_class = 0
        else:
            last_class = combining_class
        output.append(character)
    return output


def nfkc(text: str) -> str:
    """Return Unicode NFKC normalization using the frozen 15.1 tables."""
    decomposed: list[str] = []
    _nfkd_decompose(text, decomposed)
    _canonical_order(decomposed)
    return "".join(_compose(decomposed))


def casefold(text: str) -> str:
    """Return full default Unicode case folding using the frozen 15.1 tables."""
    output: list[str] = []
    for character in text:
        mapped = CASEFOLD.get(ord(character))
        if mapped is not None:
            output.extend(chr(scalar) for scalar in mapped)
        else:
            output.append(character)
    return "".join(output)


def normalized_stripped_sequence(text: str) -> str:
    """NFKC, full casefold, then remove every Unicode White_Space scalar."""
    return "".join(
        character
        for character in casefold(nfkc(text))
        if character not in _WHITE_SPACE
    )
