"""Submit one exact-size SDK transaction and require its signed hash and outcome in every Kura."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time

from check_transfer_state import stored_block
from validator_network import wire_ttl_config


def submit(args):
    stores = [args.network / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
    before = [(s / "blocks.index").stat().st_size // 16 for s in stores]
    if before != [args.height - 1] * 4:
        raise ValueError(f"unexpected pre-submission heights {before}")
    args.capture.mkdir(parents=True, exist_ok=True)
    admission = args.capture / f"{args.height}.admission.json"
    if admission.exists():
        raise ValueError(f"existing admission must be checked before another submission: {admission}")
    with tempfile.NamedTemporaryFile(dir=args.network, suffix=".toml", mode="w") as client:
        client.write(wire_ttl_config((args.network / "client.toml").read_text(), args.timeout))
        client.flush()
        result = subprocess.run([args.load_driver, "submit", client.name, str(args.frame_bytes), "1"],
                                check=True, capture_output=True, text=True, timeout=args.timeout)
    output = result.stdout.splitlines()
    record = next((re.fullmatch(r"transaction=0 canonical_frame_bytes=(\d+) submission_wire_bytes=(\d+) hash=(\S+)", line)
                   for line in output if line.startswith("transaction=0 ")), None)
    if not record or int(record[1]) != args.frame_bytes or (
            f"torii_accepted=1 total_canonical_frame_bytes={args.frame_bytes}" not in output):
        raise ValueError(f"unexpected stock SDK submission result: {output}")
    report = {"height": args.height, "transaction_hash": record[3], "canonical_frame_bytes": args.frame_bytes,
              "submission_wire_bytes": int(record[2]), "torii_accepted": 1, "pre_submission_heights": before}
    admission.write_text(json.dumps(report, indent=2) + "\n")
    print(f"Torii accepted exact H{args.height} transaction {record[3]}.", flush=True)
    deadline = time.monotonic() + args.timeout
    confirmations = []
    for i, store in enumerate(stores):
        while (store / "blocks.index").stat().st_size < 16 * args.height:
            if time.monotonic() >= deadline:
                raise TimeoutError(f"validator {i} did not confirm admission {record[3]}")
            time.sleep(1)
        with tempfile.NamedTemporaryFile(suffix=".wire", dir=args.capture) as f:
            f.write(stored_block(store, args.height, args.timeout))
            f.flush()
            observed = subprocess.check_output([args.sdk, "confirm-transaction", f.name, record[3]], text=True,
                                               timeout=args.timeout).strip()
        if observed != f"applied {record[3]}":
            raise ValueError(f"validator {i} did not apply the admitted transaction")
        confirmations.append(observed)
    report["confirmed_applications"] = confirmations
    admission.write_text(json.dumps(report, indent=2) + "\n")
    print(f"All four validators committed and applied the identical submitted H{args.height} transaction.", flush=True)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("network", "load-driver", "sdk", "capture"):
        p.add_argument("--" + name, type=lambda s: Path(s).resolve(), required=True)
    p.add_argument("--height", type=int, required=True)
    p.add_argument("--frame-bytes", type=int, required=True)
    p.add_argument("--timeout", type=int, default=86400)
    args = p.parse_args()
    os.umask(0o077)
    submit(args)
