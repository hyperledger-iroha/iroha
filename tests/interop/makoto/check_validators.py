"""Compare a Makoto reader with a fresh four-validator Rust test chain."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT.parent / "iroha-makoto/bins/iroha3_shadow"))
import follow

CASE = "sumeragi::node::tests::history_cutover_tests::capture_pinned_first_release_history"


def compare(manifest, pin, observations):
    """Check the independent fixture pin and each observed tip against the fresh capture."""
    blocks = manifest["blocks"]
    if manifest["validators"] != 4 or [b["height"] for b in blocks] != [1, 2, 3]:
        raise ValueError("expected four validators and three blocks")
    expected = {b["height"]: bytes.fromhex(b["block_hash"]) for b in blocks}
    if expected[1] != pin or len(observations) < 2 or observations[-1][0] != 3:
        raise ValueError("genesis mismatch or missed the final Rust publication")
    previous = 0
    for height, digest in observations:
        if height <= previous or expected.get(height) != digest:
            raise ValueError(f"Rust and Makoto disagree at height {height}")
        previous = height


def observe(rust, root, binary, pin):
    """Follow one temporary validator store while the Rust test owns it."""
    while rust.poll() is None:
        marker = next(root.glob("*/kura/**/blocks.count.norito"), None)
        if marker is not None:
            store = marker.parent
            break
        time.sleep(0.01)
    else:
        raise RuntimeError("Rust exited before a validator store was visible")
    observations = []
    previous = None
    tip = (0, bytes(32))
    with follow.process([binary], pin) as child:
        while rust.poll() is None:
            marker = follow.marker_bytes(store)
            if marker != previous:
                tip = follow.observe(child, store, marker, tip)
                previous = marker
                if tip[0]:
                    observations.append(tip)
                    print(f"Makoto observed height {tip[0]} {tip[1].hex()}", flush=True)
                if tip[0] == 3:
                    break
            time.sleep(0.01)
    return observations


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rust-test", required=True, type=Path, help="compiled iroha_core libtest executable")
    parser.add_argument("--binary", type=Path, default=follow.DEFAULT_BINARY)
    args = parser.parse_args()
    fixture = ROOT / "fixtures/core/first_release_history/manifest.json"
    pin = bytes.fromhex(json.loads(fixture.read_text())["blocks"][0]["block_hash"])
    with tempfile.TemporaryDirectory(prefix="makoto-validators-") as work:
        root = Path(work).resolve()
        capture = root / "capture"
        env = dict(os.environ, TMPDIR=str(root), IROHA_CAPTURE_FIRST_RELEASE_HISTORY_DIR=str(capture))
        command = [args.rust_test.resolve(), "--exact", CASE, "--ignored"]
        with subprocess.Popen(command, cwd=ROOT, env=env) as rust:
            observations = observe(rust, root, args.binary.resolve(), pin)
            if rust.wait() != 0:
                raise RuntimeError("Rust validator capture failed")
        compare(json.loads((capture / "manifest.json").read_text()), pin, observations)
        print("Makoto reached the Rust tip and matched every observed publication.")


if __name__ == "__main__":
    main()
