"""Attach a fresh nonvoting identity to an eight-daemon loopback NPoS qualification."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import subprocess
import tempfile
import time
import tomllib

from check_genesis_roster import anchor_command
from check_native_peer import ROOT, receipts
from check_transfer_state import same_except_commit_qc, stored_block


def toml_value(value):
    if isinstance(value, dict):
        return "{" + ", ".join(json.dumps(k) + " = " + toml_value(v) for k, v in value.items()) + "}"
    if isinstance(value, list):
        return "[" + ", ".join(map(toml_value, value)) + "]"
    return json.dumps(value, ensure_ascii=False)


def merge(base, layer):
    for key, value in layer.items():
        if key in base and isinstance(base[key], dict) and isinstance(value, dict):
            merge(base[key], value)
        else:
            base[key] = value


def loopback(value):
    bare = value.removeprefix("addr:").split("#")[0]
    host, port = bare.rsplit(":", 1)
    if host != "127.0.0.1" or not 0 < int(port) < 65536:
        raise ValueError("the qualification requires an IPv4 loopback listener")
    return host, int(port)


def start_fields(peer):
    # The base layer owns the validator's secret keys. Read only the shared layers and
    # the independent signed genesis. The Rust listeners report their endpoints publicly.
    final = tomllib.loads((peer / "run-1-config.toml").read_text())
    public = {}
    for item in final["extends"]:
        if item == "config.base.toml":
            continue
        if not re.fullmatch(r"run-1-config\.layer-\d+\.toml", item):
            raise ValueError("unexpected qualification config layer")
        layer = tomllib.loads((peer / item).read_text())
        merge(public, {k: v for k, v in layer.items() if k in {
            "chain", "genesis", "trusted_peers", "trusted_peers_pop", "nexus", "confidential", "crypto",
        }})
    genesis = peer / "run-1-genesis.nrt"
    return public, genesis


def torii_origin(peer):
    # Test logger may use pretty output with ANSI color. Bindings are public status information.
    for stream in ("stdout", "stderr"):
        path = peer / f"run-1-{stream}.log"
        if not path.exists():
            continue
        with path.open(errors="replace") as log:
            for line in log:
                if "Torii bound and listening" in line:
                    plain = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", line)
                    match = re.search(r"127\.0\.0\.1:\d+", plain)
                    if match:
                        host, port = loopback(match[0])
                        return f"http://{host}:{port}"
    return None


def profile(args, work, config, genesis, peer_public):
    identity = work / "identity"
    with socket.socket() as p2p, socket.socket() as torii:
        p2p.bind(("127.0.0.1", 0))
        torii.bind(("127.0.0.1", 0))
        subprocess.run(
            [args.kagami, "node", "init", "--dir", identity,
             "--public-address", f"127.0.0.1:{p2p.getsockname()[1]}",
             "--api-address", f"127.0.0.1:{torii.getsockname()[1]}"],
            stdout=subprocess.DEVNULL, check=True,
        )
    own = tomllib.loads((identity / "config.toml").read_text())
    # Keep all input peers loopback, including the endpoint actually encoded into MKP1.
    for entry in config["trusted_peers"]:
        public_key, address = entry.split("@", 1)
        if public_key == own["public_key"]:
            raise ValueError("observer public key coincides with a validator")
        loopback(address)
    own_address = own["network"]["public_address"]
    observer = {
        **config, "genesis": {k: config["genesis"][k] for k in ("public_key", "expected_hash")},
        "data_dir": str(identity.resolve()), "public_key": own["public_key"],
        "network": dict(address=own_address, public_address=own_address),
        "torii": dict(address=own["torii"]["address"]), "sumeragi": dict(role="observer"),
    }
    conf = work / "observer.toml"
    conf.write_text("".join(k + " = " + toml_value(v) + "\n" for k, v in observer.items()))
    out, key = work / "peer.profile", work / "observer.key"
    subprocess.run([args.profile, conf, genesis, peer_public, out, key], check=True, cwd=work)
    if key.stat().st_mode & 0o077:
        raise ValueError("observer identity file must be owner-private")
    return out, key


def rust_finished(log_path):
    if not log_path.is_file():
        return False
    with log_path.open("rb") as log:
        log.seek(max(0, log_path.stat().st_size - 16384))
        return re.search(rb"(?m)^test result: (ok|FAILED)\.", log.read()) is not None


def wait(args, deadline):
    if rust_finished(args.test_log):
        raise RuntimeError("the Rust rotation qualification has finished")
    if time.monotonic() >= deadline:
        raise TimeoutError("the Rust qualification did not publish its checkpoint before the deadline")
    time.sleep(2)


def validator_stores(root):
    networks = [root] if root.name.startswith("irohad_test_network_") else root.glob("irohad_test_network_*")
    for network in networks:
        for genesis in network.glob("*/run-1-genesis.nrt"):
            peer = genesis.parent
            index = peer / "storage/blocks/canonical/blocks.index"
            if index.is_file() and (peer / "run-1-config.toml").is_file():
                yield peer, index


def wait_for_root(args, deadline):
    while True:
        genesis_peer = None
        if getattr(args, "ledger_wire", False) and args.test_log.exists():
            match = re.search(r'mnemonic=([a-z_]+) role="genesis"', args.test_log.read_text(errors="replace"))
            if match:
                genesis_peer = match[1]
        for peer, index in validator_stores(args.network_root):
            if genesis_peer and peer.name != genesis_peer:
                continue
            if index.stat().st_size >= 32:
                url = torii_origin(peer)
                if url:
                    return peer, index, url
        wait(args, deadline)


def store_generation(directory):
    paths = (
        directory / "blocks.count.norito", directory / "blocks.index",
        directory / "blocks.hashes", directory / "blocks.data",
    )
    return tuple((s.st_ino, s.st_mtime_ns, s.st_size) for s in map(Path.stat, paths))


def from_kura(deadline, store, command, *mode):
    # Kura authenticates a consistent generation and refuses if the validator appends during the read.
    while True:
        before = store_generation(store)
        result = subprocess.run([*command, "--store", store, *mode], capture_output=True)
        if result.returncode == 0:
            return result.stdout
        if before == store_generation(store):
            # An append can already have written its journals when we first sample
            # them. The commit marker is published last. Only retry a new generation.
            message = result.stderr.decode(errors="replace").strip()
            transitional = ('Invalid("published marker boundary")',
                            'Invalid("exact committed journal lengths")',
                            'Invalid("uncommitted data suffix")')
            if not any(cause in message for cause in transitional):
                raise RuntimeError(message)
            retry_until = min(deadline, time.monotonic() + 5)
            while before == store_generation(store) and time.monotonic() < retry_until:
                time.sleep(0.1)
            if before == store_generation(store):
                raise RuntimeError(message)
        if time.monotonic() >= deadline:
            raise TimeoutError("the Kura evidence changed throughout the verification window")
        time.sleep(2)


def check(args):
    os.umask(0o077)
    args.work = args.work.resolve()
    args.network_root = args.network_root.resolve()
    args.work.mkdir(mode=0o700)
    deadline = time.monotonic() + args.wait_seconds
    peer, index, origin = wait_for_root(args, deadline)
    config, genesis = start_fields(peer)
    remote = config["trusted_peers"][0].split("@", 1)[0]
    command = [args.checkpoint, "--genesis", genesis, "--genesis-hash", config["genesis"]["expected_hash"],
               "--chain-id", config["chain"]]
    anchor = args.work / "anchor.json"
    archive = args.work / "history"
    anchor.write_bytes(from_kura(deadline, index.parent, command, "--last-height", "2"))
    checkpoint = json.loads(anchor.read_bytes())
    if checkpoint["height"] != 1 or len(checkpoint["epochs"]) != 1:
        raise ValueError("the live check requires a genesis-only checkpoint")
    epoch = checkpoint["epochs"][0]["last"]
    if epoch != 64 or len(checkpoint["epochs"][0]["roster"]) != 4:
        raise ValueError("the signed genesis differs from the 64-block four-seat qualification")
    if args.ledger_wire:
        anchor = native_genesis_anchor(args.binary, genesis, checkpoint, config["chain"],
                                      config["genesis"]["public_key"], config["genesis"]["expected_hash"],
                                      args.work / "signed-genesis")
        return sync_ledger(args, deadline, index, origin, anchor, command, epoch)
    peer_profile, key = profile(args, args.work, config, genesis, remote)
    print(f"Attaching fresh observer to {remote} via {origin}", flush=True)
    sync(args, deadline, index, origin, anchor, archive, peer_profile, key, command, epoch)


def native_genesis_anchor(binary, genesis, checkpoint, chain, issuer, expected_hash, native_anchor):
    """Compare the issuer-authenticated native bootstrap with the stock genesis-only checkpoint."""
    native_anchor.mkdir(mode=0o700)
    if not re.fullmatch(r"ed0120[0-9A-Fa-f]{64}", issuer):
        raise ValueError("the stock test requires the pinned Ed25519 genesis issuer")
    signed = genesis.read_bytes()
    digest = hashlib.sha256(signed).hexdigest()
    subprocess.run([binary, anchor_command(checkpoint), genesis, digest, checkpoint["execution_result"],
                    native_anchor, chain, issuer[6:].lower()],
                   env={**os.environ, "PATH": ""}, check=True, timeout=180)
    encoded = json.loads((native_anchor / "checkpoint.json").read_text())
    expected = {**checkpoint, "iroha_block_hash": checkpoint["block_hash"],
                "genesis_hash": checkpoint["block_hash"], "chain_id_hex": chain.encode().hex()}
    if encoded != expected:
        raise ValueError("native genesis checkpoint differs from the stock independent bootstrap")
    (native_anchor / "genesis.signed.nrt").write_bytes(signed)
    (native_anchor / "trust.json").write_text(json.dumps(dict(sha256=digest,
        issuer=issuer, chain=chain, expected_hash=expected_hash,
        execution_result=checkpoint["execution_result"]), indent=2) + "\n")
    return native_anchor / "checkpoint.json"


def run_follow(args, deadline, native, live_log, env):
    with live_log.open("w") as output:
        proc = subprocess.Popen(native, stdin=subprocess.DEVNULL, cwd=args.work, env=env,
                                stdout=output, stderr=subprocess.STDOUT)
        try:
            closed_since = None
            while proc.poll() is None:
                now = time.monotonic()
                if now >= deadline:
                    raise TimeoutError(f"native follow exceeded its deadline. See {live_log}")
                # The Rust harness reports its result after closing the validators.
                # Allow an in-flight block to finish before interrupting our own follower.
                if rust_finished(args.test_log):
                    if closed_since is None:
                        closed_since = now
                    if now - closed_since > 60:
                        raise RuntimeError(f"the Rust network closed before native follow returned. See {live_log}")
                time.sleep(min(2, deadline - now))
        finally:
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
            proc.wait()
    if proc.returncode:
        raise RuntimeError(f"native follow exited with status {proc.returncode}. See {live_log}")


def sync(args, deadline, index, origin, anchor, archive, peer_profile, key, command, epoch):
    env = dict(os.environ, PATH="")
    final = 3 * epoch + 1
    live_log = args.work / "follow.log"
    native = [args.binary, "follow", anchor, archive, str(final), peer_profile, key, origin]
    run_follow(args, deadline, native, live_log, env)
    key.unlink()
    peer_profile.unlink()
    (args.work / "observer.toml").unlink()
    shutil.rmtree(args.work / "identity")
    rows = receipts("\n".join(line for line in live_log.read_text().splitlines()
                              if line.startswith("certified ")))
    if [row[0] for row in rows] != list(range(2, final + 1)):
        raise ValueError("native receipt heights are incomplete")
    print(f"Native P2P H{final} hash {rows[-1][1]}", flush=True)
    replay = subprocess.check_output([args.binary, "replay", anchor, archive], env=env,
                                     cwd=args.work, stdin=subprocess.DEVNULL, text=True)
    if receipts(replay) != rows:
        raise ValueError("native replay differs from direct P2P sync")
    compare_quiescent(args, deadline, index, command, epoch, rows)


def sync_ledger(args, deadline, index, origin, anchor, command, epoch):
    """Use the stock network's full-ledger reader and verify every live original against Kura."""
    env = dict(os.environ, PATH="")
    final = ledger_target(epoch, getattr(args, "through", None))
    log = args.work / "follow.log"
    archive = args.work / "wires"
    archive.mkdir(mode=0o700)
    # ALICE_ID is the public disposable full-ledger reader in this test network.
    sample = (ROOT / "crates/iroha_test_samples/src/lib.rs").read_text()
    pattern = r'ALICE_KEYPAIR,\s*"ed0120[0-9A-F]{64}",\s*"802620([0-9A-F]{64})"'
    matched = re.search(pattern, sample)
    if not matched:
        raise ValueError("missing disposable Ed25519 test-network reader")
    with tempfile.TemporaryDirectory(prefix="rotation-read-") as private:
        key = Path(private) / "reader.seed"
        key.write_bytes(bytes.fromhex(matched[1]))
        key.chmod(0o600)
        live = [args.binary, "follow-wire", anchor, archive, origin, key, str(final)]
        print(f"Following finalized executed blocks over signed Torii reads from {origin}", flush=True)
        run_follow(args, deadline, live, log, env)
    rows = receipts(log.read_text())
    if [r[0] for r in rows] != list(range(2, final + 1)):
        raise ValueError("incomplete live Torii receipt chain")
    replay = subprocess.check_output([args.binary, "replay-wire", anchor, archive, str(final)],
                                     env=env, cwd=args.work, text=True, stdin=subprocess.DEVNULL)
    if receipts(replay) != rows:
        raise ValueError("offline wire replay differs from the live signed ledger reads")
    first = compare_quiescent(args, deadline, index, command, epoch, rows)
    for _, other in validator_stores(args.network_root):
        if other != first and other.stat().st_size // 16 >= final:
            peer_rows = json.loads(from_kura(deadline, other.parent, command, "--receipts", str(final)))
            if [(r["height"], r["core_hash"], r["result"]) for r in peer_rows] != rows:
                raise ValueError("independent validator disagrees with the archived chain")
            for height, _, _ in rows:
                wire = (archive / f"{height}.wire").read_bytes()
                if stored_block(index.parent, height, 1) != wire:
                    raise ValueError(f"H{height} stream differs from serving validator Kura")
                if not same_except_commit_qc(wire, stored_block(other.parent, height, 1)):
                    raise ValueError(f"H{height} original block differs outside the CommitQC")
            (args.work / "second-rust-receipts.json").write_text(json.dumps(peer_rows))
            return
    raise ValueError("missing independent validator Kura at the final height")


def compare_quiescent(args, deadline, index, command, epoch, rows):
    # The Rust scenario exercises withdrawals after H193. Wait for its normal
    # shutdown so that Kura can authenticate a complete, stable set of journals.
    while not rust_finished(args.test_log):
        remaining = deadline - time.monotonic()
        if remaining <= 0:
            raise TimeoutError("the Rust validators did not close before the Kura verification deadline")
        time.sleep(min(2, remaining))
    if not re.search(r"(?m)^test result: ok\. 1 passed\b", args.test_log.read_text(errors="replace")):
        raise ValueError("the stock Rust rotation qualification failed")
    final = ledger_target(epoch, getattr(args, "through", None))
    if index.stat().st_size // 16 < final:
        # The scenario deliberately takes one candidate offline.
        index = next((p for _, p in validator_stores(args.network_root)
                      if p.stat().st_size // 16 >= final), None)
        if index is None:
            raise ValueError(f"the Rust qualification retained no canonical store through H{final}")
    proof = from_kura(deadline, index.parent, command, "--receipts", str(final))
    for actual, expected in zip(rows, json.loads(proof), strict=True):
        height, digest, execution = actual
        if (height, digest, execution) != (expected["height"], expected["core_hash"], expected["result"]):
            raise ValueError(f"native and Rust receipt mismatch at H{height}")
        seats = 7 if 2 * epoch < height <= 3 * epoch else 4
        if expected["epoch"] != (height - 1) // epoch or expected["seats"] != seats:
            raise ValueError(f"unqualified roster at H{height}")
    (args.work / "native-receipts.json").write_text(json.dumps(rows))
    (args.work / "rust-receipts.json").write_bytes(proof)
    print(f"All {len(rows)} live and replayed Makoto receipts match the Rust 4→7→4 chain.", flush=True)
    return index


def ledger_target(epoch, requested):
    rotation = 3 * epoch + 1
    if requested is None:
        return rotation
    if not rotation <= requested < 1 << 64:
        raise ValueError(f"the rotation test must cover the elected committee through H{rotation}")
    return requested


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ledger-wire", action="store_true", help="follow signed Torii executed-block reads")
    parser.add_argument("--through", type=int, help="continue the signed block stream past the 4→7→4 election")
    parser.add_argument("--network-root", required=True, type=Path,
                        help="dedicated TEST_NETWORK_TMP_DIR of the running eight-daemon rotation test")
    parser.add_argument("--test-log", type=Path, required=True, help="stdout/stderr log of the Rust test")
    parser.add_argument("--work", type=Path, required=True, help="new owner-private observer directory")
    defaults = {
        "binary": ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer",
        "kagami": ROOT / "target/debug/kagami",
        "profile": ROOT / "target/debug/examples/makoto_peer_profile",
        "checkpoint": ROOT / "target/debug/examples/makoto_peer_checkpoint",
    }
    for name, executable in defaults.items():
        parser.add_argument("--" + name, type=lambda value: Path(value).resolve(), default=executable)
    parser.add_argument("--wait-seconds", type=int, default=86400)
    args = parser.parse_args()
    if args.through is not None and not args.ledger_wire:
        parser.error("--through applies to --ledger-wire")
    check(args)
