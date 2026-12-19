"""Compare native Makoto transfer effects against signed transactions committed by four Rust validators."""

import argparse
import copy
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, contextmanager
from decimal import Decimal
import json
import os
import shutil
import socket
from pathlib import Path
import struct
import subprocess
import tempfile
import time
import tomllib
from urllib.request import urlopen

from check_native_peer import ROOT, native, receipts, validators
from check_shadow import field_span

OPENING_ORIGINALS = ("definition.bare", "parameters.bare", "fee-definition.bare", "fee-holdings.json")

CASES = (("transfer", "applied", ["93", "7"]), ("rollback", "rejected", ["93", "7"]),
         ("drain", "applied", [None, "100"]))

SUPPLY_CASES = (("mint", "applied", ["100", "7"]), ("burn", "applied", ["97", "7"]),
                ("mint-burn-rollback", "rejected", ["97", "7"]), ("zero-mint", "rejected", ["97", "7"]))
DELEGATED_CASES = (("delegated-mint", "applied", ["100", "7"]), ("delegated-burn", "applied", ["97", "7"]),
                   ("delegated-overdraw", "rejected", ["97", "7"]))
SUPPLY_EFFECTS = {"delegated-overdraw": ("burn", 0), "delegated-mint": ("mint", 7), "delegated-burn": ("burn", -3), "mint": ("mint", 7), "burn": ("burn", -3), "mint-burn-rollback": ("asset-effects", 0),
                  "zero-mint": ("mint", 0)}

SHARED_CASES = (("transfer", "applied", None), ("fee-overdraw", "rejected", None),
                ("fee-near-drain", "rejected", None), ("fee-full-drain", "rejected", None),
                ("fee-exact", "applied", None))


SHARED_SUPPLY_CASES = (("mint", "applied", None), ("burn", "applied", None),
                       ("mint-burn-rollback", "rejected", None), ("mint-burn-fee-rollback", "rejected", None),
                       ("burn-fee-exact", "applied", None))


def check_shared_supply(before, previous_supply, snapshot, case, fee):
    if fee <= 0:
        raise AssertionError(f"{case} requires a positive signed fee")
    payer, recipient = (Decimal(value or "0") for value in before)
    minted = Decimal(7) if case == "mint" else Decimal(0)
    burned = {"burn": Decimal(3), "burn-fee-exact": payer - fee}.get(case, Decimal(0))
    expected = [payer - fee - burned, recipient + minted]
    amounts = [account["balance"] for account in snapshot["accounts"]]
    if amounts != snapshot["fee_holdings"]:
        raise AssertionError(f"{case} returned different holdings for the same asset")
    for actual, quantity in zip(amounts, expected, strict=True):
        if Decimal(actual or "0") != quantity or (actual is None) != (quantity == 0):
            raise AssertionError(f"{case} expected {expected} but observed {amounts}")
    supply = Decimal(previous_supply) + minted - burned - fee
    if supply != Decimal(snapshot["fee_supply"]) or snapshot["fee_supply"] != snapshot["asset_supply"]:
        raise AssertionError(f"{case} expected shared supply {supply}, observed {snapshot}")
    return amounts


def check_shared_balances(before, previous_supply, snapshot, case):
    actual = [account["balance"] for account in snapshot["accounts"]]
    if actual != snapshot["fee_holdings"]:
        raise AssertionError(f"same asset has different projected and fee holdings: {snapshot}")
    charged = Decimal(previous_supply) - Decimal(snapshot["fee_supply"])
    if charged <= 0:
        raise AssertionError(f"expected a certified fee burn for {case}")
    source, recipient = (Decimal(value or "0") for value in before)
    moved = {"transfer": Decimal(7), "fee-exact": source - charged}.get(case, Decimal(0))
    expected = (source - charged - moved, recipient + moved)
    for balance, amount in zip(actual, expected, strict=True):
        if (amount == 0) != (balance is None) or Decimal(balance or "0") != amount:
            raise AssertionError(f"{case} shared-currency expected {expected}, observed {actual}")
    return actual


def run(args, *command):
    if (getattr(args, "fee_asset_transfers", False) or getattr(args, "fee_asset_supply", False)) and command[0] == args.oracle:
        command = (command[0], "--fee-asset-transfers", *command[1:])
    return subprocess.check_output(command, text=True, timeout=args.timeout).strip()


def same_except_commit_qc(first, second):
    """A stock validator may retain another valid exact-quorum signature for the same decision."""
    if first == second:
        return True
    def surrounding(wire):
        cursor = 41
        for _ in range(4):
            start, cursor = field_span(wire, cursor)
        if cursor != len(wire) or wire[start] != 1:
            raise ValueError("expected original signed block with CommitQC")
        certificate, end = field_span(wire, start + 1)
        if end != len(wire):
            raise ValueError("unexpected certificate suffix")
        _, after_header = field_span(wire, certificate)
        qc, after_qc = field_span(wire, after_header)
        view = memoryview(wire)
        return view[:32], view[40:qc], view[after_qc:]
    return surrounding(first) == surrounding(second)


def stored_block(store, height, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        with (store / "blocks.index").open("rb") as index:
            index.seek((height - 1) * 16)
            entry = index.read(16)
        if len(entry) == 16:
            offset, length = struct.unpack("<QQ", entry)
            if not 41 < length <= 64 * 1024 * 1024:
                raise AssertionError(f"invalid canonical block size {length}")
            with (store / "blocks.data").open("rb") as blocks:
                blocks.seek(offset)
                block = blocks.read(length)
            if len(block) == length:
                return block
        time.sleep(0.2)
    raise TimeoutError(f"Rust did not publish H{height} in {store}")


def wait_applied(ports, height, timeout):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            for port in ports:
                with urlopen(f"http://127.0.0.1:{port}/status", timeout=2) as reply:
                    if json.load(reply)["blocks"] < height:
                        break
            else:
                return
        except OSError:
            pass
        time.sleep(0.2)
    raise TimeoutError(f"validators did not publish H{height} before the asset query")


def common_state(args, net, work, ports):
    def query(port):
        mode = "supply-snapshot" if args.supply_operations else "snapshot"
        return json.loads(run(args, args.oracle, mode, net / "client.toml", work, str(port)))

    with ThreadPoolExecutor(max_workers=4) as pool:
        observations = list(pool.map(query, ports))
    if any(row != observations[0] for row in observations[1:]):
        raise ValueError("Rust validators disagree about the two asset holdings")
    return observations[0]


def capture_world(args, net, directory, ports, height):
    """Get the original, complete post-execution World from every idle validator."""
    with tempfile.TemporaryDirectory(prefix="makoto-validator-world-") as temp:
        paths = [Path(temp) / f"{i}.nrt" for i in range(len(ports))]

        def fetch(item):
            port, path = item
            deadline = time.monotonic() + args.timeout
            delay = 1
            while True:
                result = subprocess.run([args.oracle, "world", net / "client.toml", str(port), str(height), path],
                                        text=True, capture_output=True, timeout=args.timeout)
                if result.returncode == 0:
                    return result.stdout.strip()
                retryable = any(status in result.stderr for status in ("429 Too Many Requests", "503 Service Unavailable"))
                if not retryable or time.monotonic() >= deadline:
                    refusals = [line for line in (net.parent / f"validator-{ports.index(port)}.log").read_text().splitlines()
                                if "native resource names current cut refused" in line]
                    raise RuntimeError(f"H{height} World export from port {port} failed; "
                                       f"{refusals[-1:] or result.stderr[:200]}")
                time.sleep(min(delay, max(0, deadline - time.monotonic())))
                delay = min(8, delay * 2)

        with ThreadPoolExecutor(max_workers=4) as pool:
            reports = list(pool.map(fetch, zip(ports, paths)))
        first = paths[0].read_bytes()
        if any(other.read_bytes() != first for other in paths[1:]) or len(set(reports)) != 1:
            raise AssertionError(f"validators served different World snapshots at H{height}")
        (directory / f"{height}.world.nrt").write_bytes(first)
        if args.supply_operations:
            key_paths = [path.with_suffix(".contract-keys.bare") for path in paths]
            keys = key_paths[0].read_bytes()
            if any(path.read_bytes() != keys for path in key_paths[1:]):
                raise AssertionError(f"Rust validators returned different contract-state keys at H{height}")
            (directory / f"{height}.contract-keys.bare").write_bytes(keys)
        count, schema, root = reports[0].split()
        print(f"Rust H{height}: all four complete World snapshots agree ({count} entries, root {root}).", flush=True)
        return {"height": height, "entries": int(count), "schema": schema, "world_root": root}


def write_json(path, value):
    path.write_text(json.dumps(value, indent=2) + "\n")


def reader_seed(config, path):
    """Stage only the disposable Ed25519 reader in the temporary identity directory."""
    value = tomllib.loads(config.read_text())["account"]["private_key"]
    if not value.lower().startswith("802620") or len(value) != 70:
        raise ValueError("expected a disposable Ed25519 seed")
    with path.open("xb") as stream:
        stream.write(bytes.fromhex(value[6:]))
    path.chmod(0o600)


def fetch_native(args, work, height, evidence, origin, seed, expected=0):
    env = dict(os.environ, PATH=str(work / "empty"))
    command = [args.binary, "fetch-evidence", work / "checkpoint.json", work / "history",
               str(height), evidence, origin, seed]
    answer = subprocess.run(command, cwd=work, env=env, stdin=subprocess.DEVNULL,
                            text=True, capture_output=True, timeout=args.timeout)
    if answer.returncode != expected:
        raise AssertionError(f"H{height} native evidence exited {answer.returncode}, expected {expected}: "
                             f"{answer.stdout[-650:]} {answer.stderr[-150:]}")
    if expected == 0 and answer.stdout.splitlines()[-1:] != [f"evidence {height}"]:
        raise AssertionError("missing native evidence receipt")


def refuse_damaged_evidence(args, work, height, profile, key, origin, seed, alternate):
    """A second validator cannot replace a corrupt original in an existing public archive."""
    with tempfile.TemporaryDirectory(prefix="makoto-evidence-damaged-cache-") as temp:
        scratch = Path(temp)
        evidence, journal = scratch / "evidence", scratch / "history"
        evidence.mkdir()
        journal.mkdir()
        for record in sorted((work / "history").glob("*.sync")):
            if int(record.stem) <= height:
                shutil.copyfile(record, journal / record.name)
        name = f"{height}.wire"
        shutil.copyfile(work / name, evidence / name)
        damaged = evidence / f"{height}.world.nrt"
        damaged.write_bytes(b"invalid World")
        refusal = subprocess.run([args.binary, "follow-evidence", work / "checkpoint.json", journal,
                                  str(height), profile, key, origin, evidence, seed, str(height), "-", *alternate],
                                 env=dict(os.environ, PATH=""), cwd=work, capture_output=True,
                                 text=True, timeout=args.timeout)
        if (refusal.returncode != 19 or f"evidence {height}" in refusal.stdout.splitlines()
                or damaged.read_bytes() != b"invalid World"):
            raise AssertionError("damaged local evidence was accepted or replaced during failover")


@contextmanager
def follow_evidence(args, work, origin, through, profile, key, seed, alternate=()):
    command = [args.binary, "follow-evidence", work / "checkpoint.json", work / "history",
               str(through), profile, key, origin, work / "native-evidence", seed, "2", work / "opening.json", *alternate]
    with (work / "native-follow.txt").open("w") as output:
        proc = subprocess.Popen(command, cwd=work, env=dict(os.environ, PATH=str(work / "empty")),
                                stdin=subprocess.DEVNULL, stdout=output, stderr=subprocess.STDOUT)
        try:
            yield proc
        finally:
            if proc.poll() is None:
                proc.terminate()
            proc.wait(timeout=args.timeout)


def collect_cut(args, net, work, ports, height, proc):
    output = work / "native-evidence"
    deadline = time.monotonic() + args.timeout
    needed = [output / f"{height}.world.nrt"]
    if args.supply_operations:
        needed.append(output / f"{height}.contract-keys.bare")
    if args.delegated_supply:
        opening = json.loads((work / "opening.json").read_text())
        grant_names = ["roles.bare", *(f"permissions-{a['key']}.bare" for a in opening["accounts"])]
        needed.extend(output / f"{height}.{name}" for name in grant_names)
    if height == 2:
        needed.extend(output / name for name in OPENING_ORIGINALS)
    while not all(path.is_file() for path in needed):
        if proc.poll() is not None or time.monotonic() > deadline:
            raise AssertionError(f"Makoto follower stopped before H{height}: "
                                 f"{(work / 'native-follow.txt').read_text()[-750:]}")
        time.sleep(0.1)
    # The observer and the first validator's Rust reader share a rate-limited endpoint.
    # Keep the chain at this cut while the independent readers collect their originals.
    world = capture_world(args, net, work, ports, height)
    if args.delegated_supply:
        def grant_originals(peer):
            store = net / f"nodes/peer{peer}/state/kura/blocks/canonical"
            with tempfile.TemporaryDirectory(prefix="makoto-committed-grants-") as temp:
                blocks = []
                for h in range(1, height + 1):
                    block = Path(temp) / f"{h}.wire"
                    block.write_bytes(stored_block(store, h, args.timeout))
                    blocks.append(block)
                return json.loads(run(args, args.oracle, "grant-originals",
                                      *(a["key"] for a in opening["accounts"]), *blocks))
        with ThreadPoolExecutor(max_workers=4) as pool:
            observations = list(pool.map(grant_originals, range(4)))
        if any(item != observations[0] for item in observations[1:]) or set(observations[0]) != set(grant_names):
            raise AssertionError(f"four Rust validators disagree on authority originals at H{height}")
        for name, encoded in observations[0].items():
            data = bytes.fromhex(encoded)
            if (output / f"{height}.{name}").read_bytes() != data:
                raise AssertionError(f"Makoto grant reconstruction differs from all four Rust Kura originals at H{height} for {name}")
            (work / f"{height}.{name}").write_bytes(data)
    if args.supply_operations:
        name = f"{height}.contract-keys.bare"
        if (output / name).read_bytes() != (work / name).read_bytes():
            raise AssertionError(f"Makoto contract-state keys differ from all four Rust readers at H{height}")
    if (output / f"{height}.world.nrt").read_bytes() != (work / f"{height}.world.nrt").read_bytes():
        raise AssertionError(f"native Torii acquisition differs from all four Rust Worlds at H{height}")
    if height == 2:
        for name in OPENING_ORIGINALS:
            received = (output / name).read_bytes()
            expected = (work / name).read_bytes()
            if (json.loads(received) != json.loads(expected) if name == "fee-holdings.json" else received != expected):
                raise AssertionError(f"native signed query for {name} differs from all four Rust readers")
    print(f"Native H{height}: fetched the certified block and complete World directly from Torii.", flush=True)
    return world


def capture(args, work):
    with (validators(args) as (_, info), tempfile.TemporaryDirectory(prefix="makoto-reader-identity-") as runtime,
          ExitStack() as stack):
        net = Path(info["network"])
        ports = [int(tomllib.loads((net / f"peer{i}.toml").read_text())["torii"]["address"]
                     .split("#")[0].rsplit(":", 1)[1]) for i in range(4)]
        stores = [net / f"nodes/peer{i}/state/kura/blocks/canonical" for i in range(4)]
        genesis = net / "genesis.signed.nrt"
        pin = (net / "genesis.expected_hash").read_text().strip()
        shutil.copyfile(genesis, work / "genesis.signed.nrt")
        (work / "genesis.expected_hash").write_text(pin + "\n")
        proof = [args.checkpoint, "--genesis", genesis, "--genesis-hash", pin,
                 "--chain-id", "makoto-local-observer"]
        issuer = args.issuer_requires_binding
        if issuer is not None:
            write_json(work / "issuer-scenario.json", {"bindings": issuer})
        setup = {None: "setup", "none": "setup-issuer", "sender": "setup-bound-sender", "both": "setup-bound-both"}[issuer]
        credentials = []
        if args.delegated_supply:
            signer = Path(runtime) / "delegate.seed"
            signer.write_bytes(os.urandom(32))
            signer.chmod(0o600)
            credentials = ["--delegate-seed", signer]
            setup = "setup-delegated"
        run(args, args.oracle, *credentials, setup, net / "client.toml", work)
        for store in stores:
            stored_block(store, 2, args.timeout)
        # The committed genesis includes the result preimage required to prove a later anchor.
        (work / "1.wire").write_bytes(stored_block(stores[0], 1, args.timeout))
        anchor = work / "checkpoint.json"
        prefix = tomllib.loads((net / "client.toml").read_text())["account"]["chain_discriminant"]
        anchor.write_text(run(args, *proof, "--store", stores[0], "--last-height", "2",
                              "--chain-discriminant", str(prefix)))
        wait_applied(ports, 2, args.timeout)
        (work / "2.wire").write_bytes(stored_block(stores[0], 2, args.timeout))
        with ThreadPoolExecutor(max_workers=4) as pool:
            originals = list(pool.map(lambda port: json.loads(run(args, args.oracle, "originals", net / "client.toml", work, str(port))), ports))
        if any(original != originals[0] for original in originals[1:]):
            raise AssertionError("validator queries disagree about the opening definition or typed holdings")
        (work / "definition.bare").write_bytes(bytes.fromhex(originals[0]["definition_value"]))
        (work / "parameters.bare").write_bytes(bytes.fromhex(originals[0]["parameters_value"]))
        (work / "fee-definition.bare").write_bytes(bytes.fromhex(originals[0]["fee_definition_value"]))
        (work / "fee-holdings.json").write_text(json.dumps(originals[0]["fee_holdings"], separators=(",", ":")))
        write_json(work / "rust-opening-originals.json", originals[0])
        profile, key, seed = [Path(runtime) / name for name in ("peer.profile", "observer.key", "reader.seed")]
        subprocess.run([args.profile, net / "observer.toml", genesis, info["remote"], profile, key],
                       check=True, timeout=args.timeout, cwd=net)
        reader_seed(net / "client.toml", seed)
        output = work / "native-evidence"
        output.mkdir(mode=0o700)
        opening = common_state(args, net, work, ports)
        if (opening.pop("fee_holdings"), opening.pop("fee_supply")) != (
                originals[0]["fee_holdings"], originals[0]["fee_supply"]):
            raise AssertionError("opening fee holdings or supply changed between independent Rust queries")
        selected_supply = Decimal(opening.pop("asset_supply")) if args.supply_operations else None
        expected = [a["balance"] for a in opening["accounts"]]
        previous_supply = originals[0]["fee_supply"]
        previous_fee_holdings = originals[0]["fee_holdings"]
        if args.fee_asset_transfers or args.fee_asset_supply:
            if expected != originals[0]["fee_holdings"] or expected[1] is not None or Decimal(expected[0]) <= 7:
                raise AssertionError(f"invalid shared fee-currency opening {expected}")
            if originals[0]["definition_value"] != originals[0]["fee_definition_value"]:
                raise AssertionError("shared asset has inconsistent opening definitions")
            marker = "shared-supply.json" if args.fee_asset_supply else "shared-currency.json"
            write_json(work / marker, {"definition": opening["definition"]})
        elif expected != ["100", None]:
            raise ValueError(f"unexpected genesis asset holdings after registration: {expected}")
        tip = json.loads(run(args, *proof, "--store", stores[0], "--tip", "2"))
        opening.update(parent_height=tip["height"], parent_hash=tip["core_hash"], parent_result=tip["result"])
        if args.delegated_supply:
            opening["capture_permissions"] = True
        write_json(work / "opening.json", opening)
        origin = f"http://127.0.0.1:{ports[0]}"
        cases = SUPPLY_CASES if args.supply_operations else SHARED_CASES if args.fee_asset_transfers else CASES
        if args.fee_asset_supply:
            cases = SHARED_SUPPLY_CASES
        if args.delegated_supply:
            cases = DELEGATED_CASES
        if issuer in {"none", "sender"}:
            cases = [(case, "rejected", ["100", None]) for case, _, _ in CASES]
        first_origin, alternate = origin, ()
        if args.evidence_failover:
            # Keep this local port bound and unserved while the primary P2P peer stays healthy.
            closed = stack.enter_context(socket.socket())
            closed.bind(("127.0.0.1", 0))
            first_origin = f"http://127.0.0.1:{closed.getsockname()[1]}"
            secondary = tomllib.loads((net / "peer1.toml").read_text())
            profile2, secret2 = Path(runtime) / "second.profile", Path(runtime) / "second.key"
            run(args, args.profile, net / "observer.toml", genesis, secondary["public_key"], profile2, secret2)
            if secret2.read_bytes() != key.read_bytes():
                raise AssertionError("alternate profile changed the observer identity")
            secret2.unlink()
            alternate = (profile2, f"http://127.0.0.1:{ports[1]}")
        follower = stack.enter_context(follow_evidence(args, work, first_origin, 2 + len(cases),
                                                       profile, key, seed, alternate))
        worlds = [collect_cut(args, net, work, ports, 2, follower)]
        rows = []
        outcome_mode = "issuer-outcome" if issuer in {"none", "sender"} else "outcome"
        # Rust reports which unbound participant failed its native issuer check.
        missing_subject = [opening["accounts"][1 if issuer == "sender" else 0]["key"]] if outcome_mode == "issuer-outcome" else []
        for height, (case, expected_outcome, balances) in enumerate(cases, start=3):
            quote = run(args, args.oracle, *credentials, case, net / "client.toml", work)
            block_file = work / f"{height}.wire"
            originals = [stored_block(store, height, args.timeout) for store in stores]
            # Different exact-quorum signer sets may represent the same certified block.
            outcomes = []
            for block in originals:
                block_file.write_bytes(block)
                mode = "fee-custody-outcome" if case in {"delegated-overdraw", "fee-near-drain", "fee-full-drain", "burn-overdraw", "mint-burn-rollback", "mint-burn-fee-rollback"} else outcome_mode
                if case == "zero-mint":
                    mode = "zero-mint-outcome"
                outcomes.append(run(args, args.oracle, mode, block_file, work / f"{case}.nrt", *missing_subject))
            if outcomes != [expected_outcome] * 4:
                raise ValueError(f"expected {expected_outcome} on all four Rust validators: {outcomes}")
            wait_applied(ports, height, args.timeout)
            worlds.append(collect_cut(args, net, work, ports, height, follower))
            snapshot = common_state(args, net, work, ports)
            if args.fee_asset_supply:
                balances = check_shared_supply(expected, previous_supply, snapshot, case, Decimal(quote))
                expected, previous_supply = balances, snapshot["fee_supply"]
            elif args.fee_asset_transfers:
                balances = check_shared_balances(expected, previous_supply, snapshot, case)
                expected, previous_supply = balances, snapshot["fee_supply"]
            elif [a["balance"] for a in snapshot["accounts"]] != balances:
                raise ValueError(f"unexpected Rust transfer or rollback result at H{height}: {snapshot}")
            if args.delegated_supply:
                fee = Decimal(previous_supply) - Decimal(snapshot["fee_supply"])
                paid = Decimal(previous_fee_holdings[1]) - Decimal(snapshot["fee_holdings"][1])
                if fee <= 0 or paid != fee or fee != Decimal(quote) or previous_fee_holdings[0] != snapshot["fee_holdings"][0]:
                    raise AssertionError(f"unexpected delegated payer, charged holdings or burned supply at H{height}")
                previous_supply, previous_fee_holdings = snapshot["fee_supply"], snapshot["fee_holdings"]
            rows.append({"height": height, "outcome": outcomes[0], "accounts": snapshot["accounts"],
                         "fee_holdings": snapshot["fee_holdings"], "fee_supply": snapshot["fee_supply"]})
            if args.fee_asset_supply:
                kind = {"mint": "mint", "burn": "burn", "burn-fee-exact": "burn"}.get(case, "asset-effects")
                rows[-1].update(operation=kind, asset_supply=snapshot["asset_supply"], signed_fee=quote)
            elif args.supply_operations:
                kind, delta = SUPPLY_EFFECTS[case]
                selected_supply += delta
                if Decimal(snapshot["asset_supply"]) != selected_supply:
                    raise AssertionError(f"incorrect supply after {case}: {snapshot['asset_supply']}")
                rows[-1].update(operation=kind, asset_supply=snapshot["asset_supply"])
            print(f"Rust H{height}: {case} {outcomes[0]}, holdings {balances} on all four validators", flush=True)
        write_json(work / "rust-effects.json", rows)
        height = rows[-1]["height"]
        certificates = [json.loads(run(args, *proof, "--store", store, "--receipts", str(height)))
                        for store in stores]
        if any(proof_rows != certificates[0] for proof_rows in certificates[1:]):
            raise ValueError("Rust validators disagree about the certified transfer history")
        schema = run(args, args.checkpoint, "--baseline-world-schema")
        for world, receipt in zip(worlds, certificates[0], strict=True):
            if (world["height"], world["schema"], world["world_root"]) != (
                    receipt["height"], schema, receipt["world_root"]):
                raise AssertionError(f"complete World differs from the selected schema or certified root at H{world['height']}")
        write_json(work / "rust-finality.json", certificates[0])
        write_json(work / "rust-worlds.json", worlds)
        if follower.wait(timeout=args.timeout):
            raise AssertionError(f"native follower failed: {(work / 'native-follow.txt').read_text()[-750:]}")
        log = (work / "native-follow.txt").read_text().splitlines()
        observed = [line for line in log if line.startswith("evidence ")]
        if observed != [f"evidence {w['height']}" for w in worlds]:
            raise AssertionError(f"unexpected durable World capture sequence: {observed}")
        live = native(args, work, "replay", anchor, work / "history")
        if live != [(r["height"], r["core_hash"], r["result"]) for r in certificates[0]]:
            raise AssertionError("native P2P receipts differ from the Rust Kura receipts")
        if args.evidence_failover:
            if not any("executed block unavailable" in entry for entry in log):
                raise AssertionError("unavailable primary evidence origin did not precede verified fallback")
            with tempfile.TemporaryDirectory(prefix="makoto-invalid-evidence-source-") as temporary:
                scratch = Path(temporary)
                for extra in ((profile, origin), (alternate[0],)):
                    invalid = subprocess.run([args.binary, "follow-evidence", anchor, work / "history",
                                              "2", profile, key, first_origin, scratch, seed, "2", "-", *extra],
                                             capture_output=True, timeout=args.timeout)
                    if invalid.returncode != 13 or any(scratch.iterdir()):
                        raise AssertionError("invalid evidence peer set was not refused before publication")
                unavailable = bytearray(profile.read_bytes())
                if unavailable[:4] != b"MKP1":
                    raise AssertionError("unexpected public peer profile")
                unavailable[132:134] = closed.getsockname()[1].to_bytes(2, "big")
                unreachable = scratch / "unreachable.profile"
                unreachable.write_bytes(unavailable)
                fresh = scratch / "evidence"
                fresh.mkdir()
                restart = subprocess.run([args.binary, "follow-evidence", anchor, scratch / "history",
                                          str(height), unreachable, key, first_origin, fresh, seed, str(height),
                                          "-", *alternate], env=dict(os.environ, PATH=""), cwd=work,
                                         text=True, capture_output=True, timeout=args.timeout)
                if (restart.returncode or "TCP connection failed" not in restart.stdout + restart.stderr
                        or restart.stdout.splitlines()[-1:] != [f"evidence {height}"]):
                    raise AssertionError(f"could not recover both transports: {restart.stdout[-350:]} {restart.stderr[-350:]}")
                for suffix in ("wire", "world.nrt", "contract-keys.bare"):
                    name = f"{height}.{suffix}"
                    if (output / name).read_bytes() != (fresh / name).read_bytes():
                        raise AssertionError(f"restarted evidence follower changed {name}")
            refuse_damaged_evidence(args, work, height, profile, key, first_origin, seed, alternate)
            write_json(work / "verified-evidence-failover.json", {"through": height, "primary_p2p": "healthy",
                       "primary_torii": "unavailable", "alternate_torii": "authenticated",
                       "fresh_history_both_primary_endpoints_unavailable": "verified",
                       "duplicate_identity": "refused", "missing_origin": "refused", "damaged_cache": "refused"})
        actual = native_effects(args, work, height, work / "opening.json", output)
        expected = native_effects(args, work, height, work / "opening.json", work)
        if actual.returncode or expected.returncode or actual.stdout != expected.stdout:
            raise AssertionError(f"native and Rust-supplied originals disagree: {actual.stdout[-300:]}")
        compare_observations(actual.stdout, certificates[0], rows)
        # Reuse archived evidence after moving past the cut, without a reachable listener.
        fetch_native(args, work, 2, output, "http://127.0.0.1:1", seed)
        with tempfile.TemporaryDirectory(prefix="makoto-unprivileged-read-") as temporary:
            refused = Path(temporary)
            other = refused / "reader.seed"
            other.write_bytes(os.urandom(32))
            other.chmod(0o600)
            fetch_native(args, work, height, refused, origin, other, 19)
            if list(refused.glob("*.wire")) or list(refused.glob("*.nrt")):
                raise AssertionError("unprivileged request published an original")
        # A new destination cannot substitute the current World for a missed cut.
        with tempfile.TemporaryDirectory(prefix="makoto-missed-cut-") as temporary:
            missed = Path(temporary)
            fetch_native(args, work, 2, missed, f"http://127.0.0.1:{ports[0]}", seed, 19)
            if not (missed / "2.wire").is_file() or (missed / "2.world.nrt").exists():
                raise AssertionError("historical raw block or current-cut refusal differs from Rust")
        print("Native transfer receipts agreed from independently downloaded originals. "
              "Cached replay and refusal of a missed World cut passed.", flush=True)


def native_effects(args, work, height, opening, evidence, checkpoint=None):
    return subprocess.run(
        [args.binary, "transfer-effects", checkpoint or work / "checkpoint.json", work / "history",
         str(height), opening, evidence],
        env=dict(os.environ, PATH=str(work / "empty")), cwd=work, stdin=subprocess.DEVNULL,
        text=True, capture_output=True, timeout=args.timeout)


def refusal(args, work, cutoff, opening, evidence, status, affected, checkpoint=None):
    result = native_effects(args, work, cutoff, opening, evidence, checkpoint)
    for line in result.stdout.splitlines():
        words = line.split()
        if words and words[0] in {"transfer", "mint", "burn", "asset-effects", "balance", "asset-supply", "fee-balance", "fee-supply"} and int(words[1]) >= affected:
            raise AssertionError(f"refusal emitted effects at or beyond H{affected}: {line}")
    allowed = status if isinstance(status, tuple) else (status,)
    if result.returncode not in allowed:
        raise AssertionError(f"expected status {status}, got {result.returncode}: {result.stdout}")


def negative_openings(args, work):
    opening = json.loads((work / "opening.json").read_text())
    for field, status in (("parent_hash", 17), ("parent_result", 17), ("definition", 19),
                          ("accounts", (18, 19)), ("balance", 19), ("absence", 19), ("max_scale", 19)):
        changed = copy.deepcopy(opening)
        if field == "accounts":
            changed["accounts"].pop()
        elif field == "balance":
            changed["accounts"][0]["balance"] = "101"
        elif field == "absence":
            changed["accounts"][1]["balance"] = "1"
        elif field == "max_scale":
            changed[field] -= 1
        else:
            current = changed[field]
            changed[field] = ("0" if current[0] != "0" else "1") + current[1:]
        with tempfile.TemporaryDirectory(prefix="makoto-transfer-opening-") as temp:
            path = Path(temp) / "opening.json"
            write_json(path, changed)
            cutoff = opening["parent_height"] + 1
            refusal(args, work, cutoff, path, work, status, cutoff)
        print(f"Native Makoto refused mismatched {field} before emitting projected effects.")


def negative_evidence(args, work):
    cases = (("2.world.nrt", "3.world.nrt", 3), ("4.world.nrt", "3.world.nrt", 4),
             ("3.wire", "4.wire", 3), ("5.wire", None, 5),
             ("parameters.bare", "alter", 3), ("parameters.bare", None, 3), ("definition.bare", "alter", 3),
             ("fee-definition.bare", "alter", 3), ("fee-definition.bare", None, 3),
             ("fee-holdings.json", "holding", 3), ("fee-holdings.json", None, 3))
    if any((work / marker).is_file() for marker in ("shared-currency.json", "shared-supply.json")):
        cases += (("fee-definition.bare", "clear-projected-alias", 3),
                  ("7.world.nrt", "6.world.nrt", 7))
    if any("asset_supply" in row for row in json.loads((work / "rust-effects.json").read_text())):
        cases += (("2.contract-keys.bare", None, 3), ("3.contract-keys.bare", "alter", 4))
    opening = json.loads((work / "opening.json").read_text())
    if opening.get("capture_permissions"):
        delegate = opening["accounts"][1]["key"]
        owner = opening["accounts"][0]["key"]
        cases = [case for case in cases if case[2] <= 5]
        cases.extend(((f"2.permissions-{delegate}.bare", None, 3),
                      (f"2.permissions-{delegate}.bare", f"2.permissions-{owner}.bare", 3),
                      ("3.roles.bare", None, 4), ("3.roles.bare", "alter", 4)))
    for name, substitute, cutoff in cases:
        with tempfile.TemporaryDirectory(prefix="makoto-wrong-world-") as temp:
            directory = Path(temp)
            for src in (*(work / fname for fname in OPENING_ORIGINALS), *work.glob("*.wire"), *work.glob("*.world.nrt"), *work.glob("*.contract-keys.bare"), *work.glob("*.permissions-*.bare"), *work.glob("*.roles.bare")):
                if src.name != name:
                    shutil.copyfile(src, directory / src.name)
            if substitute == "alter":
                original = bytearray((work / name).read_bytes())
                original[-1] ^= 1
                (directory / name).write_bytes(original)
            elif substitute == "holding":
                holdings = json.loads((work / name).read_text())
                holdings[0] = None if holdings[0] is not None else "1"
                (directory / name).write_text(json.dumps(holdings, separators=(",", ":")))
            elif substitute == "clear-projected-alias":
                # The universal XOR fixture has four initial compact fields under 128 bytes.
                # Removing its query-projected alias preserves the World definition claim.
                original = (work / name).read_bytes()
                start = 0
                for _ in range(3):
                    if original[start] >= 128:
                        raise AssertionError("unexpected XOR definition prefix")
                    start += 1 + original[start]
                length = original[start]
                if not 1 < length < 128 or original[start + 1] != 1:
                    raise AssertionError("expected the signed XOR query's Some(alias)")
                (directory / name).write_bytes(original[:start] + bytes([1, 0]) + original[start + 1 + length:])
            elif substitute is not None:
                shutil.copyfile(work / substitute, directory / name)
            refusal(args, work, cutoff, work / "opening.json", directory, 19, cutoff)
        print(f"Native Makoto refused {name} ({substitute or 'absent'}) before emitting H{cutoff} effects.")


def negative_subject_prefix(args, work):
    scenario = work / "issuer-scenario.json"
    bindings = json.loads(scenario.read_text())["bindings"] if scenario.exists() else args.issuer_requires_binding
    if bindings not in {"sender", "both"}:
        return
    trusted = json.loads((work / "checkpoint.json").read_text())
    for replace in (None, (trusted["chain_discriminant"] + 1) % 65536):
        changed = dict(trusted)
        if replace is None:
            del changed["chain_discriminant"]
        else:
            changed["chain_discriminant"] = replace
        with tempfile.TemporaryDirectory(prefix="makoto-issuer-prefix-") as temp:
            checkpoint = Path(temp) / "checkpoint.json"
            write_json(checkpoint, changed)
            refusal(args, work, 3, work / "opening.json", work, 19, 3, checkpoint)
    print("Native Makoto refused missing and mismatched I105 prefixes before emitting H3 effects.")


def compare_observations(stdout, rust_finality, rows):
    output = stdout.splitlines()
    certified = receipts("\n".join(line for line in output if line.startswith("certified ")))
    expected_receipts = [(r["height"], r["core_hash"], r["result"]) for r in rust_finality]
    if certified != expected_receipts:
        raise AssertionError(f"Makoto finality differs from Rust\nexpected {expected_receipts}\nactual {certified}")
    actual = [line for line in output if not line.startswith("certified ")]
    expected = []
    for row in rows:
        h = row["height"]
        expected.append(f'{row.get("operation", "transfer")} {h} 0 {row["outcome"]}')
        for account in row["accounts"]:
            balance = account["balance"] if account["balance"] is not None else "absent"
            expected.append(f'balance {h} {account["key"]} {balance}')
        for account, holding in zip(row["accounts"], row["fee_holdings"], strict=True):
            expected.append(f'fee-balance {h} {account["key"]} {holding if holding is not None else "absent"}')
        if "asset_supply" in row:
            expected.append(f'asset-supply {h} {row["asset_supply"]}')
        expected.append(f'fee-supply {h} {row["fee_supply"]}')
    if actual != expected:
        raise AssertionError(f"Makoto transfer effects differ from Rust\nexpected {expected}\nactual {actual}")
    print(f"Native Makoto matched {len(certified)} verified Rust finality receipts "
          f"and each transfer outcome, projected holding, fee holding, and fee supply for {len(rows)} transactions.", flush=True)


def compare(args, work):
    rows = json.loads((work / "rust-effects.json").read_text())
    rust_finality = json.loads((work / "rust-finality.json").read_text())
    result = native_effects(args, work, rows[-1]["height"], work / "opening.json", work)
    if result.returncode:
        raise AssertionError(f"native transfer-effects exited {result.returncode}\n"
                             f"stdout: {result.stdout}\nstderr: {result.stderr}")
    compare_observations(result.stdout, rust_finality, rows)
    negative_openings(args, work)
    negative_evidence(args, work)
    negative_subject_prefix(args, work)


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", type=Path, default=ROOT.parent / "iroha-makoto/bins/iroha3_peer/target/debug/iroha3_peer")
    p.add_argument("--oracle", type=Path, default=ROOT / "target/debug/examples/makoto_transfer_state")
    p.add_argument("--profile", type=Path, default=ROOT / "target/debug/examples/makoto_peer_profile")
    p.add_argument("--checkpoint", type=Path, default=ROOT / "target/debug/examples/makoto_peer_checkpoint")
    p.add_argument("--iroha", type=Path, help="optional CLI for validator-controller ping workloads")
    for name in ("irohad", "kagami"):
        p.add_argument("--" + name, type=Path, default=ROOT / "target/debug" / ("iroha3d" if name == "irohad" else name))
    p.add_argument("--evidence-failover", action="store_true", help="keep primary P2P up while obtaining exact evidence cuts from a second configured Torii origin")
    scenario = p.add_mutually_exclusive_group()
    scenario.add_argument("--delegated-supply", action="store_true", help="verify direct-grant mint and assigned-role burn by a distinct payer")
    scenario.add_argument("--supply-operations", action="store_true", help="verify owner mint, holder burn, atomic mixed rollback and a zero-mint refusal")
    scenario.add_argument("--fee-asset-supply", action="store_true", help="mint and burn the governed fee currency with an issuer assigned in signed genesis")
    scenario.add_argument("--fee-asset-transfers", action="store_true", help="transfer the governed fee currency through settlement, overdraft, fee rollback and an exact final spend")
    scenario.add_argument("--issuer-requires-binding", nargs="?", const="none", choices=("none", "sender", "both"),
                   help="require issuer bindings at H2 and bind neither account, the sender, or both accounts")
    p.add_argument("--timeout", type=int, default=300, help="per-operation timeout")
    mode = p.add_mutually_exclusive_group()
    mode.add_argument("--capture", type=Path, help="save a new public Rust oracle and native P2P history")
    mode.add_argument("--compare", type=Path, help="replay an existing public capture")
    args = p.parse_args()
    args.supply_operations = args.supply_operations or args.fee_asset_supply or args.delegated_supply
    args.binary = args.binary.resolve(strict=True)
    if args.compare:
        compare(args, args.compare.resolve(strict=True))
        return
    if args.iroha:
        args.iroha = args.iroha.resolve(strict=True)
    for key in ("oracle", "profile", "checkpoint", "irohad", "kagami"):
        setattr(args, key, getattr(args, key).resolve(strict=True))
    args.sample_asset, args.npos_epoch_blocks, args.wire_load_bytes = True, None, 0
    os.umask(0o077)
    if args.capture:
        args.capture.mkdir(mode=0o700)
        capture(args, args.capture.resolve())
    else:
        with tempfile.TemporaryDirectory(prefix="makoto-transfer-state-") as temp:
            capture(args, Path(temp))
            compare(args, Path(temp))


if __name__ == "__main__":
    main()
