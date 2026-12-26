#!/usr/bin/env python3
"""Paired A/B CPU comparison of two prebuilt `transfer_pipeline_bench` binaries.

Runs binary A and binary B alternately (pair i runs A then B when i is even and B then A when it
is odd, cancelling slow drift in host load), each with the same benchmark arguments, and reads
their `--json` output. Per run and per (workload, n, phase) it takes the median process CPU of
the measured blocks; per pair it takes the difference B - A. It prints, per phase, the median
and mean paired delta (ms per block and µs per transfer), the relative change, the number of
pairs in which B was cheaper, and the exact two-sided sign-test p-value. Independently of
the selected metric, compare signed block identity and report the elapsed execution and
block budgets, with State and worker CPU where the host exposes thread snapshots.
For settled full blocks from `--one-second`, also compare execution against the default
four-validator fresh proposal hint and report how often the same block fits both budgets.
These in-process observations do not measure network finality.

Usage:
  scripts/transfer_pipeline_ab.py --a BIN_A --b BIN_B [--pairs 7] [--out DIR] [--metric M]
      [-- BENCH_ARGS...]

Each run executes under `/usr/bin/time -l`; its page faults (page-ins), page reclaims and swaps
are recorded with host swap in use (`vm.swapusage`), free memory percentage
(`kern.memorystatus_level`, as `memory_pressure` reports it) and load before and after the
run. A run with at least `--paging-flag` page faults (default 1,000) is flagged `PAGING`: under
swapping, CPU time inflates through page-in work.

The default benchmark arguments are `--sizes 2048 --reps 3 --warmup 512` (both workloads).
`--metric` selects `process_cpu_ms` (default), `thread_cpu_ms` or `wall_ms`. Every run's stdout
and JSON are kept in `--out` (default `artifacts/transfer-pipeline-ab-<timestamp>`), and the
summary is written to `summary.json` and `summary.txt` there. See
`specs/sumeragi_localnet_throughput.md`, "In-process pipeline benchmark".
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import statistics
import subprocess
import sys
import time
from collections import defaultdict
from pathlib import Path

DEFAULT_BENCH_ARGS = ["--sizes", "2048", "--reps", "3", "--warmup", "512"]
DERIVED_PREFIX = "derived:"
# Sumeragi §9.1 with the four-validator localnet defaults, independent of cadence.
FRESH_PROPOSAL_HINT_MS = min(4_000, 2_000 // 4)


def load1() -> float:
    """Return the host's one-minute load average (NaN when unavailable)."""
    try:
        return os.getloadavg()[0]
    except OSError:
        return float("nan")


def sysctl(name: str) -> str:
    """Return a sysctl value as text (empty when unavailable)."""
    try:
        return subprocess.run(["sysctl", "-n", name], capture_output=True, text=True, check=False).stdout.strip()
    except OSError:
        return ""


def host_state() -> dict:
    """Load, swap in use (MiB) and free memory percentage of the host."""
    swap = re.search(r"used = ([0-9.]+)M", sysctl("vm.swapusage"))
    level = sysctl("kern.memorystatus_level")
    return {
        "load1": load1(),
        "swap_used_mib": float(swap.group(1)) if swap else float("nan"),
        "memory_free_percent": float(level) if level.isdigit() else float("nan"),
    }


TIME_FIELDS = {
    "maximum resident set size": "max_rss_bytes",
    "page reclaims": "page_reclaims",
    "page faults": "page_faults",
    "swaps": "swaps",
    "block input operations": "block_inputs",
}


def parse_time_l(text: str) -> dict:
    """Parse the resource lines `/usr/bin/time -l` appends to a run's output."""
    out = {}
    for line in text.splitlines():
        match = re.match(r"^\s*(\d+)\s+(.+?)\s*$", line)
        if match and match.group(2) in TIME_FIELDS:
            out[TIME_FIELDS[match.group(2)]] = int(match.group(1))
    return out


def sign_test_p(wins: int, losses: int) -> float:
    """Exact two-sided binomial sign-test p-value; ties are excluded by the caller."""
    n = wins + losses
    if n == 0:
        return 1.0
    k = min(wins, losses)
    tail = sum(math.comb(n, i) for i in range(k + 1)) / 2**n
    return min(1.0, 2 * tail)


def run_medians(json_path: Path, metric: str) -> dict[tuple[str, int, str], float]:
    """Median `metric` per (workload, n, phase) over a run's measured blocks.

    Derived quantities are keyed `derived:<name>`; they exist for process CPU and wall time.
    """
    values: dict[tuple[str, int, str], list[float]] = defaultdict(list)
    for line in json_path.read_text().splitlines():
        if not line.strip():
            continue
        record = json.loads(line)
        if record.get("kind") != "block" or not record.get("measured"):
            continue
        key = (record["workload"], int(record["n"]))
        for phase, sample in record["phases"].items():
            values[key + (phase,)].append(float(sample[metric]))
        if metric in ("process_cpu_ms", "wall_ms"):
            for name, sample in record.get("derived", {}).items():
                values[key + (DERIVED_PREFIX + name,)].append(float(sample[metric]))
    return {key: statistics.median(v) for key, v in values.items()}


def transfer_budgets(pairs: list[tuple[Path, Path]]) -> list[dict]:
    """Compare identical signed workloads and count actual blocks inside each budget."""
    groups = defaultdict(list)
    identity = ("height", "workload", "rep", "measured", "n", "max_inputs", "cadence_ms", "wire_hash")
    for paths in pairs:
        runs = []
        for path in paths:
            records = (json.loads(line) for line in path.read_text().splitlines() if line.strip())
            runs.append([r for r in records if r["kind"] == "block"])
        if not runs[0] or len(runs[0]) != len(runs[1]):
            raise ValueError(f"missing or unequal block counts in {paths}")
        for a, b in zip(*runs, strict=True):
            for field in identity:
                if a[field] != b[field]:
                    raise ValueError(f"{field} differs at height {a['height']} in {paths}")
            if not a["measured"]:
                continue
            for arm, block in (("A", a), ("B", b)):
                key = (block["workload"], block["n"], block["cadence_ms"], arm)
                groups[key].append(block)

    rows = []
    for (workload, n, cadence, arm), blocks in sorted(groups.items()):
        execution = [r["phases"]["execute"] for r in blocks]
        wall = [e["wall_ms"] for e in execution]
        path = [r["derived"]["block_path"]["wall_ms"] for r in blocks]
        other = [total - elapsed for total, elapsed in zip(path, wall, strict=True)]
        state, pool = [], []
        for sample in execution:
            threads = sample["threads"]
            workers = [ms for name, ms, count in threads if name == "sumeragi-state-exec" and count == 1]
            if len(workers) == 1:
                state.append(workers[0])
                pool.append(sum(ms for name, ms, _ in threads if name.startswith("pipeline-worker-")))
        # Missing snapshots cannot establish a zero cost. Never substitute the
        # calling thread's clock for the State thread that executed the block.
        row = {
            "workload": workload, "n": n, "cadence_ms": cadence, "arm": arm,
            "blocks": len(blocks),
            "execute_us_per_transfer": statistics.median(wall) * 1000 / n,
            "state_cpu_us_per_transfer": statistics.median(state) * 1000 / n if len(state) == len(blocks) else None,
            "pool_cpu_us_per_transfer": statistics.median(pool) * 1000 / n if len(pool) == len(blocks) else None,
            "other_path_ms": statistics.median(other),
            "block_path_ms": statistics.median(path),
            "within_50us": sum(ms * 1000 <= 50 * n for ms in wall),
            "within_cadence": sum(ms <= cadence for ms in path),
            "unsettled": sum(not r["settled"] for r in blocks),
        }
        if n == 20_000 and cadence == 1_000 and all(r["max_inputs"] == n for r in blocks):
            settled = [
                (elapsed, total)
                for block, elapsed, total in zip(blocks, wall, path, strict=True)
                if block["settled"]
            ]
            row["full_block"] = {
                "settled": len(settled),
                "proposal_hint_ms": FRESH_PROPOSAL_HINT_MS,
                "max_execute_ms": max((elapsed for elapsed, _ in settled), default=None),
                "max_block_path_ms": max((total for _, total in settled), default=None),
                "within_hint": sum(elapsed <= FRESH_PROPOSAL_HINT_MS for elapsed, _ in settled),
                "within_hint_and_cadence": sum(
                    elapsed <= FRESH_PROPOSAL_HINT_MS and total <= cadence
                    for elapsed, total in settled
                ),
            }
        rows.append(row)
    if not rows:
        raise ValueError("no measured transfer blocks")
    return rows


def render_budgets(rows: list[dict]) -> str:
    """Show elapsed budgets separately from process and thread CPU comparisons."""
    lines = [
        "Measured blocks, medians and counts within each budget (in-process only)",
        "workload      n arm   wall us/tx  State CPU  pool CPU  other ms    path ms  <=50 us  cadence ms  <=cadence  unsettled",
    ]
    for row in rows:
        state, pool = row["state_cpu_us_per_transfer"], row["pool_cpu_us_per_transfer"]
        cpu = f"{state:10.2f} {pool:9.2f}" if state is not None else f"{'n/a':>10} {'n/a':>9}"
        count = row["blocks"]
        lines.append(
            f"{row['workload']:<9} {row['n']:>5} {row['arm']:>3} {row['execute_us_per_transfer']:>12.2f}"
            f" {cpu} {row['other_path_ms']:>9.2f} {row['block_path_ms']:>10.2f}"
            f" {row['within_50us']:>4}/{count:<3} {row['cadence_ms']:>10}"
            f" {row['within_cadence']:>6}/{count:<3} {row['unsettled']:>9}"
        )
    full = [row for row in rows if "full_block" in row]
    if full:
        lines.extend([
            "",
            "Settled 20,000-transfer blocks (in-process only, 1,000 ms cadence)",
            "workload  arm  settled  max exec ms  max path ms  fresh hint ms  <=hint  <=both",
        ])
    for row in full:
        stats = row["full_block"]
        count = stats["settled"]
        prefix = f"{row['workload']:<9} {row['arm']:>3} {count:>8}"
        if not count:
            lines.append(f"{prefix}   no settled blocks")
            continue
        lines.append(
            f"{prefix} {stats['max_execute_ms']:>12.2f} {stats['max_block_path_ms']:>12.2f}"
            f" {stats['proposal_hint_ms']:>14} {stats['within_hint']:>7} {stats['within_hint_and_cadence']:>7}"
        )
    return "\n".join(lines)


def run_once(binary: Path, bench_args: list[str], out: Path, label: str) -> tuple[Path, dict]:
    """Run one benchmark process under `/usr/bin/time -l`; returns (json path, host record)."""
    json_path = out / f"{label}.jsonl"
    log_path = out / f"{label}.out"
    if json_path.exists():
        json_path.unlink()
    before = host_state()
    command = [str(binary), *bench_args, "--json", str(json_path), "--label", label]
    if Path("/usr/bin/time").exists():
        command = ["/usr/bin/time", "-l", *command]
    with log_path.open("wb") as log:
        code = subprocess.call(command, stdout=log, stderr=subprocess.STDOUT)
    after = host_state()
    if code != 0:
        raise SystemExit(f"{label}: {binary} exited with {code}; see {log_path}")
    record = {"before": before, "after": after, **parse_time_l(log_path.read_text(errors="replace"))}
    return json_path, record


def summarize(
    pairs: list[tuple[dict, dict]], metric: str
) -> list[dict]:
    """Paired statistics per (workload, n, phase) present in every run."""
    keys = set(pairs[0][0])
    for a, b in pairs:
        keys &= set(a) & set(b)
    rows = []
    for key in sorted(keys, key=lambda k: (k[0], k[1], k[2].startswith(DERIVED_PREFIX), k[2])):
        workload, n, phase = key
        deltas = [b[key] - a[key] for a, b in pairs]
        a_values = [a[key] for a, _ in pairs]
        b_values = [b[key] for _, b in pairs]
        wins = sum(1 for d in deltas if d < 0)
        losses = sum(1 for d in deltas if d > 0)
        median_a = statistics.median(a_values)
        median_delta = statistics.median(deltas)
        rows.append(
            {
                "workload": workload,
                "n": n,
                "phase": phase,
                "metric": metric,
                "pairs": len(deltas),
                "a_median_ms": median_a,
                "b_median_ms": statistics.median(b_values),
                "median_delta_ms": median_delta,
                "mean_delta_ms": statistics.fmean(deltas),
                "median_delta_us_per_transfer": median_delta * 1e3 / n,
                "relative_median_delta": (median_delta / median_a) if median_a else float("nan"),
                "b_cheaper": wins,
                "b_dearer": losses,
                "ties": len(deltas) - wins - losses,
                "sign_test_p": sign_test_p(wins, losses),
                "deltas_ms": deltas,
            }
        )
    return rows


def render(rows: list[dict], loads: list[dict], a: Path, b: Path) -> str:
    """Human-readable summary table."""
    out = [
        f"A = {a}",
        f"B = {b}",
        "pair order and load1 before/after each run:",
    ]
    for load in loads:
        parts = []
        for side in ("a", "b"):
            run = load[side]
            flag = " PAGING" if run.get("paging") else ""
            parts.append(
                f"{side.upper()} load {run['before']['load1']:.0f}->{run['after']['load1']:.0f}"
                f" swap {run['before']['swap_used_mib']:.0f}->{run['after']['swap_used_mib']:.0f} MiB"
                f" free {run['before']['memory_free_percent']:.0f}%"
                f" pagefaults {run.get('page_faults', 'n/a')}{flag}"
            )
        out.append(f"  pair {load['pair']}: {load['order']}  " + " | ".join(parts))
    out.append("")
    out.append(
        f"{'workload':<9} {'n':>5} {'phase':<34} {'A ms':>9} {'B ms':>9} {'d med ms':>9} {'d mean':>9}"
        f" {'d us/tx':>8} {'rel':>7} {'B<A':>4} {'B>A':>4} {'p':>7}"
    )
    for row in rows:
        out.append(
            f"{row['workload']:<9} {row['n']:>5} {row['phase']:<34} {row['a_median_ms']:>9.2f}"
            f" {row['b_median_ms']:>9.2f} {row['median_delta_ms']:>+9.2f} {row['mean_delta_ms']:>+9.2f}"
            f" {row['median_delta_us_per_transfer']:>+8.1f} {100 * row['relative_median_delta']:>+6.1f}%"
            f" {row['b_cheaper']:>4} {row['b_dearer']:>4} {row['sign_test_p']:>7.4f}"
        )
    return "\n".join(out)


def main(argv: list[str] | None = None) -> int:
    """Command-line entry point."""
    argv = list(sys.argv[1:] if argv is None else argv)
    bench_args: list[str] = []
    if "--" in argv:
        split = argv.index("--")
        argv, bench_args = argv[:split], argv[split + 1 :]
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--a", required=True, type=Path, help="baseline benchmark binary")
    parser.add_argument("--b", required=True, type=Path, help="candidate benchmark binary")
    parser.add_argument("--pairs", type=int, default=7, help="alternating pairs (at least 7)")
    parser.add_argument("--out", type=Path, help="directory for run logs and the summary")
    parser.add_argument(
        "--paging-flag",
        type=int,
        default=1000,
        help="page faults per run from which the run is flagged PAGING",
    )
    parser.add_argument(
        "--metric",
        default="process_cpu_ms",
        choices=["process_cpu_ms", "thread_cpu_ms", "wall_ms"],
    )
    args = parser.parse_args(argv)
    if args.pairs < 7:
        parser.error("--pairs must be at least 7")
    for binary in (args.a, args.b):
        if not os.access(binary, os.X_OK):
            parser.error(f"{binary} is not an executable")
    bench_args = bench_args or DEFAULT_BENCH_ARGS
    out = args.out or Path("artifacts") / time.strftime("transfer-pipeline-ab-%Y%m%dT%H%M%S")
    out.mkdir(parents=True, exist_ok=True)
    (out / "command.json").write_text(
        json.dumps({"a": str(args.a), "b": str(args.b), "pairs": args.pairs, "bench_args": bench_args}, indent=1)
        + "\n"
    )
    pairs = []
    paths = []
    loads = []
    for pair in range(args.pairs):
        order = ["A", "B"] if pair % 2 == 0 else ["B", "A"]
        result: dict[str, tuple[Path, dict]] = {}
        for side in order:
            binary = args.a if side == "A" else args.b
            result[side] = run_once(binary, bench_args, out, f"pair{pair}-{side}")
            host = result[side][1]
            host["paging"] = host.get("page_faults", 0) >= args.paging_flag
            print(
                f"pair {pair} {side} done (load1 {host['after']['load1']:.0f},"
                f" page faults {host.get('page_faults', 'n/a')}{' PAGING' if host['paging'] else ''})",
                flush=True,
            )
        paths.append((result["A"][0], result["B"][0]))
        pairs.append(
            (run_medians(result["A"][0], args.metric), run_medians(result["B"][0], args.metric))
        )
        loads.append({"pair": pair, "order": "".join(order), "a": result["A"][1], "b": result["B"][1]})
    rows = summarize(pairs, args.metric)
    budgets = transfer_budgets(paths)
    text = render(rows, loads, args.a, args.b) + "\n\n" + render_budgets(budgets)
    print(text)
    (out / "summary.txt").write_text(text + "\n")
    summary = {"rows": rows, "loads": loads, "budgets": budgets}
    (out / "summary.json").write_text(json.dumps(summary, indent=1) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
