"""Verify later bootstrap and journal replay across the retained four, seven and four-seat epochs."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from check_native_peer import receipts


def checkpoint_at(binary, prior, capture, directory, end, target, expected, timeout, label=None):
    """Advance with only native code and public archives, then compare every field with Rust."""
    previous = json.loads(prior.read_bytes())
    start = previous["height"]
    journal = directory / f"derive-{target}-history"
    destination = directory / f"derive-{target}-output"
    journal.mkdir(mode=0o700)
    destination.mkdir(mode=0o700)
    for height in range(start + 1, end + 1):
        name = f"{height:020d}.sync"
        shutil.copyfile(capture / "history" / name, journal / name)
    args = [binary, "checkpoint-at", prior, journal, str(target), destination]
    native = {**os.environ, "PATH": ""}
    output = destination / "checkpoint.json"
    if label:
        wrong = subprocess.run([*args, label + "-different"], env=native, capture_output=True, timeout=timeout)
        if wrong.returncode == 0 or output.exists():
            raise AssertionError("checkpoint accepted a foreign chain label")
        args.append(label)
    reference = json.loads(expected)
    crossed = reference["epochs"][0]["epoch"] != previous["epochs"][0]["epoch"]
    if crossed and target == previous["epochs"][0]["last"] and end == target + 1:
        # A boundary alone cannot supply its next committee. The next record retains the signed handoff.
        name = f"{end:020d}.sync"
        held = directory / f"held-{name}"
        (journal / name).rename(held)
        refused = subprocess.run(args, env=native, capture_output=True, timeout=timeout)
        held.rename(journal / name)
        if refused.returncode == 0 or output.exists():
            raise AssertionError("checkpoint published without the signed handoff")
    subprocess.run(args, env=native, capture_output=True, timeout=timeout, check=True)
    value = output.read_bytes()
    if json.loads(value) != reference:
        raise AssertionError(f"native checkpoint differs from Rust at height {target}")
    second = subprocess.run(args, env=native, capture_output=True, timeout=timeout)
    if second.returncode == 0 or output.read_bytes() != value:
        raise AssertionError("checkpoint replaced an existing destination")
    return output


def check(binary, exporter, capture, timeout):
    trust = json.loads((capture / "public-trust.json").read_text())
    rust = json.loads((capture / "rust-kura-receipts.json").read_text())
    with tempfile.TemporaryDirectory(prefix="makoto-late-rotation-") as temp:
        work = Path(temp).resolve()
        prior = capture / "checkpoint.json"
        for anchor, end in ((127, 129), (128, 129), (191, 193), (192, 193)):
            checkpoint = work / f"{anchor}.json"
            doc = subprocess.check_output(
                [exporter, "--genesis", capture / "genesis.signed.nrt",
                 "--genesis-hash", trust["expected_hash"], "--chain-id", trust["chain"],
                 "--store", capture / "canonical", "--anchor", str(anchor)], timeout=timeout)
            prior = checkpoint_at(binary, prior, capture, work, anchor + 1, anchor, doc, timeout,
                                  trust["chain"] if anchor == 127 else None)
            checkpoint.write_bytes(prior.read_bytes())
            expected = [(r["height"], r["core_hash"], r["result"])
                        for r in rust if anchor < r["height"] <= end]
            history = work / f"history-{anchor}"
            history.mkdir(mode=0o700)
            for height in range(anchor + 1, end + 1):
                name = f"{height:020d}.sync"
                shutil.copy2(capture / "history" / name, history / name)

            def replay(status, matched):
                result = subprocess.run([binary, "replay", checkpoint, history], cwd=work,
                                        text=True, capture_output=True, timeout=timeout)
                if result.returncode != status or receipts(result.stdout) != matched:
                    raise AssertionError(f"H{anchor} status {result.returncode}, expected {status}\n"
                                         f"{result.stdout}\n{result.stderr}")

            replay(0, expected)
            if anchor + 1 == end:
                # Genesis-based history starts this record with the authenticated boundary result.
                # Newly captured history after the same trusted checkpoint begins with the sync reply.
                file = history / f"{end:020d}.sync"
                archive = file.read_bytes()
                n = int.from_bytes(archive[:4], "little")
                assert 221 < n < len(archive) - 4 and archive[4:20] == b"SCCP/FINALITY/V1"
                damaged = bytearray(archive)
                damaged[n + 3] ^= 1
                file.write_bytes(damaged)
                replay(15, [])
                file.write_bytes(archive[4 + n:])
                replay(0, expected)
            print(f"Late H{anchor} through H{end} matched Rust.", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("binary", "exporter", "capture"):
        parser.add_argument("--" + key, type=lambda path: Path(path).resolve(), required=True)
    parser.add_argument("--timeout", type=int, default=420)
    args = parser.parse_args()
    check(args.binary, args.exporter, args.capture, args.timeout)
