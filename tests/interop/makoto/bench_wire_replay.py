"""Measure certified archive verification from one checkpoint with the stock Rust and Makoto tools."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import resource
from statistics import median
import subprocess
import tempfile
import time

from check_native_peer import receipts
from check_transfer_state import stored_block


def sample(command, expected, native):
    start = resource.getrusage(resource.RUSAGE_CHILDREN)
    begin = time.monotonic()
    run = subprocess.run(command, capture_output=True, text=True, timeout=600,
                         env={**os.environ, "PATH": ""}, check=True)
    seconds = time.monotonic() - begin
    finish = resource.getrusage(resource.RUSAGE_CHILDREN)
    if native:
        result = receipts(run.stdout)
    else:
        result = [(r["height"], r["core_hash"], r["result"]) for r in json.loads(run.stdout)]
    assert result == expected
    return dict(wall_seconds=seconds, cpu_seconds=finish.ru_utime - start.ru_utime + finish.ru_stime - start.ru_stime)


def file_sha256(path):
    with path.open("rb") as original:
        return hashlib.file_digest(original, "sha256").hexdigest()


def compare(args):
    anchor = args.capture / "checkpoint.json"
    root = json.loads(anchor.read_text())
    assert root["height"] == 1
    evidence = json.loads((args.capture / "rust-kura-receipts.json").read_text())
    records = next(iter(evidence.values())) if isinstance(evidence, dict) else evidence
    expected = [(r["height"], r["core_hash"], r["result"]) for r in records if 1 < r["height"] <= args.through]
    assert len(expected) == args.through - 1
    results = {language: [] for language in ("rust", "makoto")}
    with tempfile.TemporaryDirectory(prefix="executed-wire-bench-") as directory:
        archive = Path(directory)
        size = 0
        for height in range(2, args.through + 1):
            wire = stored_block(args.capture / "canonical", height, 1)
            (archive / f"{height}.wire").write_bytes(wire)
            size += len(wire)
        stock = [args.rust, "--genesis", args.capture / "genesis.signed.nrt", "--genesis-hash", args.genesis_hash,
                 "--chain-id", args.chain, "--store", args.capture / "canonical", "--receipts", str(args.through)]
        native = [args.peer, "replay-wire", anchor, archive, str(args.through)]
        # Warm both file layouts and executables before alternating the order of fresh processes.
        for name, cmd in (("rust", stock), ("makoto", native)):
            sample(cmd, expected, name == "makoto")
        for round_no in range(args.samples):
            order = [("rust", stock), ("makoto", native)]
            for name, cmd in (reversed(order) if round_no % 2 else order):
                results[name].append(sample(cmd, expected, name == "makoto"))
    summary = {name: {measure: median(run[measure] for run in runs)
                      for measure in ("cpu_seconds", "wall_seconds")} for name, runs in results.items()}
    return dict(platform=platform.platform(), blocks=len(expected), executed_wire_bytes=size, through=args.through,
                pinned_genesis_hash=args.genesis_hash, checkpoint_sha256=hashlib.sha256(anchor.read_bytes()).hexdigest(),
                rust_sha256=file_sha256(args.rust),
                makoto_sha256=file_sha256(args.peer),
                median=summary, samples=results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--capture", type=Path, required=True)
    parser.add_argument("--peer", type=Path, required=True)
    parser.add_argument("--rust", type=Path, required=True)
    parser.add_argument("--through", type=int, required=True)
    parser.add_argument("--chain", required=True)
    parser.add_argument("--genesis-hash", required=True)
    parser.add_argument("--samples", type=int, default=7)
    arguments = parser.parse_args()
    if arguments.samples < 1:
        parser.error("at least one sample is required")
    print(json.dumps(compare(arguments), indent=2))
