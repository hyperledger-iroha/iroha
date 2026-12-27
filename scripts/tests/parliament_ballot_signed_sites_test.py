"""Signed registration diagnostics using inert child, observer and binary doubles."""

from collections import Counter
import json
from pathlib import Path
import struct
import subprocess
from types import SimpleNamespace

import pytest

import parliament_ballot_signed_sites as signed
from parliament_ballot_registration_sites_test import reseal


CASES = ("valid", "late-invalid", "wrong-signer", "wrong-body", "tampered")
UNITS = ("proof_verifications", "keccak_f1600", "keccak_round_bcax", "keccak_round_rax1",
         "aese", "aesmc", "clmul64", "soft_aes256_key_schedule", "soft_aes256_encrypt", "scalar_clmul64")
PROOF_BYTES = 160_148
COEFFICIENT = 143_360 + 880 + 128 + 4_480
WORK = dict(proof_verifications=1, keccak_f1600=8_489, scalar_word_products=8_250_072,
            field_word_products=9_339_849)


def test_signed_schedule_uses_one_canonical_registration_and_the_public_challenge():
    assert signed.CASES == CASES
    assert signed.framing.PROOF == PROOF_BYTES
    assert signed.canonical_work() == WORK
    proof = bytes(PROOF_BYTES)
    assert signed.plan(proof) == {
        **WORK, "internal_nodes_expanded": 6_356, "leaves_revealed": 6_367,
        "aes256_keys": 19_090, "aes256_blocks": 1_871_854, "soft_aes256_encrypt": 477_514,
    }
    # A coefficient edit preserves the challenge. A grinding bit does not.
    changed = bytearray(proof)
    changed[COEFFICIENT] ^= 1
    assert signed.plan(bytes(changed)) == signed.plan(proof)
    changed[-(16 + 32 + 4) - 1] |= 128
    with pytest.raises(ValueError, match="grinding bits"):
        signed.plan(bytes(changed))


@pytest.mark.parametrize("delta", [-1, 1])
def test_signed_schedule_requires_the_entire_registration_proof(delta):
    with pytest.raises(ValueError, match="wrong signed registration proof length"):
        signed.plan(bytes(PROOF_BYTES + delta))


@pytest.mark.parametrize("roles,paths", [(0, 1), (2, 1), (1, 0), (1, 2)])
def test_schedule_requires_exactly_one_candidate_registration_path(monkeypatch, roles, paths):
    entry = {"entry": "canonical_v1", "all_hashes_including_backend": {"keccak_f1600": 8_489}}
    registration = {"row": "candidate", "role": "registration", "paths": [entry] * paths}
    vote = {**registration, "role": "vote", "paths": [entry]}
    monkeypatch.setattr(signed.schedule, "report", lambda _: {"cases": [vote, *([registration] * roles)]})
    # Exercise the source lookup even if another test already read the checked schedule.
    with pytest.raises(ValueError):
        signed.canonical_work.__wrapped__()


def test_identity_uses_only_the_bound_registration_image(tmp_path, monkeypatch):
    mode = "portable"
    root = tmp_path.resolve()
    folder = root / mode
    worker = folder / "canonical_registration"
    builds = {worker: "worker", folder / "build-record.json": "build", folder / "source.sha256": "source"}
    monkeypatch.setattr(signed.timing.driver, "bound_inputs", lambda path: builds)
    monkeypatch.setattr(signed.ledger, "checked_counter", lambda *_: "counter")
    image = SimpleNamespace(sha256="worker")
    monkeypatch.setattr(signed.sites.worker_image.Image, "load", lambda path: image if path == worker else None)

    def inventory(binary, name, *, signed_registration):
        assert binary is image and name == mode and signed_registration is True
        return [signed.sites.Site(4, "verify", 0, {"proof_verifications": 1})]

    monkeypatch.setattr(signed.sites, "inventory", inventory)
    header, table = signed.identity(root, mode)
    assert header == {"schema": "parliament-canonical-registration-v1", "mode": mode,
                      "worker_sha256": "worker", "counter_sha256": "counter", "source_sha256": "source",
                      "build_sha256": "build", "sites": signed.sites.site_rows(table), "profile_qualified": False}
    image.sha256 = "stale"
    with pytest.raises(ValueError, match="wrong signed registration binary"):
        signed.identity(root, mode)
    with pytest.raises(ValueError, match="wrong signed mode"):
        signed.identity(root, "debug")


def sample_frames(folder, *, wrong_coefficient=False, proof_size=PROOF_BYTES):
    """Exercise Norito field boundaries. The synthetic outer bytes never attest signatures."""
    wire = signed.wire
    attempt, election = b"a" * 39, b"e" * 39
    body = wire.join([b"n" * 32, attempt, election, (8).to_bytes(4, "little")])
    (folder / "body.nrt").write_bytes(wire.frame("BallotBodyContextV1", body))
    for case in CASES:
        current = b"x" * 39 if case == "wrong-body" else election
        proof = bytearray(proof_size)
        if case == "late-invalid":
            proof[COEFFICIENT + int(wrong_coefficient)] ^= 1
        credential = wire.join([b"c" * 128, b"h" * 64, proof])
        instruction = wire.frame("RegisterParliamentCredentialV1", wire.join([attempt, current, credential]))
        signer = b"other" if case == "wrong-signer" else b"member"
        frame = signer + instruction
        (folder / f"{case}.instruction.nrt").write_bytes(instruction)
        (folder / f"{case}.signed.nrt").write_bytes(frame)
        (folder / f"{case}.signed.v1").write_bytes(frame + bytes([int(case == "tampered")]))


def test_expected_frames_and_mutation_are_exact(tmp_path):
    folder = tmp_path.resolve()
    sample_frames(folder)
    hashes, proofs = signed.fixtures(folder)
    assert hashes == {p.name: signed.probe.digest(p.read_bytes()) for p in folder.iterdir()}
    assert len(hashes) == 16 and tuple(proofs) == CASES
    assert proofs["valid"] == bytes(PROOF_BYTES) and proofs["late-invalid"][COEFFICIENT] == 1
    for filename, reference, reason in (
        ("tampered.signed.v1", "valid.signed.v1", "wire mutation"),
        ("wrong-signer.signed.nrt", "valid.signed.nrt", "re-signed"),
        ("late-invalid.signed.v1", "valid.signed.v1", "exact proof"),
        ("wrong-body.instruction.nrt", "valid.instruction.nrt", "registration fields"),
        ("body.nrt", "valid.instruction.nrt", "noncanonical body"),
    ):
        target = folder / filename
        original = target.read_bytes()
        target.write_bytes((folder / reference).read_bytes())
        with pytest.raises(ValueError, match=reason):
            signed.fixtures(folder)
        target.write_bytes(original)
    sample_frames(folder, wrong_coefficient=True)
    with pytest.raises(ValueError, match="single late coefficient"):
        signed.fixtures(folder)
    sample_frames(folder, proof_size=PROOF_BYTES - 1)
    with pytest.raises(ValueError, match="noncanonical registration instruction"):
        signed.fixtures(folder)
    (folder / "extra").touch()
    with pytest.raises(ValueError, match="fixture inventory"):
        signed.fixtures(folder)


def child(command, operation, case):
    """Reproduce the public example's process contract independently of replay."""
    if operation == "generate":
        outcome, stage = "generated", "fixtures"
    elif case in ("wrong-signer", "wrong-body", "tampered"):
        outcome, stage = "rejected", {"wrong-signer": "signer", "wrong-body": "body", "tampered": "wire"}[case]
    elif operation == "admit":
        outcome, stage = "admitted", "admission"
    elif case == "valid":
        outcome, stage = "accepted", "complete"
    else:
        outcome, stage = "rejected", "proof"
    data = dict(schema="parliament-canonical-registration-v1", operation=operation, case=case,
                outcome=outcome, stage=stage, profile_qualified=False,
                backend_challenge_mismatch=operation == "generate")
    raw = json.dumps(data, separators=(",", ":")).encode() + b"\n"
    return subprocess.CompletedProcess(command, int(outcome == "rejected"), raw, b"")


def observe(control, mode, operation, case):
    """Fill only the armed slots, including all-zero prefixes for admission and early refusals."""
    assert control.stat().st_mode & 0o777 == 0o600
    page = bytearray(control.read_bytes())
    slots, = struct.unpack_from("<Q", page, 8)
    struct.pack_into("<Q", page, 16 + signed.sites.SLOTS * 16, 1)
    hits = [0] * len(UNITS)
    if operation == "verify" and case in CASES[:2]:
        n, keys, blocks = 8_489, 19_090, 1_871_854
        hits = [1, n, 600 * n, 120 * n]
        hits += ([14 * blocks + 13 * keys, 13 * blocks, 9_339_849, 0, 0, 0] if mode == "accel"
                 else [0, 0, 0, keys, 477_514, 8_250_072])
    for i in range(slots):
        address, count = struct.unpack_from("<QQ", page, 16 + 16 * i)
        assert count == 0 and address % 4 == 0
        struct.pack_into("<Q", page, 24 + 16 * i, hits[address // 4 - 1])
    control.write_bytes(page)


@pytest.mark.parametrize("change", ["DYLD_INSERT_LIBRARIES", "SITE_COUNTER_FILE", "worker", "counter", "body"])
def test_prelaunch_drift_never_starts_a_child(tmp_path, monkeypatch, change):
    root = tmp_path.resolve()
    base = root / "portable" / "signed-registration"
    (base / "inputs").mkdir(parents=True)
    paths = {"worker": base.parent / signed.ledger.REGISTRATION, "counter": root / signed.timing.driver.COUNTER,
             "body": base / "inputs" / "body.nrt"}
    for name, path in paths.items():
        path.write_bytes(name.encode())
    header = {name + "_sha256": signed.timing.hash_file(paths[name]) for name in ("worker", "counter")}
    inputs = {"body.nrt": signed.timing.hash_file(paths["body"])}
    for name in ("DYLD_INSERT_LIBRARIES", "SITE_COUNTER_FILE"):
        monkeypatch.delenv(name, raising=False)
    if change in paths:
        paths[change].write_bytes(b"modified")
    else:
        monkeypatch.setenv(change, "another observer")
    monkeypatch.setattr(signed.timing.driver, "idle", lambda: None)
    monkeypatch.setattr(signed.subprocess, "run", lambda *_a, **_kw: pytest.fail("unexpected launch"))
    part = [signed.sites.Site(4, "verify", 0, {"proof_verifications": 1})]
    with pytest.raises(ValueError, match="changed signed registration inputs or active observer"):
        signed.child(base, header, "verify", "valid", inputs, part, 0, True, set())
    assert not list(base.glob("verify-*"))


@pytest.mark.parametrize("mode", ["accel", "portable"])
def test_signed_campaign_checks_every_prefix_verdict_and_raw_page(tmp_path, monkeypatch, mode, capsys):
    root = tmp_path.resolve()
    root.chmod(0o700)
    (root / mode).mkdir()
    base = root / mode / "signed-registration"
    worker = root / mode / "canonical_registration"
    worker.write_bytes(b"inert test binary")
    counter = root / signed.timing.driver.COUNTER
    counter.write_bytes(b"inert observer")
    table = [signed.sites.Site(4 * (i + 1), "site", 0, {unit: 1}) for i, unit in enumerate(UNITS)]
    header = {"worker_sha256": signed.timing.hash_file(worker), "counter_sha256": signed.timing.hash_file(counter),
              "mode": mode}
    monkeypatch.setattr(signed, "identity", lambda *_: (header, table))
    monkeypatch.setattr(signed.timing.driver, "idle", lambda: None)
    calls = Counter()

    def fixtures(folder):
        return ({name: signed.timing.hash_file(folder / name) for name in signed.MEMBERS},
                dict.fromkeys(CASES, bytes(PROOF_BYTES)))

    def execute(command, *, cwd, env, capture_output):
        executable, operation, folder, *tail = command
        assert executable == str(worker) and Path(cwd) == base and capture_output
        assert folder == str(base / "inputs")
        if operation == "generate":
            assert not env and not tail
            Path(folder).mkdir()
            for name in signed.MEMBERS:
                (Path(folder) / name).write_bytes(name.encode())
            case = "all"
        else:
            case, = tail
            assert operation in ("admit", "verify") and case in CASES
            index = calls[operation, case]
            page = base / f"{operation}-{case}-{index}.bin"
            assert env == {"DYLD_INSERT_LIBRARIES": str(counter), "SITE_COUNTER_FILE": str(page)}
            observe(page, mode, operation, case)
        calls[operation, case] += 1
        return child(command, operation, case)

    monkeypatch.setattr(signed, "fixtures", fixtures)
    monkeypatch.setattr(signed.subprocess, "run", execute)
    for name in ("DYLD_INSERT_LIBRARIES", "SITE_COUNTER_FILE"):
        monkeypatch.delenv(name, raising=False)
    # Do not change the process-wide umask of the pytest runner.
    monkeypatch.setattr(signed.os, "umask", lambda _: None)
    assert signed.main(["--workers", str(root), "--mode", mode]) == 0
    collected = json.loads(capsys.readouterr().out)
    with pytest.raises(FileExistsError):
        signed.campaign(root, mode, collect=True)
    monkeypatch.setattr(signed.subprocess, "run", lambda *_args, **_kw: pytest.fail("replay launched a process"))
    actual = signed.campaign(root, mode)
    assert collected == actual
    assert len(actual["inputs"]) == 64
    assert calls == {("generate", "all"): 1, **{(op, case): 2 for op in ("admit", "verify") for case in CASES}}
    assert tuple(actual["cases"]) == tuple(actual["admission"]) == CASES
    assert actual["cases"]["valid"] == actual["cases"]["late-invalid"]
    assert actual["cases"]["valid"]["keccak_f1600"] == 8_489
    assert actual["cases"]["valid"]["scalar_word_products"] == (8_250_072 if mode == "portable" else 0)
    assert actual["cases"]["valid"]["field_word_products"] == (9_339_849 if mode == "accel" else 0)
    assert all(not any(row.values()) for row in actual["admission"].values())
    assert all(not any(actual["cases"][case].values()) for case in CASES[2:])

    def rejected(path, changed, reason):
        original = path.read_bytes()
        path.write_bytes(changed)
        reseal(base)
        with pytest.raises(ValueError, match=reason):
            signed.campaign(root, mode)
        path.write_bytes(original)
        reseal(base)

    receipt = base / "verify-late-invalid-0.json"
    row = json.loads(receipt.read_bytes())
    wrong = child([], "verify", "wrong-signer").stdout.hex()
    report = json.loads(bytes.fromhex(row["stdout_hex"]))
    claim = signed.sites.canonical({**report, "profile_qualified": True}).hex()
    for key, value in (("exit", True), ("exit", 4), ("stderr_hex", "00"), ("request", {}),
                       ("stdout_hex", wrong), ("stdout_hex", claim)):
        rejected(receipt, signed.sites.canonical({**row, key: value}), "wrong signed registration result")
    rejected(base / "identity.json", b"{}", "identity differs")
    rejected(base / "inputs/body.nrt", b"another body", "wrong signed registration result")
    for tag in ("verify-valid", "admit-valid", "verify-wrong-signer"):
        page = base / f"{tag}-0.bin"
        changed = bytearray(page.read_bytes())
        changed[24] ^= 1
        rejected(page, changed, "number of proof verifications")
    page = base / "verify-valid-1.bin"
    changed = bytearray(page.read_bytes())
    changed[16 + signed.sites.SLOTS * 16] = 0
    rejected(page, changed, "not armed")
    damaged = base / "admit-tampered-0.bin"
    (root / "duplicate").hardlink_to(damaged)
    with pytest.raises(ValueError, match="linked evidence"):
        signed.campaign(root, mode)
    (root / "duplicate").unlink()
    damaged.unlink()
    with pytest.raises(ValueError, match="missing or changed file"):
        signed.campaign(root, mode)
