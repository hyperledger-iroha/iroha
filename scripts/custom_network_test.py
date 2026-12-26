#!/usr/bin/env python3
"""Check a disposable seven-peer localnet through block 100 without view changes.

Requires Python 3.11+, curl and the Rust toolchain. CARGO_TARGET_DIR selects
the build directory. Every run uses fresh keys and its own private directory.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
from pathlib import Path
import subprocess
import tempfile
import time
import tomllib
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
PEERS = 7
TX_INTERVAL = 0.5
TARGET_BLOCKS = 100
STALL_TIMEOUT = 20


def read_status(url: str) -> tuple[int, int]:
    request = urllib.request.Request(url, headers={"Accept": "application/json"})
    with urllib.request.urlopen(request, timeout=2) as response:
        status = json.load(response)
    return int(status["blocks"]), int(status["view_changes"])


def monitor_network(client: Path, cli: Path) -> None:
    # Use the selected port even when the requested range was occupied.
    url = tomllib.loads(client.read_text())["torii_url"].rstrip("/") + "/status"
    height, initial_view = read_status(url)
    last_progress = time.monotonic()
    while height < TARGET_BLOCKS:
        subprocess.run(
            [str(cli), "--config", str(client), "--fee-payer", "authority",
             "tx", "ping", "--msg", f"ping-{time.time_ns()}", "--no-wait"],
            timeout=STALL_TIMEOUT, check=True,
        )
        time.sleep(TX_INTERVAL)
        current, view = read_status(url)
        if view > initial_view:
            raise RuntimeError(f"view increased from {initial_view} to {view}")
        if current > height:
            height = current
            last_progress = time.monotonic()
            print(f"Height {height}, view {view}")
        elif time.monotonic() - last_progress > STALL_TIMEOUT:
            raise RuntimeError(f"no progress beyond block {height} for {STALL_TIMEOUT}s")


def main() -> None:
    argparse.ArgumentParser(description=__doc__).parse_args()
    target = ROOT / (os.environ.get("CARGO_TARGET_DIR") or "target")
    cli = ROOT / (os.environ.get("IROHA_BIN") or target / "debug/iroha")
    temporary = Path(tempfile.mkdtemp(prefix="iroha-localnet-check-"))
    bundle = temporary / "network"
    try:
        subprocess.run(
            [str(ROOT / "scripts/deploy_localnet.sh"), "--peers", str(PEERS),
             "--out-dir", str(bundle), "--block-cadence-ms", "4000"],
            cwd=ROOT, check=True,
        )
        try:
            monitor_network(bundle / "client.toml", cli)
        finally:
            subprocess.run(["bash", str(bundle / "stop.sh")], check=True)
    finally:
        if any(bundle.glob("peer*.pid")):
            print(f"Retained localnet with outstanding validator pidfiles at {bundle}")
        else:
            shutil.rmtree(temporary)


if __name__ == "__main__":
    main()
