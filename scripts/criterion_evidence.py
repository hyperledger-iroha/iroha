"""Read raw Criterion 0.8.2 measurements for the Kotodama release checks."""

from __future__ import annotations

import json
import math
from pathlib import Path

CRITERION_FILES = ("benchmark.json", "estimates.json", "sample.json", "tukey.json")


class CriterionError(ValueError):
    """A raw record cannot substantiate a Criterion measurement."""


def _unique_object(pairs: list[tuple[str, object]]) -> dict[str, object]:
    result = dict(pairs)
    if len(result) != len(pairs):
        raise ValueError("duplicate JSON key")
    return result


def _finite_number(text: str) -> float:
    value = float(text)
    if not math.isfinite(value):
        raise ValueError("non-finite JSON number")
    return value


def strict_json(data: bytes) -> object:
    return json.loads(
        data.decode("utf-8"),
        object_pairs_hook=_unique_object,
        parse_float=_finite_number,
        parse_constant=_finite_number,
    )


def positive(value: object) -> float:
    if type(value) not in (int, float) or not math.isfinite(value) or value <= 0:
        raise ValueError("expected a positive finite JSON number")
    return float(value)


def estimate_median(estimates: dict) -> float:
    """Read a finite, positive median from a decoded Criterion estimate."""

    return positive(estimates["median"]["point_estimate"])


def criterion_median(benchmark: str, files: dict[str, bytes]) -> float:
    """Check one Criterion 0.8.2 workload and recompute its 100-sample median."""

    try:
        info, estimates, sample, fences = (
            strict_json(files[name]) for name in CRITERION_FILES
        )
        parts = benchmark.split("/")
        if (
            info["directory_name"] != benchmark
            or info["full_id"] != benchmark
            or [info["group_id"], info["function_id"], info["value_str"]]
            != parts + [None] * (3 - len(parts))
        ):
            raise ValueError("workload identity mismatch")
        if (
            not isinstance(fences, list)
            or len(fences) != 4
            or any(type(x) not in (float, int) for x in fences)
            or fences != sorted(fences)
        ):
            raise ValueError("invalid Tukey fences")
        mode = sample["sampling_mode"]
        iters, times = sample["iters"], sample["times"]
        if (
            mode not in ("Linear", "Flat")
            or not isinstance(iters, list)
            or not isinstance(times, list)
            or len(iters) != 100
            or len(times) != 100
        ):
            raise ValueError("expected 100 paired measurements")
        step = positive(iters[0])
        averages = []
        for i, (count, elapsed) in enumerate(zip(iters, times), 1):
            n = positive(count)
            if not n.is_integer() or n >= 2**53 or n != (i * step if mode == "Linear" else step):
                raise ValueError("invalid iteration schedule")
            averages.append(positive(elapsed) / n)
        averages.sort()
        # Criterion interpolates rank 0.5 * (n - 1) over elapsed / iterations.
        median = averages[49] + (averages[50] - averages[49]) * 0.5
        if median != estimate_median(estimates):
            raise ValueError("median disagrees with raw sample")
        return median
    except (KeyError, TypeError, ValueError, OverflowError, RecursionError) as error:
        raise CriterionError(f"invalid Criterion data for {benchmark}: {error}") from error


def read_sample(root: Path, benchmark: str, slot: str) -> dict[str, bytes]:
    """Read all four files without following symlinks within the evidence tree."""

    folder = root
    for part in (*Path(benchmark).parts, slot):
        folder /= part
        if folder.is_symlink() or not folder.is_dir():
            raise CriterionError(
                f"Criterion sample parent must be a regular, non-symlink directory: {folder}"
            )
    files = {}
    for name in CRITERION_FILES:
        path = folder / name
        if path.is_symlink() or not path.is_file():
            raise CriterionError(f"expected a regular Criterion file: {path}")
        files[name] = path.read_bytes()
    return files
