"""Generate model/src/homework_model/_unicode_tables.py from datasets/src/unicode_tables.rs."""

from __future__ import annotations

import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "datasets" / "src" / "unicode_tables.rs"
DESTINATION = ROOT / "model" / "src" / "homework_model" / "_unicode_tables.py"

_VERSION = re.compile(r"Unicode (\d+\.\d+\.\d+)")
_STATIC = re.compile(r"^pub\(crate\) static (\w+):")
_SEQUENCE_ENTRY = re.compile(r"\((0x[0-9A-Fa-f]+), &\[([^\]]*)\]\),")
_PAIR_ENTRY = re.compile(r"\((0x[0-9A-Fa-f]+), (0x[0-9A-Fa-f]+)\),")
_TRIPLE_ENTRY = re.compile(r"\((0x[0-9A-Fa-f]+), (0x[0-9A-Fa-f]+), (0x[0-9A-Fa-f]+)\),")
_HEX_SCALAR = re.compile(r"0x[0-9A-Fa-f]+")
_TABLE_NAMES = ("NFKD", "CASEFOLD", "CCC", "COMPOSE")


def _parse_source(text: str) -> tuple[str, dict[str, list[tuple[object, object]]]]:
    version_match = _VERSION.search(text)
    if version_match is None:
        raise ValueError("unicode_tables.rs is missing its Unicode version header")
    tables: dict[str, list[tuple[object, object]]] = {name: [] for name in _TABLE_NAMES}
    seen: set[str] = set()
    current: str | None = None
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if current is None:
            static = _STATIC.match(raw_line)
            if static is not None:
                name = static.group(1)
                if name not in tables:
                    raise ValueError(f"unexpected static {name}")
                if name in seen:
                    raise ValueError(f"duplicate static {name}")
                seen.add(name)
                current = name
            continue
        if line == "];":
            current = None
            continue
        if not line:
            continue
        if current in ("NFKD", "CASEFOLD"):
            match = _SEQUENCE_ENTRY.fullmatch(line)
            if match is None:
                raise ValueError(f"malformed {current} entry: {line}")
            key = int(match.group(1), 16)
            values = tuple(int(token, 16) for token in _HEX_SCALAR.findall(match.group(2)))
            if not values:
                raise ValueError(f"empty {current} mapping for U+{key:04X}")
            tables[current].append((key, values))
        elif current == "CCC":
            match = _PAIR_ENTRY.fullmatch(line)
            if match is None:
                raise ValueError(f"malformed CCC entry: {line}")
            tables[current].append((int(match.group(1), 16), int(match.group(2), 16)))
        else:
            match = _TRIPLE_ENTRY.fullmatch(line)
            if match is None:
                raise ValueError(f"malformed COMPOSE entry: {line}")
            tables[current].append(
                (
                    (int(match.group(1), 16), int(match.group(2), 16)),
                    int(match.group(3), 16),
                )
            )
    if current is not None:
        raise ValueError(f"unterminated {current} static")
    for name in _TABLE_NAMES:
        if not tables[name]:
            raise ValueError(f"missing or empty {name} static")
    for name in _TABLE_NAMES:
        keys = [key for key, _ in tables[name]]
        if len(keys) != len(set(keys)):
            raise ValueError(f"duplicate key in {name}")
        tables[name].sort(key=lambda entry: entry[0])
    return version_match.group(1), tables


def _hex(value: int) -> str:
    return f"0x{value:X}"


def _format_sequence(values: tuple[int, ...]) -> str:
    if len(values) == 1:
        return f"({_hex(values[0])},)"
    return "(" + ", ".join(_hex(value) for value in values) + ")"


def _render_table(name, annotation, entries, format_key, format_value) -> str:
    lines = [f"{name}: {annotation} = {{"]
    for key, value in entries:
        lines.append(f"    {format_key(key)}: {format_value(value)},")
    lines.append("}")
    return "\n".join(lines)


def _render(version: str, tables: dict[str, list[tuple[object, object]]]) -> str:
    sections = [
        f'"""Unicode {version} tables from datasets/src/unicode_tables.rs (generated)."""',
        f'UNICODE_VERSION = "{version}"',
        _render_table(
            "NFKD",
            "dict[int, tuple[int, ...]]",
            tables["NFKD"],
            _hex,
            _format_sequence,
        ),
        _render_table(
            "CASEFOLD",
            "dict[int, tuple[int, ...]]",
            tables["CASEFOLD"],
            _hex,
            _format_sequence,
        ),
        _render_table("CCC", "dict[int, int]", tables["CCC"], _hex, _hex),
        _render_table(
            "COMPOSE",
            "dict[tuple[int, int], int]",
            tables["COMPOSE"],
            lambda key: f"({_hex(key[0])}, {_hex(key[1])})",
            _hex,
        ),
    ]
    return "\n\n".join(sections) + "\n"


def main() -> None:
    version, tables = _parse_source(SOURCE.read_text(encoding="utf-8"))
    rendered = _render(version, tables)
    rendered.encode("ascii")
    DESTINATION.write_bytes(rendered.encode("ascii"))
    print(f"wrote {DESTINATION.relative_to(ROOT).as_posix()}")


if __name__ == "__main__":
    main()
