"""Compare two independent native readers with four Kuras on a running disposable Rust network."""

import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time
import tomllib

from check_live_rotation import from_kura, loopback, native_genesis_anchor
from check_live_wire import at_height
from check_native_peer import (BLOCK_CAP, CALIBRATION_FRAME, ROOT, TX_BUDGET, advance,
                               calibrated_wire_frame, receipts, retain_public_kura, validators)
from check_proof_receipt import altered_signature
from check_transfer_state import reader_seed, same_except_commit_qc, stored_block
from cut_stream import CutStream, binary_frame_size


def save(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def close(child):
    if child.poll() is None:
        child.terminate()
        child.wait(timeout=30)


def check(args, private, dst, unavailable=None, produce=None):
    binary = Path(shutil.copy2(args.binary, private / "iroha3_peer"))
    with binary.open("rb") as f:
        binary_hash = hashlib.file_digest(f, "sha256").hexdigest()
    (dst / "native.sha256").write_text(binary_hash + "\n")
    stores = [args.network / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
    origins = []
    for i in range(4):
        config = tomllib.loads((args.network / f"peer{i}.toml").read_text())
        host, port = loopback(config["torii"]["address"])
        origins.append(f"http://{host}:{port}")
    command = [args.checkpoint, "--genesis", args.network / "genesis.signed.nrt",
               "--genesis-hash", (args.network / "genesis.expected_hash").read_text().strip(),
               "--chain-id", "makoto-local-observer"]
    deadline = time.monotonic() + args.timeout
    anchor = json.loads(from_kura(deadline, stores[0], command, "--last-height", "2"))
    checkpoint = native_genesis_anchor(binary, args.network / "genesis.signed.nrt", anchor,
                                      "makoto-local-observer", (args.network / "genesis.public_key").read_text().strip(),
                                      (args.network / "genesis.expected_hash").read_text().strip(),
                                      dst / "signed-genesis")
    anchor = json.loads(checkpoint.read_text())
    shutil.copyfile(checkpoint, dst / "checkpoint.json")
    seed = private / "reader.seed"
    reader_seed(args.network / "client.toml", seed)
    env = dict(os.environ, PATH="")

    def follow(folder, origin, reader, target):
        if unavailable is None:
            return [binary, "follow-wire", checkpoint, folder, origin, reader, str(target)]
        return [binary, "follow-wire", checkpoint, folder, unavailable, reader, str(target), origin]

    def checked(cmd, expected):
        result = subprocess.run(cmd, cwd=private, env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, text=True, timeout=args.timeout)
        if result.returncode != expected:
            raise ValueError(f"expected native exit {expected}, got {result.returncode}: {result.stderr}")
        return result.stdout

    records, expected = {}, []
    folders = [dst / "source-0", dst / "source-1"]
    with ExitStack() as stack:
        relay = None
        if getattr(args, "interrupt_full_frame", False):
            relay = stack.enter_context(CutStream(loopback(origins[0].removeprefix("http://")), websocket_upgrade=True))
        readers = []

        def start_reader(cmd, log_name):
            log = stack.enter_context((dst / log_name).open("w"))
            proc = subprocess.Popen(cmd, cwd=private, env=env, stdin=subprocess.DEVNULL,
                                    stdout=log, stderr=subprocess.STDOUT)
            stack.callback(close, proc)
            return proc

        for i, folder in enumerate(folders):
            folder.mkdir()
            warmup = relay is not None and i == 0
            cmd = follow(folder, origins[i], seed, 6 if warmup else args.through)
            readers.append(start_reader(cmd, "warmup-0.log" if warmup else f"follow-{i}.log"))
        for height in range(2, args.through + 1):
            cutting = relay is not None and height == 7
            if produce is not None:
                produce(height, records)
            if cutting:
                # Generating the maximum-size block can exceed the normal
                # subscription idle timeout. Connect after its stock commit so
                # the intended failure occurs inside its binary frame.
                if readers[0].wait(timeout=args.timeout) or (folders[0] / "7.wire").exists():
                    raise ValueError("expected a complete height-six archive before the frame cut")
                if receipts((dst / "warmup-0.log").read_text()) != expected:
                    raise ValueError("warmup receipts differ from the original Kuras")
                relay.armed.set()
                cmd = [binary, "follow-wire", checkpoint, folders[0], relay.origin, seed, str(args.through), origins[2]]
                readers[0] = start_reader(cmd, "follow-0.log")
                if not relay.partial.wait(args.timeout) or relay.bytes_after_arm != 65536 or relay.failure:
                    raise ValueError("did not deliver the first 64 KiB of the live maximum-size block") from relay.failure
                frame_size = binary_frame_size(relay.prefix)
                if frame_size < BLOCK_CAP:
                    raise ValueError(f"interrupted WebSocket frame announced just {frame_size} bytes")
                if (folders[0] / f"{height}.wire").exists() or readers[0].poll() is not None:
                    raise ValueError("partial delivery published a block or stopped the observer")
                relay.release.set()
            for reader, folder in zip(readers, folders, strict=True):
                at_height(reader, folder, height, args.timeout)
            native = [(folder / f"{height}.wire").read_bytes() for folder in folders]
            wire = native[0]
            results = []
            for i, store in enumerate(stores):
                original = stored_block(store, height, args.timeout)
                first_source = 2 if relay is not None and height >= 7 else 0
                for reader, serving in enumerate((first_source, 1)):
                    if i == serving and native[reader] != original:
                        raise ValueError(f"H{height} reader {reader} differs from its serving validator {i}")
                if not same_except_commit_qc(wire, original):
                    raise ValueError(f"H{height} source {i} has a different proposal or execution")
                results.append(json.loads(from_kura(deadline, store, command, "--tip", str(height))))
            row = results[0]
            if any(r != row for r in results) or row["height"] != height:
                raise ValueError(f"H{height} finality differs between original Kuras")
            if height in args.full_height and row["payload_len"] != BLOCK_CAP:
                raise ValueError(f"H{height} is below the required proposal maximum")
            records[height] = results
            save(dst / "rust-kura-receipts.json", records)
            expected.append((height, row["core_hash"], row["result"]))
            print(f"H{height} both native endpoints matched all four Rust Kuras, "
                  f"{row['payload_len']:,} proposal and {len(wire):,} executed bytes.", flush=True)
        if any(proc.wait(timeout=args.timeout) != 0 for proc in readers):
            raise ValueError("a native reader failed after the final block")
    for i, folder in enumerate(folders):
        live = (dst / f"follow-{i}.log").read_text()
        restart = checked(follow(folder, origins[i + 2], seed, args.through), 0)
        replay = checked([binary, "replay-wire", checkpoint, folder, str(args.through)], 0)
        for name, text in [("live", live), ("restart", restart), ("replay", replay)]:
            if receipts(text) != expected:
                raise ValueError(f"reader {i} {name} differs from the original certified history")
            if name != "live":
                (dst / f"{name}-{i}.log").write_text(text)
    denied = private / "denied"
    denied.mkdir()
    unknown = private / "unknown.seed"
    missing = checked(follow(denied, origins[0], unknown, 2), 13)
    unknown.write_bytes(os.urandom(32))
    unknown.chmod(0o600)
    rejected = checked(follow(denied, origins[1], unknown, 2), 13)
    if receipts(missing) or receipts(rejected) or list(denied.glob("*.wire")):
        raise ValueError("an unauthorized reader persisted a block")
    damaged = private / "damaged"
    damaged.mkdir()
    original = (folders[0] / "2.wire").read_bytes()
    (damaged / "2.wire").write_bytes(altered_signature(original))
    if receipts(checked(follow(damaged, origins[0], seed, 2), 19)):
        raise ValueError("native reader certified an altered CommitQC")
    retain_public_kura(args, args.network, stores[0], dst / "kura", args.through, records)
    save(dst / "qualification.json", {"genesis_hash": anchor["genesis_hash"], "through": args.through,
         "failed_primary": unavailable is not None, "independent_torii_origins": 3 if relay else 2,
         "interrupted_frame": ({"height": 7, "prefix_bytes": relay.bytes_after_arm,
                               "announced_payload_bytes": frame_size,
                               "first_validator": 0, "resumed_validator": 2,
                               "unpublished_at_disconnect": True} if relay else None),
         "rust_validators": 4, "full_size_heights": args.full_height,
         "native_sha256": binary_hash, "missing_seed_exit": 13, "unregistered_seed_exit": 13,
         "altered_commit_qc_exit": 19, "restart_receipts_per_reader": len(expected),
         "offline_receipts_per_reader": len(expected)})
    with (dst / "SHA256SUMS").open("x") as listing:
        for path in sorted(dst.rglob("*")):
            if path.is_file() and path.name != "SHA256SUMS":
                with path.open("rb") as f:
                    digest = hashlib.file_digest(f, "sha256").hexdigest()
                listing.write(f"{digest}  {path.relative_to(dst)}\n")
    print("Both live sources, restarts, offline replays and refusal controls matched.", flush=True)


def fresh(args, private, dst, unavailable):
    """Run the stock four-seat ceremony and publish only after both readers verified the prior cut."""
    args.iroha = None
    args.sample_asset = True
    args.npos_epoch_blocks = 64
    args.wire_load_bytes = TX_BUDGET
    args.single_wire_transaction = True
    args.exact_wire_limit = True
    args.through = 10
    args.full_height = [7, 8, 9]
    with validators(args) as (controller, info):
        if int(info["height"]) != 5:
            raise ValueError("the four-seat genesis beacon installation must commit at height 5")
        args.network = Path(info["network"])

        def produce(height, records):
            if height <= 5:
                return
            if height == 6:
                size = CALIBRATION_FRAME
            elif height in args.full_height:
                size = calibrated_wire_frame(records[6][0]["payload_len"])
            else:
                size = 4096
            advance(controller, height, wire_bytes=size, wire_count=1)

        check(args, private, dst, unavailable, produce)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    network = p.add_mutually_exclusive_group(required=True)
    network.add_argument("--network", type=lambda s: Path(s).resolve(), help="attach to an existing stock fixture")
    network.add_argument("--fresh", action="store_true", help="start four Rust validators and submit three maximum-size blocks")
    for name, path in (("irohad", "iroha3d"), ("kagami", "kagami"),
                       ("load-driver", "examples/makoto_block_workload"),
                       ("beacon-bootstrap", "taira_beacon_bootstrap"), ("beacon-seat-daemon", "iroha3d_taira")):
        p.add_argument("--" + name, type=lambda s: Path(s).resolve(), default=ROOT / "target/debug" / path)
    for name in ("binary", "checkpoint", "capture"):
        p.add_argument("--" + name, required=True, type=lambda s: Path(s).resolve())
    p.add_argument("--through", type=int, help="height to verify on the existing fixture")
    p.add_argument("--full-height", action="append", type=int, default=[])
    p.add_argument("--timeout", type=int, default=4500)
    faults = p.add_mutually_exclusive_group()
    faults.add_argument("--unavailable-first", action="store_true", help="try a reserved loopback port before the serving validator")
    faults.add_argument("--interrupt-full-frame", action="store_true", help="cut the first live 16 MiB block and resume on another validator")
    args = p.parse_args()
    if args.interrupt_full_frame and not args.fresh:
        p.error("--interrupt-full-frame uses --fresh to control when the first maximum-size block is produced")
    if args.fresh and (args.through is not None or args.full_height):
        p.error("--fresh supplies the exact-size workload and ends at height 10")
    if not args.fresh and (args.through is None or args.through < 2
                           or any(h < 2 or h > args.through for h in args.full_height)):
        p.error("full-size heights must fall in the requested history")
    os.umask(0o077)
    args.capture.mkdir(mode=0o700)
    with tempfile.TemporaryDirectory(prefix="makoto-two-wire-readers-") as tmp:
        run = fresh if args.fresh else check
        if args.unavailable_first:
            # Bind and hold without listening. No other process can claim this source.
            with socket.socket() as unavailable:
                unavailable.bind(("127.0.0.1", 0))
                refused = f"http://127.0.0.1:{unavailable.getsockname()[1]}"
                run(args, Path(tmp), args.capture, refused)
        else:
            run(args, Path(tmp), args.capture, None)
