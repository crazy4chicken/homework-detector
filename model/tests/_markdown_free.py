"""Isolated subprocess execution for model paths that must not read Markdown."""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any

_MODEL_ROOT = Path(__file__).resolve().parents[1]

_HARNESS = """
import json
import os
import sys
from pathlib import Path


def _deny_markdown(event, args):
    if event != "open" or not args:
        return
    try:
        target = os.fspath(args[0])
    except TypeError:
        return
    if isinstance(target, bytes):
        target = target.decode("utf-8", "replace")
    if target.lower().endswith(".md"):
        raise RuntimeError("markdown read blocked: " + target)


sys.addaudithook(_deny_markdown)
"""


def run_markdown_free(script: str, *args: str | Path) -> Any:
    """Run script from the model root, failing on any Markdown file access."""
    env = os.environ.copy()
    source_root = str(_MODEL_ROOT / "src")
    existing = env.get("PYTHONPATH")
    env["PYTHONPATH"] = source_root if not existing else source_root + os.pathsep + existing
    process = subprocess.run(
        [
            sys.executable,
            "-c",
            _HARNESS + "\n" + script,
            *(str(arg) for arg in args),
        ],
        cwd=_MODEL_ROOT,
        env=env,
        capture_output=True,
        text=True,
        timeout=120,
    )
    if process.returncode != 0:
        raise AssertionError(
            f"markdown-free subprocess failed ({process.returncode}):\n"
            f"stdout: {process.stdout}\nstderr: {process.stderr}"
        )
    lines = [line for line in process.stdout.splitlines() if line.strip()]
    if not lines:
        raise AssertionError("markdown-free subprocess produced no output")
    return json.loads(lines[-1])
