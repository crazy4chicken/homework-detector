# Synthetic code sample G1 (generated fixture content).
from __future__ import annotations
import argparse
import json
import sys


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Synthetic fixture CLI")
    parser.add_argument("input", help="path to an input file")
    parser.add_argument("--verbose", action="store_true")
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    with open(args.input, encoding="utf-8") as handle:
        payload = json.load(handle)
    if args.verbose:
        print(f"loaded {len(payload)} rows", file=sys.stderr)
    return len(payload)


if __name__ == "__main__":
    raise SystemExit(main())
