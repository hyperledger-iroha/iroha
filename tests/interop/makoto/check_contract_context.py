"""Capture the committed invocation of a baseline contract that reads block time and height."""
import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from check_live_rotation import native_genesis_anchor
from check_native_peer import receipts
from check_transfer_state import capture_world, same_except_commit_qc, stored_block
from validator_network import close_peers, free_base, prepare, sign_genesis, wait_height


def run(args, *command):
    return subprocess.check_output(command, text=True, timeout=args.timeout).strip()


def capture(args, private, output):
    run(args, args.artifact, output)
    if args.int_comparison_witness:
        run(args, args.int_comparison_witness, "build", output)
    if args.boolean_witness:
        run(args, args.boolean_witness, "build", output)
    base = free_base()
    net, _ = prepare(args, private, base)
    network = "makoto-local-observer"
    if args.chain_witness:
        run(args, args.chain_witness, "build", output, network)
    if args.authority_witness:
        run(args, args.sdk, "authority", net / "client.toml", output)
        account = output / "authority.nrt"
        run(args, args.authority_witness, "build", output, account)
        controls = run(args, args.authority_witness, "controls", output, account)
        (output / "authority-controls.log").write_text(controls + "\n")
    grants = json.loads(run(args, args.sdk, "grants", net / "client.toml", output))
    assert len(grants) == 2
    manifest = json.loads((net / "genesis.json").read_text())
    installed = [
        instruction
        for tx in manifest["transactions"]
        for instruction in tx["instructions"]
    ]
    for grant in grants:
        if grant not in installed:
            manifest["transactions"][-1]["instructions"].append(grant)
            installed.append(grant)
    sign_genesis(args, net, manifest)
    if args.identity_witness:
        literal = run(args, args.sdk, "address", net / "client.toml", output)
        (output / "expected-address.txt").write_text(literal + "\n")
        run(args, args.identity_witness, "build", output)
    for filename in ("genesis.expected_hash", "genesis.signed.nrt"):
        shutil.copyfile(net / filename, output / filename)
    stores = [net / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
    cmd = [args.checkpoint, "--genesis", output / "genesis.signed.nrt", "--genesis-hash",
           (output / "genesis.expected_hash").read_text().strip(), "--chain-id", network]
    rows = []
    with ExitStack() as stack:
        peers = []
        stack.callback(close_peers, peers)
        for i in range(4):
            log = stack.enter_context((private / f"validator-{i}.log").open("ab"))
            peers.append(subprocess.Popen([args.irohad, "--config", net / f"peer{i}.toml",
                                           "--sumeragi-assert-fresh-key"], cwd=net,
                                          stdout=log, stderr=subprocess.STDOUT))
        wait_height(peers, base, 1, args.timeout)
        print("Four stock validators accepted the local operator's signed genesis.", flush=True)
        calls = [(2, "deploy", "deployment"), (3, "boolean" if args.boolean_witness else "call", "invocation")]
        if args.boolean_witness:
            calls.extend((height, name, name) for height, name in enumerate(
                ["wrong-review", "missing-review", "false-argument"], 4))
        for height, operation, signed in calls:
            original = output / f"{signed}.signed.nrt"
            try:
                run(args, args.sdk, operation, net / "client.toml", output)
            except subprocess.CalledProcessError:
                if height >= 4 and args.boolean_witness and original.exists():
                    pass  # A signed refused call still produces a certified original.
                elif original.exists():
                    wait_height(peers, base, height, args.timeout)
                    wire = output / f"{height}.wire"
                    wire.write_bytes(stored_block(stores[0], height, args.timeout))
                    subprocess.run([args.oracle, "outcome", wire, original], timeout=args.timeout)
                    raise
                else:
                    raise
            wait_height(peers, base, height, args.timeout)
            wires = [stored_block(store, height, args.timeout) for store in stores]
            assert all(same_except_commit_qc(wires[0], w) for w in wires)
            wire = output / f"{height}.wire"
            wire.write_bytes(wires[0])
            if height > 3 and args.boolean_witness:
                diagnosis = run(args, args.boolean_witness, "refusal", output, wire, original, operation)
                (output / f"{height}.rejection.txt").write_text(diagnosis + "\n")
            else:
                assert run(args, args.oracle, "outcome", wire, original) == "applied"
            world = capture_world(args, net, output, range(base, base + 4), height)
            cuts = [json.loads(run(args, *cmd, "--store", store, "--tip", str(height))) for store in stores]
            assert all(cut == cuts[0] for cut in cuts) and cuts[0]["world_root"] == world["world_root"]
            if (args.identity_witness or args.int_comparison_witness) and height == 2:
                response = json.loads(run(args, args.sdk, "simulate-identity", net / "client.toml", output))
                assert response["ok"] and response["gas_used"] > 0
                (output / "simulation.json").write_text(json.dumps(response, indent=2) + "\n")
            rows.append(cuts[0])
            point = json.loads(run(args, *cmd, "--store", stores[0], "--anchor", str(height)))
            assert point["execution_result"] == cuts[0]["result"]
            (output / f"{height}.checkpoint.json").write_text(json.dumps(point, indent=2) + "\n")
            print(f"H{height} {operation} {('refused' if height > 3 else 'applied')} on all four Rust validators.", flush=True)
        last = str(calls[-1][0])
        first = json.loads(run(args, *cmd, "--store", stores[0], "--last-height", last))
        anchor = native_genesis_anchor(args.binary, output / "genesis.signed.nrt", first, network,
                                       (net / "genesis.public_key").read_text().strip(),
                                       (output / "genesis.expected_hash").read_text().strip(), output / "signed-genesis")
        shutil.copyfile(anchor, output / "checkpoint.json")
        store_rows = [json.loads(run(args, *cmd, "--store", store, "--receipts", last)) for store in stores]
        assert all(rows == validator for validator in store_rows)
    transcript = subprocess.check_output([args.binary, "replay-wire", output / "checkpoint.json", output, last],
                                         text=True, env={**os.environ,"PATH":""}, timeout=args.timeout)
    assert receipts(transcript) == [(row["height"],row["core_hash"],row["result"]) for row in rows]
    if args.int_comparison_witness:
        reference = run(args, args.int_comparison_witness, "reference", output, output / "3.wire")
        kind, height, gas = reference.split()
        assert kind == "IntComparisons" and int(height) == 3 and int(gas) > 0
        report = {"height": int(height), "ivm_gas": int(gas), "comparisons": 18,
                  "predicates": ["INT_EQ", "INT_NE", "INT_LT", "INT_LE", "INT_GT", "INT_GE"]}
        (output / "int-comparisons.json").write_text(json.dumps(report, indent=2) + "\n")
    elif args.identity_witness:
        reference = run(args, args.identity_witness, "reference", output, output / "3.wire")
        kind, height, gas, address, entry = reference.split()
        assert kind == "Identity" and int(height) == 3 and entry == "run" and int(gas) > 0
        (output / "identity.json").write_text(json.dumps({"height":3,"ivm_gas":int(gas),"address":address,"entrypoint":entry},indent=2)+"\n")
    elif args.boolean_witness:
        reference = run(args, args.boolean_witness, "reference", output, output / "3.wire", output / "invocation.signed.nrt")
        kind, height, gas, value = reference.split()
        assert kind == "Boolean" and int(height) == 3 and value == "true" and int(gas) > 0
        (output / "boolean.json").write_text(json.dumps({"height": 3, "ivm_gas": int(gas), "approved": True}, indent=2) + "\n")
    elif args.chain_witness:
        reference = run(args, args.chain_witness, "reference", output, network, output / "3.wire")
        tag, height, gas, *label = reference.split()
        assert tag == "ChainId" and int(height) == 3 and int(gas) > 0 and bytes(map(int, label)) == network.encode()
        record = {"height": int(height), "ivm_gas": int(gas), "chain_id": network}
        (output / "chain-id.json").write_text(json.dumps(record, indent=2) + "\n")
    elif args.authority_witness:
        reference = run(args, args.authority_witness, "reference", output, output / "3.wire")
        tag, height, gas, *key = reference.split()
        assert tag == "Authority" and int(height) == 3 and int(gas) > 0 and len(key) == 32
        report = {"height": int(height), "ivm_gas": int(gas), "public_key": bytes(map(int, key)).hex()}
        (output / "authority.json").write_text(json.dumps(report, indent=2) + "\n")
    else:
        reference = run(args, args.artifact, output, output / "3.wire")
        tag, height, guest_time, header_time, gas = reference.split()
        assert tag == "Context" and int(height) == 3 and 0 < int(guest_time) < int(header_time) and int(gas) > 0
        (output / "context.json").write_text(json.dumps(
            {"height":int(height),"guest_time_ms":int(guest_time),"block_time_ms":int(header_time),"ivm_gas":int(gas)}, indent=2) + "\n")
    (output / "certified-cuts.json").write_text(json.dumps(rows, indent=2) + "\n")
    (output / "replay.log").write_text(transcript)
    for name, origin in [("artifact.bare","contract-artifact-id.bare"), ("manifest.bare","contract-manifest.bare"),
                         ("code.bare","contract-code.bare"), ("signing.nrt","manifest-payload.nrt")]:
        (output / origin).rename(output / f"2.{name}")
    with (output / "SHA256SUMS").open("x") as sums:
        for p in sorted(output.rglob("*")):
            if p.is_file() and p.name != "SHA256SUMS":
                sums.write(f"{hashlib.sha256(p.read_bytes()).hexdigest()}  {p.relative_to(output)}\n")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for name in ["artifact","sdk","binary","kagami","irohad","oracle","checkpoint","capture"]:
        cli.add_argument("--" + name, type=lambda s:Path(s).resolve(), required=True)
    cli.add_argument("--timeout", type=int, default=1200)
    witness = cli.add_mutually_exclusive_group()
    witness.add_argument("--int-comparison-witness", type=lambda s: Path(s).resolve(strict=True),
                         help="check all six signed 512-bit Int comparisons in a registered guest")
    witness.add_argument("--identity-witness", type=lambda s: Path(s).resolve(strict=True), help="qualify the registered address and selector sysvars against the Rust ledger host")
    witness.add_argument("--boolean-witness", type=lambda s: Path(s).resolve(strict=True), help="exercise a signed Boolean contract and typed validator refusals")
    witness.add_argument("--chain-witness", type=lambda s: Path(s).resolve(strict=True),
                         help="compare a deployed chain-ID Blob and gas with the stock ledger CoreHost")
    witness.add_argument("--authority-witness", type=lambda s: Path(s).resolve(strict=True),
                     help="verify both returned AccountIds in a registered contract using the ledger CoreHost")
    cli.set_defaults(npos_epoch_blocks=None, sample_asset=False, fee_issuer_tool=None, supply_operations=False)
    cfg = cli.parse_args()
    os.umask(0o077)
    cfg.capture.mkdir(mode=0o700)
    with tempfile.TemporaryDirectory(prefix="makoto-contract-context-") as temporary:
        capture(cfg, Path(temporary).resolve(), cfg.capture)
