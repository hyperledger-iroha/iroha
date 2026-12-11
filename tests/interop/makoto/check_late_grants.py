"""Exercise late direct and role grant changes against four stock local Rust validators."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib

from check_native_peer import validators
from check_transfer_state import capture_world, common_state, reader_seed, run, stored_block, wait_applied, write_json


def check_sparse_archive(args, work, stage, checkpoint, journal, seed, opening, keys, height, originals):
    """Prove the distant checkpoint is sufficient when genesis and earlier block files were pruned."""
    start = 1 if args.foreign_role else 2
    wires = work / "wires"
    anchored = json.loads(run(args, args.oracle, "grant-originals", *keys,
                              *(wires / f"{n}.wire" for n in range(1, start + 1))))
    if anchored["roles.bare"] == originals["roles.bare"]:
        raise AssertionError("sparse test must execute a real change from its role-table preimage")
    with tempfile.TemporaryDirectory(prefix="makoto-sparse-permissions-") as temp:
        archive = Path(temp)
        for name, value in anchored.items():
            (archive / f"{start}.{name}").write_bytes(bytes.fromhex(value))
        for path in (stage / "evidence").iterdir():
            if "permissions-" not in path.name and not path.name.endswith((".wire", ".roles.bare")):
                shutil.copyfile(path, archive / path.name)
        for number in range(start + 1, height + 1):
            os.link(wires / f"{number}.wire", archive / f"{number}.wire")
        command = [args.binary, "fetch-evidence", checkpoint, journal, str(height), archive,
                   "http://127.0.0.1:1", seed, opening]
        def replay(expected):
            proc = subprocess.run(command, env=dict(os.environ, PATH=""), text=True, capture_output=True,
                                  timeout=args.timeout)
            if proc.returncode != expected or (f"evidence {height}" in proc.stdout.splitlines()) != (expected == 0):
                raise AssertionError(f"sparse H{height} returned {proc.returncode}: {proc.stdout} {proc.stderr}")
        skipped = archive / f"{height - 1}.wire"
        skipped.unlink()
        os.link(wires / f"{height - 2}.wire", skipped)
        replay(19)
        skipped.unlink()
        os.link(wires / f"{height - 1}.wire", skipped)
        replay(0)
        replay(0)
        for name, value in originals.items():
            if (archive / f"{height}.{name}").read_bytes().hex() != value:
                raise AssertionError(f"sparse native H{height} differs from Rust for {name}")
    write_json(stage / "sparse-replay.json", {"start": start, "end": height, "first_block": start + 1,
               "withheld_blocks_before": start + 1, "gap_refused": height - 1, "network": False,
               "restarted": True, "subjects": keys})


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    for arg in ("binary", "irohad", "kagami", "oracle", "checkpoint", "output"):
        cli.add_argument("--" + arg, required=True, type=lambda name: Path(name).resolve())
    cli.add_argument("--timeout", type=int, default=900, help="seconds allowed per validator/cut operation")
    cli.add_argument("--foreign-role", action="store_true",
                     help="prove a foreign role mutation rolls back its preceding direct revocation at H65")
    cli.set_defaults(iroha=None, wire_load_bytes=0, npos_epoch_blocks=None, sample_asset=True,
                     delegated_supply=True, supply_operations=True)
    args = cli.parse_args()
    work = args.output
    work.mkdir(parents=True, exist_ok=False)
    with validators(args) as (_, info), tempfile.TemporaryDirectory(prefix="makoto-late-grants-") as private:
        runtime = Path(private)
        net = Path(info["network"])
        client = net / "client.toml"
        stores = [net / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
        ports = [int(tomllib.loads((net / f"peer{i}.toml").read_text())["torii"]["address"]
                     .split("#")[0].rsplit(":", 1)[1]) for i in range(4)]
        genesis = net / "genesis.signed.nrt"
        pin = (net / "genesis.expected_hash").read_text().strip()
        shutil.copyfile(genesis, work / genesis.name)
        (work / "genesis.expected_hash").write_text(pin + "\n")
        seed = runtime / "reader"
        reader_seed(client, seed)
        delegate = runtime / "delegate"
        with open(delegate, "xb", opener=lambda path, flags: os.open(path, flags, 0o600)) as output:
            output.write(os.urandom(32))
        setup = "setup-delegated" if args.foreign_role else "setup-late-permissions"
        run(args, args.oracle, "--delegate-seed", delegate, setup, client, work)
        wait_applied(ports, 2, args.timeout)
        print("Four local Rust validators installed the H2 direct grant and registered burn role.", flush=True)
        subprocess.run([args.oracle, "advance-permission-history", client, work],
                       check=True, timeout=args.timeout * 62)
        prefix = tomllib.loads(client.read_text())["account"]["chain_discriminant"]
        proof = [args.checkpoint, "--genesis", genesis, "--genesis-hash", pin, "--chain-id",
                 "makoto-local-observer", "--chain-discriminant", str(prefix)]
        journal = work / "history"
        journal.mkdir()
        wires = work / "wires"
        wires.mkdir()
        archives = [wires, *(work / f"peer{i}-wires" for i in range(1, 4))]
        for archive in archives[1:]:
            archive.mkdir()
        wire_sets = {}
        previous = {}
        results = []
        actions = [None, "late-revoke-direct"]
        if not args.foreign_role:
            actions.extend(["late-restore-direct", "late-rejected-grants"])
        for height, action in enumerate(actions, 64):
            if action:
                run(args, args.oracle, action, client, work)
            wait_applied(ports, height, args.timeout)
            stage = work / str(height)
            stage.mkdir()
            evidence = stage / "evidence"
            evidence.mkdir()
            for h in range(1 if height == 64 else height, height + 1):
                blocks = [stored_block(store, h, args.timeout) for store in stores]
                filename = f"{h}.wire"
                (wires / filename).write_bytes(blocks[0])
                for block, archive in zip(blocks[1:], archives[1:], strict=True):
                    if block == blocks[0]:
                        os.link(wires / filename, archive / filename)
                    else:
                        (archive / filename).write_bytes(block)
                wire_sets[h] = [hashlib.sha256(block).hexdigest() for block in blocks]
                if height == 64 and h < 64:
                    os.link(wires / f"{h}.wire", evidence / f"{h}.wire")
            for name, raw in previous.items():
                (evidence / f"{height - 1}.{name}").write_bytes(bytes.fromhex(raw))
            with ThreadPoolExecutor(max_workers=4) as pool:
                pins = list(pool.map(lambda store: json.loads(run(args, *proof, "--anchor", str(height),
                                                                  "--store", store)), stores))
            if any(row != pins[0] for row in pins[1:]):
                raise AssertionError("independent four-validator checkpoint exports differ")
            checkpoint = stage / "checkpoint.json"
            write_json(checkpoint, pins[0])
            state = common_state(args, net, work, ports)
            for key in ("fee_holdings", "fee_supply", "asset_supply"):
                state.pop(key)
            state.update(parent_height=height, parent_hash=pins[0]["block_hash"],
                         parent_result=pins[0]["execution_result"], capture_permissions=True)
            opening = stage / "opening.json"
            write_json(opening, state)
            keys = [account["key"] for account in state["accounts"]]
            with ThreadPoolExecutor(max_workers=4) as pool:
                independent = list(pool.map(lambda archive: json.loads(run(args, args.oracle, "grant-originals", *keys,
                                        *(archive / f"{n}.wire" for n in range(1, height + 1)))), archives))
            originals = independent[0]
            if any(other != originals for other in independent[1:]):
                raise AssertionError(f"different authenticated histories produced different H{height} originals")
            write_json(stage / "rust-grant-originals.json", originals)
            command = [args.binary, "fetch-evidence", checkpoint, journal, str(height), evidence,
                       f"http://127.0.0.1:{ports[0]}", seed, opening]
            def fetch(status):
                child = subprocess.run(command, cwd=work, capture_output=True, text=True, timeout=args.timeout,
                                       env=dict(os.environ, PATH=""))
                if child.returncode != status or (f"evidence {height}" in child.stdout.splitlines()) != (status == 0):
                    raise AssertionError(f"H{height} native exit {child.returncode} instead of {status}: {child.stdout} {child.stderr}")
            fetch(0)
            if (evidence / f"{height}.wire").read_bytes() != (wires / f"{height}.wire").read_bytes():
                raise AssertionError("native fresh historical block differs from Kura")
            for name, raw in originals.items():
                if (evidence / f"{height}.{name}").read_bytes() != bytes.fromhex(raw):
                    raise AssertionError(f"native original differs from Rust for {height}.{name}")
            delegate_name = f"permissions-{keys[1]}.bare"
            count = int.from_bytes(bytes.fromhex(originals[delegate_name])[:8], "little")
            if count != (0 if height == 65 and not args.foreign_role else 1):
                raise AssertionError(f"unexpected committed direct permission count {count} at H{height}")
            changed = height in (65, 66) and not args.foreign_role
            if previous and ((originals["roles.bare"] != previous["roles.bare"]) != changed):
                raise AssertionError("unexpected accepted/rejected role transition")
            if changed:
                path = evidence / f"{height}.{delegate_name}"
                path.write_bytes(bytes.fromhex(previous[delegate_name]))
                fetch(19)
                path.write_bytes(bytes.fromhex(originals[delegate_name]))
            fetch(0)
            world = capture_world(args, net, stage, ports, height)
            for suffix in ("world.nrt", "contract-keys.bare"):
                name = f"{height}.{suffix}"
                if (stage / name).read_bytes() != (evidence / name).read_bytes():
                    raise AssertionError(f"native original {name} differs from four signed Rust reads")
            disposition = None
            if action:
                mode = "foreign-role-outcome" if args.foreign_role else (
                    "fee-custody-outcome" if height == 67 else "outcome")
                disposition = run(args, args.oracle, mode, wires / f"{height}.wire", work / f"{action}.nrt")
                if disposition != ("rejected" if height == 67 or args.foreign_role else "applied"):
                    raise AssertionError(f"H{height} committed an unexpected disposition {disposition}")
            if disposition == "rejected" and originals != previous:
                raise AssertionError("a rejected transaction changed direct or role originals")
            if height == 63 + len(actions):
                check_sparse_archive(args, work, stage, checkpoint, journal, seed, opening, keys, height, originals)
            results.append({"height": height, "action": action, "disposition": disposition, **world,
                            "direct_permissions": count})
            previous = originals
            print(f"H{height}: fresh native acquisition and process restart match all four Rust validators.", flush=True)
        with ThreadPoolExecutor(max_workers=4) as pool:
            receipts = list(pool.map(lambda store: json.loads(run(args, *proof, "--receipts", str(63 + len(actions)),
                                                                  "--store", store)), stores))
        if any(value != receipts[0] for value in receipts[1:]):
            raise AssertionError("different certified block or execution result in four Rust histories")
        write_json(work / "rust-finality.json", receipts[0])
        write_json(work / "rust-wire-digests.json", wire_sets)
        write_json(work / "results.json", results)
    files = sorted(path for path in work.rglob("*") if path.is_file())
    (work / "SHA256SUMS").write_text("".join(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {path.relative_to(work)}\n"
                                              for path in files))


if __name__ == "__main__":
    main()
