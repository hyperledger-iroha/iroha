#!/usr/bin/env python3
"""Count signed V1 registration work separately from standalone TEST_RECORD.

The admission-only controls must consume zero proof kernels. No prefix
costs are subtracted. This diagnostic confers no State authority.
"""
from __future__ import annotations

import argparse
from functools import cache
import os
from pathlib import Path
import subprocess

if __package__:
    from . import (parliament_ballot_registration_accounting as framing,
                   parliament_ballot_registration_sites as standalone,
                   parliament_ballot_worker_shapes as wire)
else:
    import parliament_ballot_registration_accounting as framing
    import parliament_ballot_registration_sites as standalone
    import parliament_ballot_worker_shapes as wire

timing, sites, schedule = standalone.timing, standalone.sites, standalone.schedule
ledger, probe, require = timing.ledger, sites.probe, sites.require
SCHEMA = "parliament-canonical-registration-v1"
CASES = ("valid", "late-invalid", "wrong-signer", "wrong-body", "tampered")
REFUSALS = {"wrong-signer": "signer", "wrong-body": "body", "tampered": "wire"}
MEMBERS = {"body.nrt"} | {f"{case}.{part}" for case in CASES
                          for part in ("instruction.nrt", "signed.nrt", "signed.v1")}
EMPTY = dict.fromkeys(("aes256_keys", "aes256_blocks", "soft_aes256_encrypt", "field_word_products",
                       "scalar_word_products", "keccak_f1600", "proof_verifications"), 0)


@cache
def canonical_work() -> dict:
    """Include the canonical authority binding and the single verification profile."""
    source, = (c for c in schedule.report(timing.ROOT)["cases"]
               if (c["row"], c["role"]) == ("candidate", "registration"))
    path, = (p for p in source["paths"] if p["entry"] == "canonical_v1")
    phases = sites.field_products.verification("candidate", "registration")
    return {"proof_verifications": 1, "keccak_f1600": path["all_hashes_including_backend"]["keccak_f1600"],
            "scalar_word_products": sites.field_products.scalar_word_products(phases),
            "field_word_products": sites.field_products.word_products(phases)}


def plan(proof: bytes) -> dict:
    """The AES tree depends on the signed proof's public challenge."""
    require(len(proof) == framing.PROOF, "wrong signed registration proof length")
    return {**canonical_work(), **sites.proof_cipher_work(proof, "registration")}


def identity(root: Path, mode: str) -> tuple[dict, list[sites.Site]]:
    """Resolve only the checked release example and exact typed registration verifier."""
    require(mode in ledger.MODES, "wrong signed mode")
    builds = timing.driver.bound_inputs(root)
    worker = root / mode / ledger.REGISTRATION
    binary = sites.worker_image.Image.load(worker)
    require(binary.sha256 == builds[worker], "wrong signed registration binary")
    table = sites.inventory(binary, mode, signed_registration=True)
    return {"schema": SCHEMA, "mode": mode, "worker_sha256": binary.sha256,
            "counter_sha256": ledger.checked_counter(root, timing.ROOT),
            "build_sha256": builds[root / mode / "build-record.json"],
            "source_sha256": builds[root / mode / "source.sha256"],
            "sites": sites.site_rows(table), "profile_qualified": False}, table


def fixtures(folder: Path) -> tuple[dict, dict]:
    """Reconstruct canonical public frames and require each single-field mutation."""
    require(folder.resolve() == folder and {p.name for p in folder.iterdir()} == MEMBERS,
            "wrong signed fixture inventory")
    files = {k: ledger.evidence_member(folder / k, nonempty=True).read_bytes() for k in sorted(MEMBERS)}
    body = files["body.nrt"]
    payload = body[wire.HEADER:]
    require(len(payload) == framing.BODY and body == wire.frame("BallotBodyContextV1", payload),
            "noncanonical body")
    network, attempt, election, role = wire.split(payload)
    require([len(v) for v in (network, attempt, election, role)] == [32, 39, 39, 4]
            and int.from_bytes(role, "little") in wire.JURIES, "wrong binding jury")
    proofs = {}
    original = files["valid.instruction.nrt"]
    for case in CASES:
        instruction, signed, tx = (files[f"{case}.{k}"] for k in ("instruction.nrt", "signed.nrt", "signed.v1"))
        payload = instruction[wire.HEADER:]
        require(len(instruction) == framing.registration()["instruction_frame_bytes"]
                and instruction == wire.frame("RegisterParliamentCredentialV1", payload),
                "noncanonical registration instruction")
        governance, current, credential = wire.split(payload)
        commitment, auth, proof = wire.split(credential)
        require(governance == attempt and len(current) == len(election)
                and (current != election) == (case == "wrong-body")
                and [len(commitment), len(auth), len(proof)] == [128, 64, framing.PROOF],
                "wrong registration fields")
        require(signed.count(proof) == tx.count(proof) == 1, "signed transaction lacks its exact proof")
        if case == "wrong-body":
            require(credential == wire.split(original[wire.HEADER:])[2], "wrong-body changed credential")
        elif case == "late-invalid":
            layout = sites.model.proof_layout("candidate", "registration")
            index = sum(layout[k] for k in ("corrections", "multiplication_corrections", "u_tilde", "masked_witness"))
            expected = bytearray(original[wire.HEADER:])
            expected[-framing.PROOF + index] ^= 1
            require(payload == expected, "not the single late coefficient change")
        else:
            require(instruction == original, "unexpected instruction change")
        if case == "tampered":
            expected = bytearray(files["valid.signed.v1"])
            expected[-1] ^= 1
            require(signed == files["valid.signed.nrt"] and tx == expected, "unexpected wire mutation")
        elif case != "valid":
            require(signed != files["valid.signed.nrt"] and tx != files["valid.signed.v1"],
                    "missing re-signed transaction")
        proofs[case] = proof
    return {k: probe.digest(v) for k, v in files.items()}, proofs


def verdict(operation: str, case: str) -> tuple[int, dict]:
    """No local or inconclusive exit counts as a credential rejection."""
    if operation == "generate":
        require(case == "all", "invalid generation request")
        outcome, stage = "generated", "fixtures"
    else:
        require(operation in ("admit", "verify") and case in CASES, "invalid signed control")
        if case in REFUSALS:
            outcome, stage = "rejected", REFUSALS[case]
        elif operation == "admit":
            outcome, stage = "admitted", "admission"
        else:
            outcome, stage = ("accepted", "complete") if case == "valid" else ("rejected", "proof")
    return int(outcome == "rejected"), {"schema": SCHEMA, "operation": operation, "case": case,
            "outcome": outcome, "stage": stage, "profile_qualified": False,
            "backend_challenge_mismatch": operation == "generate"}


def child(base: Path, header: dict, op: str, case: str, inputs: dict, part: list[sites.Site],
          index: int, collect: bool, members: set[str]) -> dict:
    """Retain and replay a complete native call, including its request and raw exit."""
    worker = base.parent / ledger.REGISTRATION
    counter = base.parent.parent / timing.driver.COUNTER
    folder = base / "inputs"
    tag = f"{op}-{case}-{index}"
    page, receipt = base / f"{tag}.bin", base / f"{tag}.json"
    addresses = [s.address for s in part]
    command = [str(worker), op, str(folder)] + ([] if op == "generate" else [case])
    env = {"DYLD_INSERT_LIBRARIES": str(counter), "SITE_COUNTER_FILE": str(page)} if part else {}
    request = {"command": command, "cwd": str(base), "env": env, "inputs": inputs,
               "identity_sha256": probe.digest(sites.canonical(header)), "addresses": addresses, "ordinal": index}
    if collect:
        timing.driver.wait_for_idle()
        require(not ({"DYLD_INSERT_LIBRARIES", "SITE_COUNTER_FILE"} & os.environ.keys())
                and timing.hash_file(worker) == header["worker_sha256"]
                and timing.hash_file(counter) == header["counter_sha256"]
                and all(timing.hash_file(folder / name) == sha for name, sha in inputs.items()),
                "changed signed registration inputs or active observer")
        if part:
            with page.open("xb") as stream:
                os.fchmod(stream.fileno(), 0o600)
                stream.write(sites.page(addresses))
        result = subprocess.run(command, cwd=base, env=env, capture_output=True)
        probe.save_json(receipt, {"request": request, "exit": result.returncode,
                                 "stdout_hex": result.stdout.hex(), "stderr_hex": result.stderr.hex()})
    members.add(receipt.name)
    row = timing.read(receipt)
    code, expected = verdict(op, case)
    raw = bytes.fromhex(row["stdout_hex"])
    require(row.keys() == {"request", "exit", "stdout_hex", "stderr_hex"}
            and sites.canonical(row["request"]) == sites.canonical(request) and row["stderr_hex"] == ""
            and type(row["exit"]) is int and row["exit"] == code and raw.hex() == row["stdout_hex"]
            and sites.canonical(probe.strict_json(raw.decode())) == sites.canonical(expected),
            f"wrong signed registration result for {tag}")
    if not part:
        return {}
    members.add(page.name)
    return sites.read_page(ledger.evidence_member(page).read_bytes(), addresses)


def campaign(root: Path, mode: str, *, collect: bool = False) -> dict:
    """Count the prefixes and whole calls separately and require exact replay."""
    header, table = identity(root, mode)
    base = root / mode / "signed-registration"
    manifest = base / "SHA256SUMS"
    if collect:
        base.mkdir(mode=0o700)
        probe.save_json(base / "identity.json", header)
    else:
        original = ledger.evidence_member(manifest).read_bytes()
        ledger.checked_manifest(original, base, exhaustive=True)
    require(sites.canonical(header) == sites.canonical(timing.read(base / "identity.json")),
            "signed registration identity differs")
    members = {"identity.json", *(f"inputs/{name}" for name in MEMBERS)}
    child(base, header, "generate", "all", {}, [], 0, collect, members)
    inputs, proofs = fixtures(base / "inputs")
    facts = {"inputs": probe.digest(sites.canonical(inputs)), "cases": {}, "admission": {}}
    for case in CASES:
        for op in ("admit", "verify"):
            observed = {}
            for index, start in enumerate(range(0, len(table), sites.SLOTS)):
                observed.update(child(base, header, op, case, inputs, table[start:start + sites.SLOTS],
                                      index, collect, members))
            wanted = plan(proofs[case]) if op == "verify" and case not in REFUSALS else EMPTY
            facts["cases" if op == "verify" else "admission"][case] = sites.compare(
                mode, sites.totals(table, observed), wanted)
    require(all(timing.hash_file(base / "inputs" / name) == sha for name, sha in inputs.items()),
            "signed fixture changed during campaign")
    if collect:
        with manifest.open("x") as stream:
            for name in sorted(members):
                stream.write(f"{timing.hash_file(base / name)}  {name}\n")
    else:
        require(original == ledger.evidence_member(manifest).read_bytes(), "signed manifest changed")
    listed = ledger.checked_manifest(ledger.evidence_member(manifest).read_bytes(), base, exhaustive=True)
    require(listed.keys() == members and identity(root, mode)[0] == header, "signed campaign drift")
    return facts


def main(argv: list[str] | None = None) -> int:
    """Collect one signed registration series in a private external worker directory."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--workers", required=True, type=Path)
    parser.add_argument("--mode", required=True, choices=ledger.MODES)
    args = parser.parse_args(argv)
    root = ledger.evidence_root(args.workers)
    os.umask(0o077)
    require(root.is_dir() and not root.is_relative_to(timing.ROOT) and root.stat().st_uid == os.geteuid()
            and not root.stat().st_mode & 0o077 and (root / args.mode).resolve() == root / args.mode,
            "requires private worker directory")
    print(sites.canonical(campaign(root, args.mode, collect=True)).decode())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
