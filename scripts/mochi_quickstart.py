#!/usr/bin/env python3
"""Time 20 fresh desktop starts using a release GUI test and matching native runtime.

Requires Python 3.11+, the release test executable from cargo test --no-run
and the directory containing the matching release kagami and iroha3d binaries.
Each run creates a private temporary workspace. CPU load is opt-in. No environment
variables are required. The output CSV must be a new file.
"""

from __future__ import annotations

import argparse
import csv
import multiprocessing
import os
from pathlib import Path
import re
import subprocess
import zlib

if __package__:
    from .devex_native import check_test
else:
    from devex_native import check_test


CASE = "gui::preview_tests::time_fresh_desktop_quickstart"
COUNT = 20
LIMIT_US = 10_000_000
DESKTOP = ("workspace", "quickstart_outcome", "ledger_observed",
           "four_latest_blocks", "restart_outcome")
STAGES = ("node_inputs", "genesis_executed_and_signed", "generation_synced",
          "daemon_preflight", "programs_verified", "validators_spawned",
          "validator_listeners", "genesis_on_all_peers",
          "readiness_submitted_and_confirmed", "proof_complete")


def cpu_load(stop, started):
    """Keep a core runnable until the campaign finishes or the parent disappears."""
    block = bytes(256 * 1024)
    started.set()
    while not stop.is_set() and multiprocessing.parent_process().is_alive():
        for _ in range(64):
            zlib.crc32(block)


def measurement(output: str, code: int) -> dict:
    """Extract only closed timing fields, retaining failures without private logs."""
    stops = re.findall(r"MOCHI_LIVE_STOPPED phase=(\w+) running_peers=(\d+)", output)
    row = {"result": "failed", "stopped": int(len(stops) == 1 and stops[0][1] == "0")}
    for phase in DESKTOP + STAGES:
        field = "elapsed_us" if phase in DESKTOP else "duration_us"
        matches = re.findall(rf"\bphase={phase} {field}=(\d+)\b", output)
        if len(matches) == 1:
            row[phase + "_us"] = int(matches[0])
    if code != 0:
        return row
    check_test(CASE, output)
    if any(phase + "_us" not in row for phase in DESKTOP + STAGES):
        raise ValueError("missing or duplicate desktop timing")
    ready = row["quickstart_outcome_us"]
    if not 0 < ready <= row["ledger_observed_us"] <= row["four_latest_blocks_us"]:
        raise ValueError("inconsistent desktop timing")
    for phase in ("quickstart_outcome", "restart_outcome"):
        if not re.search(rf"phase={phase} elapsed_us=\d+ ready=true\b", output):
            raise ValueError("missing Ready observation")
    row["result"] = "pass" if ready < LIMIT_US else "late"
    return row


def campaign(test: Path, runtime: Path, out, workers: list) -> int:
    """Use a fresh process for every ordinal. Never replace a failed observation."""
    env = dict(os.environ, MOCHI_PREVIEW_RUNTIME=str(runtime.resolve(strict=True)))
    env.pop("MOCHI_PREVIEW_STARTUP_TIMEOUT_SECS", None)
    command = [str(test.resolve(strict=True)), CASE, "--exact", "--ignored",
               "--nocapture", "--test-threads=1", "--color=never", "--format=pretty"]
    fields = ["run", "workers", "load_1m", "result", "stopped"]
    fields.extend(phase + "_us" for phase in DESKTOP + STAGES)
    table = csv.DictWriter(out, fieldnames=fields)
    table.writeheader()
    times = []
    for number in range(1, COUNT + 1):
        load = round(os.getloadavg()[0], 2) if hasattr(os, "getloadavg") else ""
        child = subprocess.run(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               env=env, text=True, errors="replace")
        try:
            row = measurement(child.stdout, child.returncode)
        except ValueError:
            # Even a changed test transcript consumes its ordinal. Retain
            # safe numeric fields, and keep private diagnostics out of CSV.
            row = measurement(child.stdout, 1)
            row["result"] = "invalid"
        table.writerow(dict(run=number, workers=len(workers), load_1m=load, **row))
        out.flush()
        elapsed = row.get("quickstart_outcome_us")
        print(f"{number:02d} {row['result']} quickstart_us={elapsed} load_1m={load}", flush=True)
        if not row["stopped"] or any(not p.is_alive() for p in workers):
            raise RuntimeError("unconfirmed shutdown or interrupted load, stopping campaign")
        if row["result"] == "pass":
            times.append(elapsed)
    if len(times) != COUNT:
        print(f"{len(times)}/{COUNT} starts under {LIMIT_US / 1e6:g} seconds")
        return 1
    times.sort()
    print(f"{COUNT}/{COUNT} passed  p95={times[18] / 1e6:.3f}s  max={times[-1] / 1e6:.3f}s")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test", type=Path, required=True, help="release mochi GUI test binary")
    parser.add_argument("--runtime", type=Path, required=True, help="release runtime directory")
    parser.add_argument("--out", type=Path, required=True, help="new results CSV")
    parser.add_argument("--load-workers", type=int, default=0, help="busy CPU workers, default 0")
    args = parser.parse_args()
    if not 0 <= args.load_workers <= (os.cpu_count() or 1):
        parser.error("load workers must be between zero and the logical CPU count")
    ctx = multiprocessing.get_context("spawn")
    stop = ctx.Event()
    workers = []
    with args.out.open("x", encoding="utf-8", newline="") as out:
        try:
            for _ in range(args.load_workers):
                started = ctx.Event()
                worker = ctx.Process(target=cpu_load, args=(stop, started))
                worker.start()
                workers.append(worker)
                if not started.wait(30):
                    raise RuntimeError("CPU load worker did not start")
            return campaign(args.test, args.runtime, out, workers)
        finally:
            stop.set()
            for worker in workers:
                worker.join()


if __name__ == "__main__":
    raise SystemExit(main())
