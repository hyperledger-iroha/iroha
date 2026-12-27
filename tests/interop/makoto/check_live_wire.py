"""Follow live account-authorized Torii blocks and compare each original to four independent Kuras."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import tomllib
from urllib.error import HTTPError
from urllib.request import urlopen

from check_native_peer import (
    BLOCK_CAP, CALIBRATION_FRAME, ROOT, TX_BUDGET, advance, calibrated_wire_frame,
    receipts, retain_public_kura, validators,
)
from check_live_rotation import from_kura
from check_proof_receipt import altered_signature
from check_transfer_state import reader_seed, same_except_commit_qc, stored_block


def at_height(proc, path, height, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if (path / f"{height}.wire").is_file():
            return
        if proc.poll() is not None:
            raise RuntimeError(f"follower exited with {proc.returncode} before publishing H{height}")
        time.sleep(0.2)
    raise TimeoutError(f"follower did not publish H{height}")


def replay(args, evidence):
    """Check the retained canonical Kura and every recorded validator result without a listener."""
    source = evidence / "kura"
    store = source / "canonical"
    capture = json.loads((evidence / "qualification.json").read_bytes())
    through = capture["height_after_live_commits"]
    command = [args.checkpoint, "--genesis", source / "genesis.signed.nrt",
               "--genesis-hash", (source / "genesis.expected_hash").read_text().strip(),
               "--chain-id", "makoto-local-observer", "--store", store]
    rows = json.loads(subprocess.check_output([*command, "--receipts", str(through)], timeout=args.timeout))
    anchor = json.loads(subprocess.check_output([*command, "--last-height", "2"], timeout=args.timeout))
    anchor.update(iroha_block_hash=anchor["block_hash"], genesis_hash=anchor["block_hash"],
                  chain_id_hex=b"makoto-local-observer".hex())
    checkpoint = evidence / "checkpoint.json"
    if json.loads(checkpoint.read_bytes()) != anchor:
        raise ValueError("genesis checkpoint differs from retained canonical genesis")
    sources = json.loads((evidence / "rust-kura-receipts.json").read_bytes())
    if [row["height"] for row in rows] != list(range(2, through + 1)):
        raise ValueError("incomplete retained Kura history")
    wires = evidence / "wires"
    for row in rows:
        h = row["height"]
        if sources.get(str(h)) != [row] * 4:
            raise ValueError(f"H{h} live validator receipts differ from archived finality")
        if (wires / f"{h}.wire").read_bytes() != stored_block(store, h, args.timeout):
            raise ValueError(f"H{h} native wire differs from the retained Kura original")
    command = [args.binary, "replay-wire", checkpoint, wires, str(through)]
    actual = subprocess.check_output(command, text=True, stdin=subprocess.DEVNULL,
                                     env=dict(os.environ, PATH=""), timeout=args.timeout)
    expected = [(row["height"], row["core_hash"], row["result"]) for row in rows]
    if receipts(actual) != expected:
        raise ValueError("offline native receipts differ from independently verified Kura")
    for name in ("follow", "restart", "replay"):
        if receipts((evidence / f"{name}.log").read_text()) != expected:
            raise ValueError(f"retained {name} receipts differ from independently verified Kura")
    print(f"Replayed {len(rows)} signed blocks with all four recorded Rust results through H{through}.")


def check(args, private, evidence):
    env = dict(os.environ, PATH="")
    with validators(args) as (controller, info):
        net = Path(info["network"])
        stores = [net / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
        origins = []
        for i in range(4):
            address = tomllib.loads((net / f"peer{i}.toml").read_text())["torii"]["address"]
            origins.append("http://" + address.removeprefix("addr:").split("#")[0])
        current = int(info["height"])
        if current == 1:
            advance(controller, 2, wire_bytes=2048, wire_count=1)
            current = 2
        # Rust authenticates the original genesis result using the parent binding at H2.
        stop = current + (4 if args.exact_wire_limit else 2)
        genesis = net / "genesis.signed.nrt"
        command = [args.checkpoint, "--genesis", genesis, "--genesis-hash",
                   (net / "genesis.expected_hash").read_text().strip(), "--chain-id", "makoto-local-observer"]
        anchor = json.loads(from_kura(time.monotonic() + args.timeout, stores[0], command, "--last-height", "2"))
        anchor.update(iroha_block_hash=anchor["block_hash"], genesis_hash=anchor["block_hash"],
                      chain_id_hex=b"makoto-local-observer".hex())
        if anchor["height"] != 1 or len(anchor["epochs"][0]["roster"]) != 4:
            raise ValueError("expected a four-seat genesis trust anchor")
        checkpoint = evidence / "checkpoint.json"
        checkpoint.write_text(json.dumps(anchor, indent=2) + "\n")
        args.binary = Path(shutil.copy2(args.binary, private / "iroha3_peer"))
        with args.binary.open("rb") as binary:
            (evidence / "native.sha256").write_text(hashlib.file_digest(binary, "sha256").hexdigest() + "\n")
        seed = private / "reader.seed"
        reader_seed(net / "client.toml", seed)
        originals = evidence / "wires"
        originals.mkdir()

        def invocation(path, origin, key, target):
            return [args.binary, "follow-wire", checkpoint, path, origin, key, str(target)]

        def using(cmd):
            return subprocess.run(cmd, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                                  env=env, cwd=private, timeout=args.timeout)

        sizes, stock = {}, {}
        expected = []

        def stock_original(h):
            wire = stored_block(stores[0], h, args.timeout)
            records = []
            for i, store in enumerate(stores):
                if i and not same_except_commit_qc(wire, stored_block(store, h, args.timeout)):
                    raise ValueError(f"H{h} canonical proposal or execution disagrees at validator {i}")
                records.append(json.loads(from_kura(time.monotonic() + args.timeout, store, command, "--tip", str(h))))
            row = records[0]
            if any(r != row for r in records) or row["height"] != h or row["epoch"] != 0 or row["seats"] != 4:
                raise ValueError(f"H{h} Rust finality receipts or four-seat genesis authority differ")
            stock[h], sizes[h] = records, row["payload_len"]
            expected.append((h, row["core_hash"], row["result"]))
            if args.exact_wire_limit and h >= current + 2 and sizes[h] != BLOCK_CAP:
                raise ValueError(f"H{h} proposal was {sizes[h]} bytes")
            return wire

        with (evidence / "follow.log").open("w") as log:
            follower = subprocess.Popen(invocation(originals, origins[0], seed, stop), cwd=private, env=env,
                                        stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
            try:
                refused = None
                for h in range(2, stop + 1):
                    who = "catch-up" if h <= current else "live"
                    if h > current:
                        if args.exact_wire_limit:
                            frame = CALIBRATION_FRAME if h == current + 1 else calibrated_wire_frame(sizes[current + 1])
                        else:
                            frame = 65_536
                        advance(controller, h, wire_bytes=frame, wire_count=1)
                    wire = stock_original(h)
                    if refused is not None:
                        continue
                    try:
                        at_height(follower, originals, h, args.timeout)
                    except (RuntimeError, TimeoutError) as error:
                        # Finish the independent stock workload and preserve its original refused blocks.
                        refused = error
                        continue
                    if (originals / f"{h}.wire").read_bytes() != wire:
                        refused = ValueError(f"H{h} native original differs from the four Kuras")
                        continue
                    print(f"H{h} {who} matched four Kuras: {sizes[h]:,} proposal bytes, "
                          f"{len(wire):,} executed bytes.", flush=True)
                retain_public_kura(args, net, stores[0], evidence / "kura", stop, stock)
                (evidence / "rust-kura-receipts.json").write_text(json.dumps(stock, indent=2) + "\n")
                if refused is not None:
                    raise refused
                if follower.wait(timeout=args.timeout) != 0:
                    raise ValueError("native follower failed after the final height")
            finally:
                if follower.poll() is None:
                    follower.terminate()
                    follower.wait(timeout=30)
        observed = receipts((evidence / "follow.log").read_text())
        if observed != expected:
            raise ValueError("live native receipts differ from the stock finality chains")
        restart = using(invocation(originals, origins[1], seed, stop))
        restart.check_returncode()
        if receipts(restart.stdout) != expected:
            raise ValueError("restarted native receipts differ from the stock finality chains")
        offline = using([args.binary, "replay-wire", checkpoint, originals, str(stop)])
        offline.check_returncode()
        if receipts(offline.stdout) != expected:
            raise ValueError("offline native receipts differ from the stock finality chains")
        (evidence / "restart.log").write_text(restart.stdout)
        (evidence / "replay.log").write_text(offline.stdout)
        for i, origin in enumerate(origins[1:], start=1):
            scratch = private / f"peer-{i}-historical"
            scratch.mkdir()
            historical = using(invocation(scratch, origin, seed, 2))
            historical.check_returncode()
            if receipts(historical.stdout) != expected[:1] or (scratch / "2.wire").read_bytes() != (
                    stored_block(stores[i], 2, args.timeout)):
                raise ValueError(f"historical H2 from validator {i} differs from the certified original")
        unsigned = []
        for i, origin in enumerate(origins):
            try:
                with urlopen(f"{origin}/v1/ledger/block/2", timeout=10):
                    raise ValueError(f"validator {i} disclosed a block without canonical authorization")
            except HTTPError as error:
                if error.code not in (401, 403):
                    raise
                unsigned.append(error.code)
        damaged = private / "damaged"
        damaged.mkdir()
        changed = altered_signature((originals / "2.wire").read_bytes())
        (damaged / "2.wire").write_bytes(changed)
        corrupt = using(invocation(damaged, origins[0], seed, 2))
        if corrupt.returncode == 0 or receipts(corrupt.stdout) or (damaged / "2.wire").read_bytes() != changed:
            raise ValueError("stored block with altered CommitQC accepted or overwritten")
        denied = private / "unregistered"
        denied.mkdir()
        unknown = private / "unregistered.seed"
        missing = using(invocation(denied, origins[0], unknown, 2))
        if missing.returncode != 13 or receipts(missing.stdout):
            raise ValueError("native follower must require an owner-private reader seed")
        unknown.write_bytes(os.urandom(32))
        unknown.chmod(0o600)
        unauthorized = subprocess.run(invocation(denied, origins[0], unknown, 2), cwd=private,
                                      env=env, capture_output=True, text=True, stdin=subprocess.DEVNULL,
                                      timeout=min(args.timeout, 30))
        created = [p for p in denied.iterdir() if p.name != ".evidence.lock" or p.stat().st_size]
        if unauthorized.returncode == 0 or receipts(unauthorized.stdout) or created:
            raise ValueError("unregistered reader received a block or left unverified output")
        report = {"transport": "account-authorized Torii blocks",
                  "independent_rust_validators": len(stores), "checkpoint_height": anchor["height"],
                  "genesis_hash": anchor["genesis_hash"], "follower_start_height": current,
                  "height_after_live_commits": stop, "proposal_bytes": sizes,
                  "unsigned_http_status": unsigned, "unregistered_reader_exit": unauthorized.returncode,
                  "missing_reader_exit": missing.returncode, "signed_torii_sources_compared": 4,
                  "altered_commit_qc_exit": corrupt.returncode, "offline_replay_exit": offline.returncode,
                  "restart_exit": restart.returncode}
        (evidence / "qualification.json").write_text(json.dumps(report, indent=2) + "\n")
        print(f"Native restart and offline replay matched all {len(expected)} certified receipts. "
              "Unsigned reads, an unregistered reader and an altered CommitQC were refused.", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--capture", type=Path, required=True)
    parser.add_argument("--binary", type=Path, required=True)
    for name, file in [("irohad", "iroha3d"), ("kagami", "kagami"),
                       ("checkpoint", "examples/makoto_peer_checkpoint"),
                       ("load-driver", "examples/makoto_block_workload"),
                       ("beacon-bootstrap", "taira_beacon_bootstrap"), ("beacon-seat-daemon", "iroha3d_taira")]:
        parser.add_argument("--" + name, type=Path, default=ROOT / "target/debug" / file)
    parser.add_argument("--exact-wire-limit", action="store_true",
                        help="commit three consecutive maximum-size proposals on a stock NPoS network")
    parser.add_argument("--timeout", type=int, default=1200)
    parser.add_argument("--replay", action="store_true", help="verify an existing capture offline")
    args = parser.parse_args()
    args.iroha, args.sample_asset = None, True
    args.wire_load_bytes = TX_BUDGET if args.exact_wire_limit else 2048
    args.single_wire_transaction = args.exact_wire_limit
    args.npos_epoch_blocks = 64 if args.exact_wire_limit else None
    required = ["binary", "checkpoint"]
    if not args.replay:
        required.extend(("irohad", "kagami", "load_driver"))
    for field in required:
        setattr(args, field, getattr(args, field).resolve(strict=True))
    if args.exact_wire_limit and not args.replay:
        for field in ("beacon_bootstrap", "beacon_seat_daemon"):
            setattr(args, field, getattr(args, field).resolve(strict=True))
    os.umask(0o077)
    evidence = args.capture.resolve()
    if args.replay:
        replay(args, evidence)
        return
    evidence.mkdir(parents=True, exist_ok=False)
    with tempfile.TemporaryDirectory(prefix="makoto-live-wire-") as private:
        check(args, Path(private).resolve(), evidence)
    with (evidence / "SHA256SUMS").open("x") as sums:
        for item in sorted(evidence.rglob("*")):
            if item.is_file() and item.name != "SHA256SUMS":
                with item.open("rb") as source:
                    digest = hashlib.file_digest(source, "sha256").hexdigest()
                sums.write(f"{digest}  {item.relative_to(evidence)}\n")


if __name__ == "__main__":
    main()
