"""Compare Makoto replay of original executed blocks with Rust validator Kura receipts."""

import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

from check_native_peer import receipts
from check_proof_receipt import altered_signature
from check_transfer_state import stored_block


def check(peer, capture, anchor, end, directory, tamper_height, handoff, chain_label):
    start = json.loads(anchor.read_text())["height"]
    stock = json.loads((capture / "rust-kura-receipts.json").read_text())
    if isinstance(stock, list):
        stock = {"first": stock, "second": json.loads((capture / "second-rust-kura-receipts.json").read_text())}
    assert len(stock) >= 2 and start < end
    for height in range(start + 1, end + 1):
        wire = stored_block(capture / "canonical", height, 1)
        (directory / f"{height}.wire").write_bytes(wire)

    def replay(stop, code, verified):
        child = subprocess.run([peer, "replay-wire", anchor, directory, str(stop)],
                               text=True, capture_output=True, env={**os.environ, "PATH": ""}, timeout=1200)
        if child.returncode != code:
            raise AssertionError((child.returncode, child.stderr, child.stdout[-300:], code))
        actual = receipts(child.stdout)
        assert len(actual) == verified - start
        for rows in stock.values():
            expected = [(r["height"], r["core_hash"], r["result"])
                        for r in rows if start < r["height"] <= verified]
            assert actual == expected
        return child.stdout

    transcript = replay(end, 0, end)
    if handoff:
        assert start < handoff < end
        export = directory / "checkpoint"
        export.mkdir()
        pending = export / ".evidence.pending"
        pending.write_bytes(b"partially written, unpublished checkpoint")
        env = {**os.environ, "PATH": ""}
        make = [peer, "checkpoint-wire", anchor, directory, str(handoff), export]
        if chain_label:
            make.append(chain_label)
        emitted = subprocess.check_output(make, env=env, text=True, timeout=1200)
        point = export / "checkpoint.json"
        produced = json.loads(point.read_text())
        assert not pending.exists()
        assert produced["height"] == handoff and len(produced["epochs"]) == 1
        resumed = subprocess.check_output([peer, "replay-wire", point, directory, str(end)],
                                          env=env, text=True, timeout=1200)
        assert receipts(emitted) + receipts(resumed) == receipts(transcript)
        # Publishing a second time must preserve the original independently usable checkpoint.
        first_bytes = point.read_bytes()
        again = subprocess.run(make, env=env, capture_output=True, timeout=1200)
        assert again.returncode == 12 and point.read_bytes() == first_bytes and not pending.exists()
    if tamper_height:
        assert start < tamper_height <= end
        original = directory / f"{tamper_height}.wire"
        original.write_bytes(altered_signature(original.read_bytes()))
        replay(end, 19, tamper_height - 1)
        if handoff and handoff < tamper_height:
            rejected = subprocess.run([peer, "replay-wire", point, directory, str(end)],
                                      text=True, capture_output=True, env=env, timeout=1200)
            assert rejected.returncode == 19
            assert receipts(rejected.stdout) == [row for row in receipts(resumed) if row[0] < tamper_height]
    return transcript


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--peer", required=True, type=Path)
    parser.add_argument("--capture", required=True, type=Path)
    parser.add_argument("--checkpoint", required=True, type=Path)
    parser.add_argument("--through", required=True, type=int)
    parser.add_argument("--alter-signature", type=int)
    parser.add_argument("--handoff-at", type=int, help="export a late checkpoint, then resume from it")
    parser.add_argument("--chain-label", help="supply the independently known chain label for older checkpoints")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="makoto-wire-archive-") as temp:
        print(check(args.peer.resolve(strict=True), args.capture, args.checkpoint, args.through,
                    Path(temp), args.alter_signature, args.handoff_at, args.chain_label), end="")
