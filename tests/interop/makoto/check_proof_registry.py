"""Compare retained VerifyProof records with Makoto on four disposable Rust validators."""
import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from check_native_peer import retain_public_kura
from check_transfer_state import capture_world, stored_block
from validator_network import close_peers, free_base, prepare, sign_genesis, wait_height

ROOT = Path(__file__).resolve().parents[3]


def checked(args, *cmd):
    return subprocess.check_output(cmd, text=True, timeout=args.timeout).strip()


def export(args, evidence, store, option, height):
    pin = (evidence / "genesis.expected_hash").read_text().strip()
    return json.loads(checked(args, args.checkpoint, "--genesis", evidence / "genesis.signed.nrt",
                              "--genesis-hash", pin, "--chain-id", "makoto-local-observer",
                              "--store", store, option, str(height)))


def genesis_checkpoint(args, evidence, store):
    root = export(args, evidence, store, "--last-height", 4)
    root.update(iroha_block_hash=root["block_hash"], genesis_hash=root["block_hash"],
                chain_id_hex=b"makoto-local-observer".hex())
    return root


def check(args, private, evidence):
    base = free_base()
    net, _ = prepare(args, private, base)
    config = net / "client.toml"
    key = json.loads(checked(args, args.sdk, "genesis-key", args.fixtures))
    manifest = json.loads((net / "genesis.json").read_bytes())
    manifest["transactions"][-1]["instructions"].append(key)
    sign_genesis(args, net, manifest)
    for name in ("genesis.expected_hash", "genesis.signed.nrt"):
        shutil.copyfile(net / name, evidence / name)
    stores = [net / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
    ports = [base + i for i in range(4)]
    with ExitStack() as stack:
        peers = []
        stack.callback(close_peers, peers)
        for i in range(4):
            log = stack.enter_context((private / f"validator-{i}.log").open("ab"))
            peers.append(subprocess.Popen([args.irohad, "--config", net / f"peer{i}.toml",
                                           "--sumeragi-assert-fresh-key"], cwd=net,
                                          stdout=log, stderr=subprocess.STDOUT))
        wait_height(peers, base, 1, args.timeout)
        print("Four Rust validators committed the signed genesis.", flush=True)

        def sdk(mode, label, path, port=base):
            return checked(args, args.sdk, mode, config, str(port), args.fixtures, label, path)

        def common(mode, label, path):
            with tempfile.TemporaryDirectory(dir=private) as tmp:
                files = [Path(tmp) / f"{port}.bare" for port in ports]
                with ThreadPoolExecutor(max_workers=4) as pool:
                    reports = list(pool.map(lambda item: sdk(mode, label, *item), zip(files, ports)))
                data = files[0].read_bytes()
                if len(set(reports)) != 1 or any(p.read_bytes() != data for p in files):
                    raise ValueError(f"Rust validators disagree on {mode}")
                path.write_bytes(data)
                if mode == "registry":
                    key = files[0].with_suffix(".commitment").read_bytes()
                    if len(key) != 32 or any(p.with_suffix(".commitment").read_bytes() != key for p in files):
                        raise ValueError("Rust validators disagree on verifying key commitment")
                    path.with_suffix(".commitment").write_bytes(key)
                return reports[0]

        reports = []
        def observe(height):
            wait_height(peers, base, height, args.timeout)
            wires = [stored_block(s, height, args.timeout) for s in stores]
            if len(set(wires)) != 1:
                raise ValueError(f"Rust validators disagree on H{height} canonical block")
            (evidence / f"{height}.wire").write_bytes(wires[0])
            world = capture_world(args, net, evidence, ports, height)
            with ThreadPoolExecutor(max_workers=4) as pool:
                cuts = list(pool.map(lambda path: export(args, evidence, path, "--tip", height), stores))
                anchors = list(pool.map(lambda path: export(args, evidence, path, "--anchor", height), stores))
            if any(c != cuts[0] for c in cuts) or cuts[0]["world_root"] != world["world_root"]:
                raise ValueError("World root does not match all four signed finality chains")
            if (any(c != anchors[0] for c in anchors)
                    or anchors[0]["block_hash"] != cuts[0]["core_hash"]
                    or anchors[0]["execution_result"] != cuts[0]["result"]):
                raise ValueError("successor committee checkpoint differs between certified stores")
            (evidence / f"{height}.checkpoint.json").write_text(json.dumps(anchors[0], indent=2) + "\n")
            if height == 2:
                genesis = genesis_checkpoint(args, evidence, stores[0])
                (evidence / "checkpoint.json").write_text(json.dumps(genesis, indent=2) + "\n")
            (evidence / f"{height}.root").write_bytes(bytes.fromhex(cuts[0]["world_root"]))
            reports.append(cuts[0])
            (evidence / "certified-cuts.json").write_text(json.dumps(reports, indent=2) + "\n")
            print(f"H{height} World authenticated by four independent Kura reads.", flush=True)

        def submit(mode, label, height, path):
            try:
                sdk(mode, label, path)
            except subprocess.CalledProcessError:
                signed = path.with_suffix(".signed.nrt")
                if signed.exists():
                    wait_height(peers, base, height, args.timeout)
                    wire = evidence / f"{height}.wire"
                    wire.write_bytes(stored_block(stores[0], height, args.timeout))
                    checked(args, args.oracle, "outcome", wire, signed)
                raise

        submit("opening", "valid", 2, evidence / "2.opening.bare")
        (evidence / "1.wire").write_bytes(stored_block(stores[0], 1, args.timeout))
        observe(2)
        checked(args, args.sdk, "genesis-registry", evidence / "genesis.signed.nrt", evidence / "2.registry.bare")
        for height, label, status in [(3, "valid", "Verified"), (4, "altered", "Rejected")]:
            instruction = evidence / f"{height}.instruction.bare"
            submit("submit", label, height, instruction)
            observe(height)
            rec = evidence / f"{height}.receipt.bare"
            report = common("receipt", label, rec)
            if report != f"{height} {status}":
                raise ValueError(f"unexpected receipt {report!r}")
            print(f"H{height} all four queried Rust receipts report {status}.", flush=True)
            if height == 3:
                checked(args, args.sdk, "genesis-registry", evidence / "genesis.signed.nrt", evidence / "3.registry.bare")
        retain_public_kura(args, net, stores[0], evidence / "kura", 4, {row["height"]: [row] for row in reports})

        rows = private / "torii-registry.bare"
        print(common("registry", "valid", rows), flush=True)
        if (rows.read_bytes() != (evidence / "2.registry.bare").read_bytes()
                or rows.with_suffix(".commitment").read_bytes() != (evidence / "2.registry.commitment").read_bytes()):
            raise ValueError("all-four Torii registry at height 4 differs from the signed genesis originals")

    # Run the native checks after teardown. The original bytes can be used for repeatable replay.
    verify(args, evidence, private)


def verify(args, evidence, private):
    archive = evidence / "kura/canonical"
    cuts = export(args, evidence, archive, "--receipts", 4)
    if cuts != json.loads((evidence / "certified-cuts.json").read_bytes()):
        raise ValueError("original archive differs from the four certified cuts")
    if genesis_checkpoint(args, evidence, archive) != json.loads((evidence / "checkpoint.json").read_bytes()):
        raise ValueError("genesis checkpoint differs from archived Kura")
    for row in cuts:
        h = row["height"]
        anchor = json.loads((evidence / f"{h}.checkpoint.json").read_bytes())
        if anchor != export(args, evidence, archive, "--anchor", h):
            raise ValueError(f"H{h} checkpoint differs from archived Kura")
        if bytes.fromhex(row["world_root"]) != (evidence / f"{h}.root").read_bytes():
            raise ValueError(f"H{h} World differs from the certified root")
        wire = stored_block(evidence / "kura/canonical", h, args.timeout)
        if wire != (evidence / f"{h}.wire").read_bytes():
            raise ValueError(f"H{h} canonical block original differs")
        if h == 2:
            submitted = evidence / "2.opening.signed.nrt"
        else:
            submitted = evidence / f"{h}.instruction.signed.nrt"
            checked(args, args.sdk, "check-instruction", submitted, evidence / f"{h}.instruction.bare")
        application = checked(args, args.oracle, "outcome", evidence / f"{h}.wire", submitted)
        if application != "applied":
            raise ValueError(f"H{h} submitted signed operation was not applied")
    original_registry = private / "genesis-registry.bare"
    checked(args, args.sdk, "genesis-registry", evidence / "genesis.signed.nrt", original_registry)
    for height in (2, 3):
        for suffix in ("bare", "commitment"):
            expected = original_registry.with_suffix(f".{suffix}").read_bytes()
            if (evidence / f"{height}.registry.{suffix}").read_bytes() != expected:
                raise ValueError(f"H{height} Torii registry differs from original signed genesis")
    ctl = private / "registry.control"
    for h, mode in [(3, 1), (4, 2)]:
        source = evidence / f"{h}.instruction.bare"
        def native(m, original, cut, expected):
            ctl.write_bytes(bytes([m, h]))
            result = subprocess.run([args.native, ctl, source, original, evidence / f"{cut}.world.nrt",
                                     evidence / f"{cut}.root", evidence / f"{h-1}.registry.commitment"],
                                    capture_output=True, text=True, env={**os.environ, "PATH": ""}, timeout=args.timeout)
            if result.returncode != expected:
                raise ValueError(f"native H{h} mode {m} expected {expected}, received {result.returncode}: {result.stderr}")
            return result.stdout.splitlines()
        if native(0, evidence / f"{h-1}.registry.bare", h-1, 0) != ["38182", "196608"]:
            raise ValueError("unexpected selected key length or size bound")
        rec = evidence / f"{h}.receipt.bare"
        native(mode, rec, h, 0)
        native(3-mode, rec, h, 6)
        native(mode, rec, h-1, 6)
        native(0, evidence / f"{h-1}.registry.bare", h, 5)
        print(f"Makoto H{h} authenticated the predecessor key and successor receipt; "
              "refused opposite status, wrong cut and duplicate proof.", flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--sdk", type=Path, default=ROOT / "target/debug/examples/makoto_proof_registry")
    p.add_argument("--oracle", type=Path, default=ROOT / "target/debug/examples/makoto_transfer_state")
    p.add_argument("--checkpoint", type=Path, default=ROOT / "target/debug/examples/makoto_peer_checkpoint")
    p.add_argument("--irohad", type=Path, default=ROOT / "target/debug/iroha3d")
    p.add_argument("--kagami", type=Path, default=ROOT / "target/debug/kagami")
    p.add_argument("--fixtures", type=Path, help="stock transfer key and proof for a new capture")
    p.add_argument("--native", required=True, type=Path)
    p.add_argument("--capture", required=True, type=Path)
    p.add_argument("--replay", action="store_true")
    p.add_argument("--timeout", type=int, default=1200)
    p.set_defaults(npos_epoch_blocks=None, sample_asset=False, fee_issuer_tool=None, supply_operations=False)
    args = p.parse_args()
    if not args.replay and args.fixtures is None:
        p.error("a new capture requires --fixtures")
    if args.fixtures is not None:
        args.fixtures = args.fixtures.resolve()
    for name in ("sdk", "oracle", "checkpoint", "irohad", "kagami", "native", "capture"):
        setattr(args, name, getattr(args, name).resolve())
    with tempfile.TemporaryDirectory(prefix="makoto-proof-validators-") as tmp:
        if args.replay:
            verify(args, args.capture, Path(tmp))
        else:
            args.capture.mkdir(parents=True, exist_ok=False)
            check(args, Path(tmp).resolve(), args.capture)


if __name__ == "__main__":
    main()
