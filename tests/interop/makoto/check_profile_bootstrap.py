"""Bootstrap a native observer with public policy and verify it against four stock validators."""

import argparse
import filecmp
import hashlib
import json
import os
import re
from pathlib import Path
import shutil
import stat
import subprocess
import tempfile
import time
import tomllib

import check_native_peer as live
from check_genesis_roster import anchor_command


def policy_from_stock(data):
    """Decode the public inputs emitted by makoto-iroha-p2p's stock Rust policy oracle."""
    if len(data) < 118 or len(data) != 118 + 32 * data[117] or data[117] > 8 or data[116] > 1:
        raise ValueError("invalid stock release-policy selection")
    profiles = [data[i:i + 32].hex() for i in range(118, len(data), 32)]
    if any(a >= b for a, b in zip(profiles, profiles[1:])):
        raise ValueError("stock host profile identities must be strictly increasing")
    return {
        "nexus_policy": data[48:80].hex(), "confidential_policy": data[80:112].hex(),
        "rules_version": int.from_bytes(data[112:116], "little"), "sm_enabled": bool(data[116]),
        "host_profiles": profiles,
    }


def observer_identity(source, destination):
    """Translate only this fixture's owner-provisioned BLS-normal identity into raw key bytes."""
    fd = os.open(source, os.O_RDONLY | os.O_CLOEXEC | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as stream:
        info = os.fstat(stream.fileno())
        if not stat.S_ISREG(info.st_mode) or info.st_mode & 0o077 or info.st_uid != os.geteuid():
            raise ValueError("expected a private Kagami observer identity file")
        text = stream.read(72)
    if len(text) != 71 or text[-1:] != b"\n" or text[:6].lower() != b"892620":
        raise ValueError("expected one canonical BLS-normal private multihash")
    raw = bytes.fromhex(text[6:-1].decode("ascii"))
    if len(raw) != 32:
        raise ValueError("unexpected identity width")
    fd = os.open(destination, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(fd, "wb") as key:
        key.write(raw)


def run_native(binary, work, *argv, timeout, expected=0):
    """Keep the native observer independent of the test tools and reference processes."""
    command = subprocess.run([binary, *argv], cwd=work, env={**os.environ, "PATH": ""},
                             stdin=subprocess.DEVNULL, capture_output=True, text=True, timeout=timeout)
    if command.returncode != expected:
        raise RuntimeError(f"native {argv[0]} exited {command.returncode}, expected {expected}: "
                           f"{command.stdout[-640:]} {command.stderr[-320:]}")
    return command.stdout


def exercise(args, work, net, remote, scratch, advance):
    """Generate bootstrap artifacts, follow a new stock block, compare and retain public files."""
    gen = net / "genesis.signed.nrt"
    cfg = net / "observer.toml"
    key = work / "observer.raw"
    public_hash = hashlib.sha256(gen.read_bytes()).hexdigest()
    expected_genesis = (net / "genesis.expected_hash").read_text().strip()
    cmd = [args.checkpoint, "--genesis", gen, "--genesis-hash", expected_genesis, "--chain-id",
           "makoto-local-observer"]
    origin = "http://" + tomllib.loads((net / "peer0.toml").read_text())["torii"]["address"][5:].split("#")[0]
    stock = json.loads(subprocess.check_output(
        [*cmd, "--store", net / "nodes/peer0/state/kura/blocks/canonical", "--last-height", "3"],
        timeout=args.timeout))
    public = subprocess.check_output([args.policy_oracle, "policy", cfg, gen, remote], timeout=args.timeout)
    policy = work / "release-policy.json"
    policy.write_text(json.dumps(policy_from_stock(public), indent=2) + "\n")
    remote_key = public[:48].hex()
    issuer = (net / "genesis.public_key").read_text().strip()
    if not issuer.lower().startswith("ed0120") or len(issuer) != 70:
        raise ValueError("expected a Kagami Ed25519 genesis public key")
    native = lambda *argv, expected=0: run_native(args.binary, work, *argv, timeout=args.timeout,
                                                  expected=expected)
    bootstrap = work / "native-profile"
    bootstrap.mkdir(mode=0o700)
    runner = ["peer-profile", cfg, gen, public_hash, remote_key, policy, bootstrap]
    if native(*runner):
        raise AssertionError("unexpected profile output")
    native_profile = bootstrap / "peer.profile"
    rust_profile = work / "rust.profile"
    rust_key = work / "oracle.key"
    try:
        subprocess.run([args.profile, cfg, gen, remote, rust_profile, rust_key], check=True, timeout=args.timeout)
        observer_identity(net / "nodes/observer/secrets/validator.key", key)
        if not filecmp.cmp(rust_profile, native_profile, shallow=False) or not filecmp.cmp(key, rust_key, shallow=False):
            raise AssertionError("independent observer provisioning differs from its Rust oracle")
    finally:
        rust_key.unlink(missing_ok=True)
    # The Rust bootstrap profile and key never enter a native connection.
    rejected = work / "rejected"
    rejected.mkdir()
    wrong = "00" * 32 if public_hash != "00" * 32 else "11" * 32
    native("peer-profile", cfg, gen, wrong, remote_key, policy, rejected, expected=3)
    if (rejected / "peer.profile").exists():
        raise AssertionError("wrong original genesis pin published a profile")
    anchor_dir = work / "native-anchor"
    anchor_dir.mkdir()
    native(anchor_command(stock), gen, public_hash, stock["execution_result"], anchor_dir,
           "makoto-local-observer", issuer[6:].lower())
    anchor = anchor_dir / "checkpoint.json"
    generated = json.loads(anchor.read_text())
    expected_anchor = {**stock, "iroha_block_hash": stock["block_hash"], "genesis_hash": stock["block_hash"],
                       "chain_id_hex": b"makoto-local-observer".hex()}
    if generated != expected_anchor:
        raise AssertionError("native genesis checkpoint differs from the Rust genesis certificate")
    history = work / "history"
    if getattr(args, "expect_active_profile_rejection", False):
        daemon_log = net.parent / "validator-0.log"
        offset = daemon_log.stat().st_size
        output = native("sync", anchor, history, "2", native_profile, key, origin, expected=14)
        key.unlink()
        if output.strip() != "receive-credit negotiation failed" or list(history.glob("*.sync")):
            raise AssertionError("expected a pre-admission negotiation refusal and no certified records")
        deadline = time.monotonic() + min(args.timeout, 10)
        rejection = None
        with daemon_log.open("rb") as lines:
            lines.seek(offset)
            while rejection is None and time.monotonic() < deadline:
                rejection = re.search(rb"peer does not implement active host profile 0x([0-9a-f]{64})",
                                      lines.read())
                if rejection is None:
                    time.sleep(.1)
        if rejection is None:
            raise AssertionError("stock validator did not identify a missing required host profile")
        # Reopen the original Rust Kura proof so a dormant or unready fleet cannot pass this check.
        proof = {}
        live.from_validators(args, cmd, net, 2, 0, 0, source_receipts=proof)
        scratch.mkdir()
        for path, name in [(native_profile, "peer.profile"), (rust_profile, "rust.profile"),
                           (policy, "release-policy.json"), (anchor, "checkpoint.json"),
                           (gen, "genesis.signed.nrt")]:
            shutil.copyfile(path, scratch / name)
        (scratch / "rust-kura-receipts.json").write_text(json.dumps(proof, indent=2) + "\n")
        return {"native_profile_bytes": native_profile.stat().st_size,
                "profile_sha256": hashlib.sha256(native_profile.read_bytes()).hexdigest(),
                "native_profile_matches_rust_paired_oracle": True,
                "genesis_sha256": public_hash, "remote_bls": remote_key,
                "required_host_profile": rejection.group(1).decode("ascii"),
                "live_receipts": 0, "rust_validators": 4, "changed_genesis_pin_refused": True}
    with (work / "follow.log").open("w") as log:
        follower = subprocess.Popen([args.binary, "follow", anchor, history, "3", native_profile, key, origin],
                                    cwd=work, env={**os.environ, "PATH": ""}, stdin=subprocess.DEVNULL,
                                    stdout=log, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + args.timeout
            while not (history / f"{2:020}.sync").exists():
                if follower.poll() is not None or time.monotonic() > deadline:
                    raise RuntimeError(f"native profile failed live H2 sync: {follower.poll()}")
                time.sleep(.25)
            advance(3)
            if follower.wait(timeout=args.timeout):
                raise RuntimeError("native profile failed continuous live H3 sync")
        finally:
            if follower.poll() is None:
                follower.terminate()
                follower.wait(timeout=30)
    expected, sizes, sources = [], {}, {}
    for height in (2, 3):
        expected.append(live.from_validators(args, cmd, net, height, 0, 0, sizes, sources))
    if live.receipts((work / "follow.log").read_text()) != expected:
        raise AssertionError("native profile's live receipts differ from Kura")
    key.unlink()
    if live.receipts(native("replay", anchor, history)) != expected:
        raise AssertionError("native profile's detached receipts differ from Kura")
    durable = work / "public-kura"
    live.retain_public_kura(args, net, net / "nodes/peer0/state/kura/blocks/canonical", durable, 3, sources)
    live.capture_public_history(scratch, anchor, history, args.binary, expected, sizes, sources, kura=durable)
    for original, name in [(native_profile, "peer.profile"), (rust_profile, "rust.profile"),
                           (policy, "release-policy.json")]:
        shutil.copyfile(original, scratch / name)
    (scratch / "rust-genesis-anchor.json").write_text(json.dumps(stock, indent=2) + "\n")
    return {"native_profile_bytes": native_profile.stat().st_size,
            "profile_sha256": hashlib.sha256(native_profile.read_bytes()).hexdigest(),
            "genesis_sha256": public_hash, "issuer_ed25519": issuer[6:].lower(),
            "remote_bls": remote_key, "oracle_sha256": hashlib.sha256(args.profile.read_bytes()).hexdigest(),
            "original_policy_oracle_sha256": hashlib.sha256(args.policy_oracle.read_bytes()).hexdigest(),
            "live_receipts": len(expected), "rust_validators": 4, "changed_genesis_pin_refused": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for opt, default in [
        ("binary", live.ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer"),
        ("irohad", live.ROOT / "target/debug/iroha3d"), ("kagami", live.ROOT / "target/debug/kagami"),
        ("checkpoint", live.ROOT / "target/debug/examples/makoto_peer_checkpoint"),
        ("profile", live.ROOT / "target/debug/examples/makoto_peer_profile"),
        ("load-driver", live.ROOT / "target/debug/examples/makoto_block_workload"),
    ]:
        parser.add_argument("--" + opt, type=Path, default=default)
    parser.add_argument("--policy-oracle", type=Path, required=True,
                        help="stock Rust public_inputs from makoto-iroha-p2p conformance/profile")
    parser.add_argument("--capture", type=Path, required=True)
    parser.add_argument("--expect-active-profile-rejection", action="store_true",
                        help="require the stock validator to name its missing active host profile before H2")
    parser.add_argument("--timeout", type=int, default=900)
    args = parser.parse_args()
    args.iroha = None
    args.wire_load_bytes = 2048
    args.npos_epoch_blocks = None
    for attr in ("binary", "irohad", "kagami", "checkpoint", "profile", "load_driver", "policy_oracle"):
        setattr(args, attr, getattr(args, attr).resolve(strict=True))
    output = args.capture.resolve()
    if output.exists() or not output.parent.is_dir():
        parser.error("--capture needs a new directory in an existing parent")
    with tempfile.TemporaryDirectory(prefix=".native-bootstrap-", dir=output.parent) as temporary:
        work = Path(temporary)
        result = work / "capture"
        with live.validators(args) as (controller, info):
            advance = lambda h: live.advance(controller, h, wire_bytes=2048, wire_count=1)
            advance(2)
            summary = exercise(args, work, Path(info["network"]), info["remote"], result, advance)
        # A fresh process independently reopens the public history with all validators down.
        if not args.expect_active_profile_rejection and live.receipts(run_native(args.binary, work, "replay", result / "checkpoint.json",
                                    result / "history", timeout=args.timeout)) != [
            (row["height"], row["core_hash"], row["result"])
            for row in json.loads((result / "comparison.json").read_text())["heights"]
        ]:
            raise AssertionError("final detached replay differed")
        (result / "qualification.json").write_text(json.dumps(summary, indent=2) + "\n")
        sums = result / "SHA256SUMS"
        with sums.open("w") as entries:
            for f in sorted(q for q in result.rglob("*") if q.is_file() and q != sums and q.name != ".writer.lock"):
                entries.write(f"{hashlib.file_digest(f.open('rb'), 'sha256').hexdigest()}  {f.relative_to(result)}\n")
        result.rename(output)
    if args.expect_active_profile_rejection:
        print(f"Stock validator required host profile {summary['required_host_profile']}. {output}")
    else:
        print(f"Native bootstrap matched the Rust profile and all four validators through H3. {output}")


if __name__ == "__main__":
    main()
