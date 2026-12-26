"""Read local SDK summaries and format Prometheus textfiles with Python 3.11+.

No environment settings are needed. Only the caller's output path is written.
"""

from __future__ import annotations

import json
from collections.abc import Iterable, Mapping
from pathlib import Path


def load_summary(path: Path) -> Mapping[str, object]:
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except FileNotFoundError as exc:
        raise RuntimeError(f"summary JSON not found: {path}") from exc
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"invalid JSON in {path}: {exc}") from exc


def metric_line(name: str, labels: Mapping[str, str], value: float) -> str:
    """Preserve label order and escape values for the Prometheus text format."""

    def escape(text: str) -> str:
        return text.replace("\\", "\\\\").replace("\n", "\\n").replace('"', '\\"')

    parts = [f'{key}="{escape(str(item))}"' for key, item in labels.items()]
    suffix = "{" + ",".join(parts) + "}" if parts else ""
    return f"{name}{suffix} {value}"


def write_metrics(output: Path, lines: Iterable[str]) -> None:
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("\n".join(lines) + "\n", encoding="utf-8")
