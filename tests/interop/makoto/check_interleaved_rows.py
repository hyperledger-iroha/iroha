"""Check a Makoto receiver against authenticated, interleaved Rust rows from genuine Kura blocks."""

import argparse
from pathlib import Path
import filecmp
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import tomllib

import check_native_peer as live
import check_row_sources as sources


def verified_receipts(args, network):
    """Read the same six finalized heights from all four independent Kura stores."""
    command = [
        args.checkpoint, "--genesis", network / "genesis.signed.nrt",
        "--genesis-hash", (network / "genesis.expected_hash").read_text().strip(),
        "--chain-id", "makoto-local-observer",
    ]
    copies = [
        json.loads(subprocess.check_output([
            *command, "--store", network / f"nodes/peer{seat}/state/kura/blocks/canonical",
            "--receipts", "7",
        ], timeout=args.timeout))
        for seat in range(4)
    ]
    if any(copy != copies[0] for copy in copies[1:]):
        raise AssertionError("four validator receipts differ")
    rows = copies[0]
    if [r["height"] for r in rows] != list(range(2, 8)):
        raise AssertionError("expected the original receipts for heights two through seven")
    return rows, command


def exercise(args, work, network):
    rows, command = verified_receipts(args, network)
    anchor = work / "checkpoint.json"
    kura = network / f"nodes/peer{args.seat}/state/kura/blocks/canonical"
    anchor.write_bytes(subprocess.check_output(
        [*command, "--store", kura, "--last-height", "7"], timeout=args.timeout))
    cfg = tomllib.loads((network / f"peer{args.seat}.toml").read_text())
    profile, key = work / "peer.profile", work / "observer.key"
    subprocess.run([args.profile, network / "observer.toml", network / "genesis.signed.nrt",
                    cfg["public_key"], profile, key], check=True, cwd=network, timeout=args.timeout)
    origin = "http://" + cfg["torii"]["address"].removeprefix("addr:").split("#")[0]
    receipts = [(r["height"], r["core_hash"], r["result"]) for r in rows]

    def run(history, height, other=None, mode="original", expected=0):
        # The signed test localnets use the stock 4+2, 256 KiB row geometry.
        size = rows[height - 2]["payload_len"]
        stripes = (size + 4 * 262144 - 1) // (4 * 262144)
        indices = ",".join(str(i) for i in range(6 * stripes) if i % 6 < 4)
        queued = ["--queued", str(other), mode] if other is not None else []
        with sources.source(args, work, network, args.seat, indices, height=height, queued=queued):
            seen = live.native(args, work, "sync", anchor, history, str(height), profile, key,
                               origin, expected=expected)
        stop = height - 1 if expected == 0 else height - 2
        if seen != receipts[:stop]:
            raise AssertionError((height, seen, receipts[:stop]))
        if expected != 0 and (history / f"{height:020}.sync").exists():
            raise AssertionError("invalid current-height row entered a published archive")

    def history_for(name, prior, seed):
        history = work / name
        history.mkdir()
        for height in range(2, prior + 1):
            filename = f"{height:020}.sync"
            os.link(seed / filename, history / filename)
        return history

    control = work / "control"
    control.mkdir()
    run(control, 2)
    ahead = history_for("queued-future", 1, control)
    run(ahead, 2, 7)
    target = f"{2:020}.sync"
    if not filecmp.cmp(control / target, ahead / target, shallow=False):
        raise AssertionError("future H7 row changed the H2 archive")
    with (ahead / target).open("rb") as record:
        digest = hashlib.file_digest(record, "sha256").hexdigest()
        print("H2 clean and queued-H7 record SHA-256", digest, flush=True)
    for height in range(3, 7):
        filename = f"{height:020}.sync"
        if args.prefix:
            # The native replay checks these public inputs again on every invocation.
            shutil.copyfile(args.prefix / filename, control / filename)
        else:
            run(control, height)
    run(control, 7)
    late = history_for("queued-old", 6, control)
    run(late, 7, 2)
    target = f"{7:020}.sync"
    if not filecmp.cmp(control / target, late / target, shallow=False):
        raise AssertionError("old H2 row changed the H7 archive")
    with (late / target).open("rb") as record:
        digest = hashlib.file_digest(record, "sha256").hexdigest()
        print("H7 clean and queued-H2 record SHA-256", digest, flush=True)
    if live.native(args, work, "replay", anchor, late) != receipts:
        raise AssertionError("replay of the interleaved run differs from the four Rust journals")
    for mode in ("wrong-hash", "wrong-bytes"):
        invalid = history_for(mode, 6, control)
        run(invalid, 7, 2, mode, expected=9)
    print("Queued H7 during H2 and H2 during H7 matched the clean archives and four Rust journals.")
    print("Both conflicting current-height rows were refused before H7 publication.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--network", type=Path, help="quiescent disposable network with four H7 Kura stores")
    parser.add_argument("--seat", type=int, choices=range(4), default=0)
    parser.add_argument("--prefix", type=Path, help="an existing native archive with H3 through H6")
    parser.add_argument("--timeout", type=int, default=600)
    for name, relative in (("irohad", "iroha3d"), ("kagami", "kagami"),
                           ("load-driver", "examples/makoto_block_workload"),
                           ("checkpoint", "examples/makoto_peer_checkpoint"),
                           ("profile", "examples/makoto_peer_profile"),
                           ("source", "examples/makoto_row_source")):
        parser.add_argument("--" + name, type=Path, default=live.ROOT / "target/debug" / relative)
    parser.add_argument("--binary", type=Path,
                        default=live.ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer")
    args = parser.parse_args()
    for name in ("checkpoint", "profile", "source", "binary"):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    args.wire_bytes = 2048
    if args.prefix:
        args.prefix = args.prefix.resolve(strict=True)
    if args.network:
        args.network = args.network.resolve(strict=True)
    private_root = args.network.parent if args.network else None
    with tempfile.TemporaryDirectory(prefix="makoto-interleaved-rows-", dir=private_root) as temp:
        work = Path(temp)
        if args.network:
            network = args.network
        else:
            for name in ("irohad", "kagami", "load_driver"):
                setattr(args, name, getattr(args, name).resolve(strict=True))
            network = sources.prepare(args, work, through=7)[0]
        exercise(args, work, network)


if __name__ == "__main__":
    main()
