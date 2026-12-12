#!/usr/bin/env python3
"""Require one complete 10,000-seed result for each nightly Sumeragi sweep."""

from collections import defaultdict
from pathlib import Path
import re
import sys


def check_receipt(text: str) -> None:
    """Reconcile §13.3 and the three supplementary sweeps, excluding fixed regressions."""
    expected = {"exact-quorum" if i == 37 else f"F{i}" for i in range(1, 40)}
    expected.update(("F9r", "F21+O3", "F32s"))
    observed = defaultdict(list)
    for name, passed, failed in re.findall(
        r"(?<![\w+-])(F\d+[\w+]*|exact-quorum): (\d+) seeds passed, (\d+) failed\b", text
    ):
        observed[name].append((int(passed), int(failed)))
    errors = [
        f"{name}={observed.get(name, [])}"
        for name in sorted(expected | observed.keys())
        if name not in expected or observed[name] != [(10_000, 0)]
    ]
    summaries = re.findall(r"^test result: .*$", text, re.MULTILINE)
    # The heavy idle control and the latency report are the only ignored tests.
    # Every sweep has its own libtest entry, in addition to the fixed controls.
    summary = re.match(
        r"test result: ok\. (\d+) passed; 0 failed; 2 ignored; 0 measured; \d+ filtered out\b",
        summaries[0],
    ) if len(summaries) == 1 else None
    if not summary or int(summary[1]) < len(expected):
        errors.append("expected one successful libtest summary covering every sweep and two ignores")
    if errors:
        raise SystemExit("incomplete simulator evidence: " + ", ".join(errors))
    print(f"{len(expected)} sweeps, {sum(v[0][0] for v in observed.values())} seeds passed")


if __name__ == "__main__":
    check_receipt(Path(sys.argv[1]).read_text(encoding="utf-8"))
