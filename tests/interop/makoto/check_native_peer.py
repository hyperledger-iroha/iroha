"""Sync, restart and replay a native Makoto observer against four disposable Rust validators."""

import argparse
import filecmp
import hashlib
from contextlib import contextmanager
import json
import os
from pathlib import Path
import shutil
import socket
import subprocess
import sys
import tempfile
import time
import tomllib


HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
BLOCK_CAP = 16 * 1024 * 1024
TX_BUDGET = BLOCK_CAP - 65_536
CALIBRATION_FRAME = 4 * 1024 * 1024


@contextmanager
def validators(args):
    command = [sys.executable, "-B", HERE / "validator_network.py", "--irohad", args.irohad,
               "--kagami", args.kagami, "--timeout", str(args.timeout)]
    if args.iroha:
        command.extend(["--iroha", args.iroha])
    if getattr(args, "sample_asset", False):
        command.append("--sample-asset")
    if getattr(args, "fee_asset_supply", False):
        command.extend(["--fee-issuer-tool", args.oracle])
    if getattr(args, "delegated_supply", False):
        command.extend(["--role-manager-tool", args.oracle])
    if args.wire_load_bytes:
        command.extend(["--load-driver", args.load_driver])
    if getattr(args, "single_wire_transaction", False):
        command.extend(["--wire-transaction-cap", str(args.wire_load_bytes)])
    if getattr(args, "exact_wire_limit", False):
        command.append("--full-block-policy-catalog")
    if args.npos_epoch_blocks is not None:
        command.extend(["--npos-epoch-blocks", str(args.npos_epoch_blocks),
                        "--beacon-bootstrap", args.beacon_bootstrap,
                        "--beacon-seat-daemon", args.beacon_seat_daemon])
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as proc:
        try:
            info = {}
            for line in proc.stdout:
                if line.strip() == "ready":
                    break
                key, value = line.rstrip("\n").split(" ", 1)
                info[key] = value
            else:
                raise RuntimeError("disposable validator controller exited before startup")
            yield proc, info
        finally:
            proc.stdin.close()
            rc = proc.wait(timeout=args.timeout)
            if rc:
                raise RuntimeError(f"validator controller exited with {rc}")


def advance(proc, height, payload=0, wire_bytes=0, wire_count=2):
    command = f"wire {wire_bytes} {wire_count}" if wire_bytes else (f"large {payload}" if payload else "advance")
    proc.stdin.write(command + "\n")
    proc.stdin.flush()
    line = proc.stdout.readline().strip()
    if line != f"committed {height}":
        raise RuntimeError(f"expected four validators at height {height}, got {line!r}")


def calibrated_wire_frame(proposal_size):
    """Subtract measured canonical policy/header bytes at the same Norito length width."""
    overhead = proposal_size - CALIBRATION_FRAME
    frame_size = BLOCK_CAP - overhead
    if not CALIBRATION_FRAME <= frame_size <= TX_BUDGET:
        raise ValueError(f"measured non-transaction bytes do not fill the block reserve: {overhead}")
    return frame_size


def receipts(output):
    result = []
    for line in output.splitlines():
        values = line.split()
        if len(values) != 66 or values[0] != "certified":
            raise AssertionError(f"unexpected native observer output {line!r}")
        digest = bytes(map(int, values[2:34])).hex()
        execution = bytes(map(int, values[34:])).hex()
        result.append((int(values[1]), digest, execution))
    return result


def native(args, work, *arguments, expected=0, diagnostic=None, preamble=None):
    # Only the compiled Makoto observer has access to the endpoint/profile/archive.
    # Its process has no command search path, no transport subprocess or stdio peer.
    proc = subprocess.run([args.binary, *arguments], env=dict(os.environ, PATH=str(work / "empty")),
                          cwd=work, stdin=subprocess.DEVNULL, capture_output=True, text=True,
                          timeout=args.timeout)
    if proc.returncode != expected:
        raise AssertionError(f"observer {arguments[0]} exited {proc.returncode}, expected {expected}\n"
                             f"stdout: {proc.stdout}\nstderr: {proc.stderr}")
    lines = proc.stdout.splitlines()
    if preamble is not None and (not lines or lines.pop(0) != preamble):
        raise AssertionError(f"missing native connection diagnostic {preamble!r}")
    if diagnostic is not None:
        if not lines or lines.pop() != diagnostic:
            raise AssertionError(f"missing native diagnostic {diagnostic!r}")
    return receipts("\n".join(lines))


def live_kura_tip(command, timeout):
    """Retry a concurrent Kura append and require a complete authenticated export."""
    deadline = time.monotonic() + timeout
    while True:
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("live Kura did not retain a stable view during certification")
        result = subprocess.run(command, capture_output=True, text=True, timeout=remaining)
        if result.returncode == 0:
            return json.loads(result.stdout)
        if result.stderr.strip() != 'Error: Invalid("held or named source changed")':
            raise RuntimeError(f"Kura checkpoint export failed: {result.stderr.strip()}")
        time.sleep(min(0.25, remaining))


def from_validators(args, checkpoint_cmd, network_dir, height, minimum_payload, epoch, sizes=None,
                    source_receipts=None):
    verified = []
    payload_sizes = set()
    originals = []
    for index in range(4):
        kura = network_dir / f"nodes/peer{index}/state/kura/blocks/canonical"
        doc = live_kura_tip([*checkpoint_cmd, "--store", kura, "--tip", str(height)], args.timeout)
        if doc["payload_len"] < minimum_payload or doc["epoch"] != epoch:
            raise AssertionError(f"unexpected validator payload/epoch at {height}: {doc}")
        payload_sizes.add(doc["payload_len"])
        verified.append((doc["height"], doc["core_hash"], doc["result"]))
        originals.append(doc)
    if len(set(verified)) != 1 or len(payload_sizes) != 1:
        raise AssertionError(f"validator disagreement at height {height}: {verified}")
    if any(receipt != originals[0] for receipt in originals[1:]):
        raise AssertionError(f"validator Kura receipt fields differ at height {height}")
    if source_receipts is not None:
        source_receipts[height] = originals
    if sizes is not None:
        sizes[height] = payload_sizes.pop()
    return verified[0]


def check_failover(args, work, net, checkpoint, profile, secret, expected, alternate_index=1, primary_index=0):
    """Keep the primary validator unreachable and sync from a second pinned identity."""
    def config(index):
        return tomllib.loads((net / f"peer{index}.toml").read_text())

    def origin(model):
        return "http://" + model["torii"]["address"].removeprefix("addr:").split("#")[0]

    first, second = config(primary_index), config(alternate_index)
    backup, backup_secret = work / "alternate.profile", work / "alternate.key"
    subprocess.run([args.profile, net / "observer.toml", net / "genesis.signed.nrt",
                    second["public_key"], backup, backup_secret], check=True, timeout=args.timeout,
                   stdout=subprocess.DEVNULL)
    try:
        if not filecmp.cmp(secret, backup_secret, shallow=False):
            raise AssertionError("alternate profile must use the same observer identity")
    finally:
        backup_secret.unlink()
    with socket.socket() as closed_port:
        closed_port.bind(("127.0.0.1", 0))
        port = closed_port.getsockname()[1]
        original = bytearray(profile.read_bytes())
        if original[:4] != b"MKP1":
            raise AssertionError("unexpected public peer profile")
        original[132:134] = port.to_bytes(2, "big")
        unavailable = work / "unreachable.profile"
        unavailable.write_bytes(original)
        history = work / "failover-history"
        invocation = ("follow", checkpoint, history, str(expected[0]), unavailable, secret, origin(first))
        # A repeated identity or an unpaired endpoint must fail before the network dial.
        for extra in ([profile, origin(first)], [backup]):
            if native(args, work, *invocation, *extra, expected=13) or list(history.glob("*.sync")):
                raise AssertionError("invalid peer set advanced the journal")
        observed = native(args, work, *invocation, backup, origin(second), preamble="TCP connection failed")
    if observed != [expected] or native(args, work, "replay", checkpoint, history) != observed:
        raise AssertionError(f"alternate validator returned different history: {observed}")
    print(f"The follower reached H{expected[0]} through the second pinned validator with the first offline.", flush=True)


def check_continuous(args, work, command, net, origin, profile, secret, controller, tip, epoch,
                     sizes, source_receipts, exact_frame=None, boundary=None):
    history = work / "continuous-history"
    shutil.copytree(work / "history", history)
    invocation = [args.binary, "follow", work / "anchor.json", history, "forever", profile, secret, origin]
    expected = []
    through = tip + (2 if exact_frame else 1)
    # The foreground node has already reached the current tip. The same PID
    # must remain available while the chain is idle and follow its next block.
    with (work / "continuous.log").open("w") as log:
        follower = subprocess.Popen(invocation, cwd=work, env={**os.environ, "PATH": ""},
                                    stdin=subprocess.DEVNULL, stdout=log, stderr=subprocess.STDOUT)
        try:
            time.sleep(2)
            if follower.poll() is not None:
                raise AssertionError(f"continuous follower exited at the current tip: {follower.returncode}")
            for height in range(tip + 1, through + 1):
                wire = exact_frame or (2048 if args.wire_load_bytes else 0)
                advance(controller, height, wire_bytes=wire, wire_count=1 if exact_frame else 2)
                minimum = BLOCK_CAP if exact_frame else 0
                current_epoch = epoch + int(boundary is not None and height > boundary)
                expected.append(from_validators(args, command, net, height, minimum, current_epoch,
                                                sizes, source_receipts))
                if exact_frame and sizes[height] != BLOCK_CAP:
                    raise AssertionError(f"unexpected certified proposal length at H{height}")
                deadline = time.monotonic() + args.timeout
                record = history / f"{height:020}.sync"
                while not record.is_file():
                    if follower.poll() is not None or time.monotonic() >= deadline:
                        raise AssertionError(f"continuous follower did not publish H{height}")
                    time.sleep(0.2)
                if follower.poll() is not None:
                    raise AssertionError("continuous follower exited after publishing a new tip")
        finally:
            if follower.poll() is None:
                follower.terminate()
            follower.wait(timeout=30)
    replay = native(args, work, "replay", work / "anchor.json", history)
    if replay[-len(expected):] != expected:
        raise AssertionError("continuous journal differs from Rust after process restart")
    print(f"Continuous native follower persisted through H{through} and replayed the Rust receipts.", flush=True)
    return history, expected


def retain_public_kura(args, net, canonical, destination, target, receipts):
    """Check the public validator snapshot independently before destroying the network."""
    destination.mkdir(mode=0o700)
    archive = destination / "canonical"
    archive.mkdir(mode=0o700)
    for name in ("blocks.count.norito", "blocks.data", "blocks.index", "blocks.hashes"):
        shutil.copyfile(canonical / name, archive / name)
    for name in ("genesis.signed.nrt", "genesis.expected_hash"):
        shutil.copyfile(net / name, destination / name)
    command = [args.checkpoint, "--genesis", destination / "genesis.signed.nrt", "--genesis-hash",
               (destination / "genesis.expected_hash").read_text().strip(), "--chain-id",
               "makoto-local-observer", "--store", archive, "--receipts", str(target)]
    frozen = json.loads(subprocess.check_output(command, timeout=args.timeout))
    if frozen != [receipts[h][0] for h in range(2, target + 1)]:
        raise AssertionError("retained canonical files differ from the live validator receipts")


def capture_public_history(destination, checkpoint, history, binary, verified, sizes,
                           source_receipts=None, workload=None, kura=None):
    """Publish only the verified public archive, checkpoint and independent Rust receipts."""
    with tempfile.TemporaryDirectory(prefix=".makoto-capture-", dir=destination.parent) as tmp:
        out = Path(tmp) / "capture"
        out.mkdir()
        shutil.copy2(checkpoint, out / "checkpoint.json")
        journal = out / "history"
        journal.mkdir()
        for height, _, _ in verified:
            name = f"{height:020d}.sync"
            shutil.copy2(history / name, journal / name)
        results = {"observer_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                   "rust_validators": 4, "heights": [
                       {"height": h, "core_hash": core, "result": result, "proposal_bytes": sizes[h]}
                       for h, core, result in verified]}
        if source_receipts is not None:
            validators = {f"peer{i}": [source_receipts[h][i] for h, _, _ in verified]
                          for i in range(4)}
            (out / "rust-kura-receipts.json").write_text(json.dumps(validators, indent=2) + "\n")
        if workload is not None:
            results["signed_workload"] = workload
        if kura is not None:
            shutil.copytree(kura / "canonical", out / "canonical")
            for name in ("genesis.signed.nrt", "genesis.expected_hash"):
                shutil.copyfile(kura / name, out / name)
        (out / "comparison.json").write_text(json.dumps(results, indent=2) + "\n")
        files = sorted(path for path in out.rglob("*") if path.is_file())
        with (out / "SHA256SUMS").open("w") as manifest:
            for path in files:
                with path.open("rb") as stream:
                    digest = hashlib.file_digest(stream, "sha256").hexdigest()
                manifest.write(f"{digest}  {path.relative_to(out)}\n")
        if destination.exists():
            raise FileExistsError(destination)
        out.rename(destination)


def check(args, work):
    history, checkpoint = work / "history", work / "anchor.json"
    profile, secret = work / "peer.profile", work / "observer.key"
    (work / "empty").mkdir()
    expected = []
    sizes = {}
    source_receipts = {}
    workload = None
    with validators(args) as (controller, info):
        net = Path(info["network"])
        genesis = net / "genesis.signed.nrt"
        if args.single_wire_transaction:
            manifest = json.loads((net / "genesis.json").read_text())
            params, = [tx["parameters"] for tx in manifest["transactions"] if tx.get("parameters")]
            workload = {"signed_transactions": 1, "canonical_transaction_bytes": args.wire_load_bytes,
                        "block_cap_bytes": params["sumeragi"]["max_block_bytes"],
                        "transaction_cap_bytes": params["transaction"]["max_tx_bytes"],
                        "decompressed_cap_bytes": params["transaction"]["max_decompressed_bytes"]}
        command = [args.checkpoint, "--genesis", genesis, "--genesis-hash",
                   (net / "genesis.expected_hash").read_text().strip(), "--chain-id",
                   "makoto-local-observer"]
        subprocess.run([args.profile, net / "observer.toml", genesis, info["remote"], profile,
                        secret], cwd=net, check=True, timeout=args.timeout)
        current_height = int(info.get("height", 1))
        if current_height < 2:
            advance(controller, 2, wire_bytes=2048 if args.wire_load_bytes else 0)
            current_height = 2
        large_height = max(3, current_height + 1)
        checkpoint.write_bytes(subprocess.check_output(
            [*command, "--store", info["validator_store"], "--last-height", "3"], timeout=args.timeout))
        first_epoch = json.loads(checkpoint.read_text())["epochs"][0]
        boundary = first_epoch["last"]
        calibration_height = large_height if args.exact_wire_limit else None
        if args.exact_wire_limit:
            large_height += 1
        target = large_height if args.exact_wire_limit else (boundary + 1 if args.npos_epoch_blocks else 3)
        if args.npos_epoch_blocks and boundary > args.npos_epoch_blocks + 1:
            raise AssertionError(f"validator genesis did not use the requested short epoch: {boundary}")
        torii = tomllib.loads((net / "peer0.toml").read_text())["torii"]["address"]
        origin = "http://" + torii.removeprefix("addr:").split("#")[0]
        for height in range(2, target + 1):
            wire_bytes = args.wire_load_bytes if height == large_height else 0
            if height == calibration_height:
                wire_bytes = CALIBRATION_FRAME
            if args.exact_wire_limit and height == large_height:
                wire_bytes = calibrated_wire_frame(sizes[calibration_height])
                workload.update(canonical_transaction_bytes=wire_bytes, calibration_height=calibration_height,
                                calibration_frame_bytes=CALIBRATION_FRAME, active_lane_policy_count=513)
            size = args.large_bytes if height == large_height and not wire_bytes else 0
            if height > current_height:
                advance(controller, height, size, wire_bytes or (2048 if args.wire_load_bytes else 0),
                        wire_count=1 if args.single_wire_transaction and wire_bytes else 2)
                current_height = height
            epoch = first_epoch["epoch"] + int(height > boundary)
            expected.append(from_validators(args, command, net, height, max(size, wire_bytes - 128),
                                            epoch, sizes, source_receipts))
            if args.exact_wire_limit and height == large_height and sizes[height] != BLOCK_CAP:
                raise AssertionError(f"stock validators committed {sizes[height]} bytes, expected {BLOCK_CAP}")
            if height == boundary + 1:
                prior = native(args, work, "sync", checkpoint, history, str(height), profile, secret,
                               expected=64, diagnostic="epoch boundary requires a Torii origin")
                if prior != expected[:-1] or (history / f"{height:020}.sync").exists() or (history / ".pending-makoto").exists():
                    raise AssertionError("missing boundary evidence advanced or left a partial archive")
            if args.failover and height == 2:
                check_failover(args, work, net, checkpoint, profile, secret, expected[-1])
            if height in {2, calibration_height, large_height, boundary, target}:
                operation = "follow" if args.exact_wire_limit else "sync"
                result = native(args, work, operation, checkpoint, history, str(height), profile, secret, origin)
                if result != expected:
                    raise AssertionError(f"native observer differs from Rust through height {height}: {result}")
                if not (history / f"{height:020}.sync").is_file():
                    raise AssertionError(f"height {height} was not persisted")
                print(f"Native Makoto matched all four Kura proofs at height {height}, epoch {epoch}, "
                      f"{sizes[height]:,} proposal bytes.", flush=True)
        if args.continuous:
            epoch = first_epoch["epoch"]
            frame = workload["canonical_transaction_bytes"] if args.exact_wire_limit else None
            followed, successors = check_continuous(args, work, command, net, origin, profile, secret,
                                                    controller, target, epoch, sizes, source_receipts, frame, boundary)
            if args.exact_wire_limit:
                history = followed
                expected.extend(successors)
                target = successors[-1][0]
        if args.capture is not None:
            retain_public_kura(args, net, Path(info["validator_store"]), work / "public-kura",
                               target, source_receipts)
    # The network is stopped. Replay reads only the trusted checkpoint and native journal.
    profile.unlink()
    secret.unlink()
    if native(args, work, "replay", checkpoint, history) != expected:
        raise AssertionError("offline replay differs from both live runs")
    damaged = work / "damaged"
    shutil.copytree(history, damaged)
    path = damaged / f"{target:020}.sync"
    with path.open("r+b") as file:
        file.seek(-1, os.SEEK_END)
        altered = file.read(1)[0] ^ 1
        file.seek(-1, os.SEEK_END)
        file.write(bytes([altered]))
    result = native(args, work, "replay", checkpoint, damaged, expected=10)
    if result != expected[:-1]:
        raise AssertionError("replay certified a height with an altered payload")
    if target == boundary + 1:
        shutil.copyfile(history / f"{target:020}.sync", path)
        with path.open("r+b") as record:
            length = int.from_bytes(record.read(4), "little")
            if not 221 < length <= 65536:
                raise AssertionError("missing original boundary result")
            record.seek(4 + length - 1)
            changed = record.read(1)[0] ^ 1
            record.seek(-1, os.SEEK_CUR)
            record.write(bytes([changed]))
        if native(args, work, "replay", checkpoint, damaged, expected=15) != expected[:-1]:
            raise AssertionError("replay crossed a forged authority boundary")
    if args.capture is not None:
        capture_public_history(args.capture, checkpoint, history, args.binary, expected, sizes,
                               source_receipts, workload, work / "public-kura")
    print(f"Offline replay matched through height {target} and rejected damaged evidence.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("irohad", "kagami"):
        parser.add_argument("--" + name, required=True, type=Path)
    parser.add_argument("--iroha", type=Path, help="Rust CLI for the default workload")
    parser.add_argument("--checkpoint", type=Path, default=ROOT / "target/debug/examples/makoto_peer_checkpoint")
    parser.add_argument("--profile", type=Path, default=ROOT / "target/debug/examples/makoto_peer_profile")
    parser.add_argument("--binary", type=Path, default=ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer")
    parser.add_argument("--capture", type=Path, help="retain the verified public journal and all-four Rust comparison in a new directory")
    parser.add_argument("--failover", action="store_true", help="check a second pinned validator with the first unreachable")
    parser.add_argument("--continuous", action="store_true", help="follow another live block, or two consecutive full proposals with --exact-wire-limit")
    parser.add_argument("--wire-load-bytes", type=int, default=0,
                        help="submit this total canonical transaction frame size (default two signed transactions)")
    parser.add_argument("--single-wire-transaction", action="store_true",
                        help="sign a disposable genesis with a sufficient single-transaction cap to keep the wire workload in one block")
    parser.add_argument("--exact-wire-limit", action="store_true",
                        help="qualify exactly 16 MiB on NPoS using active DA lane policies and a measured signed transaction")
    parser.add_argument("--load-driver", type=Path, default=ROOT / "target/debug/examples/makoto_block_workload")
    parser.add_argument("--large-bytes", type=int, default=900_000,
                        help="bytes of signed transaction metadata to include in the test block")
    parser.add_argument("--beacon-bootstrap", type=Path,
                        default=ROOT / "target/debug/taira_beacon_bootstrap",
                        help="Rust local threshold-beacon ceremony executable for the NPoS run")
    parser.add_argument("--beacon-seat-daemon", type=Path,
                        help="iroha3d_taira seat executable, by default next to iroha3d")
    parser.add_argument("--npos-epoch-blocks", type=int,
                        help="generate a short signed NPoS epoch and sync into its successor")
    parser.add_argument("--timeout", type=int, help="per-operation timeout in seconds")
    args = parser.parse_args()
    if args.exact_wire_limit:
        if args.wire_load_bytes not in (0, TX_BUDGET):
            parser.error("--exact-wire-limit uses the normal 16,711,680-byte transaction selection budget")
        args.single_wire_transaction = True
        args.wire_load_bytes = TX_BUDGET
        if args.npos_epoch_blocks is None:
            args.npos_epoch_blocks = 64
    if args.single_wire_transaction and not 512 <= args.wire_load_bytes <= 16_711_680:
        parser.error("--single-wire-transaction needs --wire-load-bytes between 512 and 16711680")
    if args.capture is not None:
        args.capture = args.capture.resolve()
        if args.capture.exists() or not args.capture.parent.is_dir():
            parser.error("--capture needs a new directory in an existing parent")
    if args.timeout is None:
        args.timeout = 900 if args.npos_epoch_blocks or args.wire_load_bytes else 240
    if args.iroha:
        args.iroha = args.iroha.resolve(strict=True)
    elif not args.wire_load_bytes:
        parser.error("pass --iroha or select the Rust SDK workload with --wire-load-bytes")
    for name in ("irohad", "kagami", "checkpoint", "profile", "binary"):
        setattr(args, name, getattr(args, name).resolve(strict=True))
    if args.wire_load_bytes:
        args.load_driver = args.load_driver.resolve(strict=True)
    if args.npos_epoch_blocks is not None:
        args.beacon_bootstrap = args.beacon_bootstrap.resolve(strict=True)
        args.beacon_seat_daemon = (args.beacon_seat_daemon or args.irohad.with_name("iroha3d_taira")).resolve(strict=True)
    with tempfile.TemporaryDirectory(prefix="makoto-native-peer-") as temp:
        check(args, Path(temp))


if __name__ == "__main__":
    main()
