"""Offline registration schedule, instrumentation and raw counter replay tests."""

import json
from pathlib import Path
import struct
import subprocess
from types import SimpleNamespace

import pytest

import parliament_ballot_registration_sites as reg
from parliament_ballot_resource_contract_test import observation
from parliament_ballot_site_counts_test import ACCEL, VERIFY, image


@pytest.fixture(scope="module")
def plans():
    return list(reg.plans(reg.timing.ROOT))


def test_public_registration_schedule_reaches_the_exact_failure_prefix(plans):
    assert [case["case"] for case, _ in plans] == list(reg.CASES)
    assert [w["keccak_f1600"] for _, w in plans] == [9104, 9104, 628, 628, 0, 0, 0]
    assert [w["proof_verifications"] for _, w in plans] == [1, 1, 0, 0, 0, 0, 0]
    assert plans[0][1] == plans[1][1]
    assert plans[0][1]["field_word_products"] == 9339849
    assert plans[0][1]["scalar_word_products"] == 8250072
    assert plans[0][1]["aes256_keys"] == 18879
    assert plans[0][1]["aes256_blocks"] == 1871010
    assert plans[0][1]["soft_aes256_encrypt"] == 477303
    with pytest.raises(ValueError, match="unknown proof role"):
        reg.sites.proof_cipher_work(b"", "other")


def test_standalone_verifiers_are_distinct_and_do_not_widen_vote_inventory():
    prefix = "iroha_zkp_vole::proof::verify::<iroha_zkp_vole::field::Gf256, iroha_parliament_ballot_proof::"
    registration = prefix + "registration::RegistrationRelation>"
    vote = prefix + "vote::VoteRelation>"
    kernels = {key: body for key, body in ACCEL.items() if key != VERIFY}
    both = image({**kernels, registration: ["ret"], vote: ["ret"]})
    signed = image({**kernels, registration: ["ret"]})
    with pytest.raises(ValueError, match="correct proof role"):
        reg.sites.inventory(signed, "accel")
    with pytest.raises(ValueError, match="correct proof role"):
        reg.sites.inventory(image(), "accel", signed_registration=True)
    with pytest.raises(ValueError, match="ambiguous"):
        reg.sites.inventory(signed, "accel", signed_registration=True, registration_worker=True)
    typed = reg.sites.inventory(signed, "accel", signed_registration=True)
    assert [s.units for s in typed if s.function == registration] == [{"proof_verifications": 1}]
    with pytest.raises(ValueError, match="one compiled verifier"):
        reg.sites.inventory(both, "accel")
    with pytest.raises(ValueError, match="distinct registration"):
        reg.sites.inventory(image(), "accel", registration_worker=True)
    table = reg.sites.inventory(both, "accel", registration_worker=True)
    roles = {site.function: site.units for site in table}
    assert roles[registration] == {"proof_verifications": 1}
    assert roles[vote] == {"unexpected_vote_verifications": 1}
    with pytest.raises(ValueError, match="unscheduled kernels"):
        reg.sites.compare("accel", roles[vote], dict(proof_verifications=0, keccak_f1600=0,
                          aes256_keys=0, aes256_blocks=0, field_word_products=0))


def test_identity_checks_executable_and_custody(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    folder = root / "timing"
    folder.mkdir()
    worker = folder / "release-accel-resource_contract"
    worker.write_bytes(b"fixture")
    (folder / "sources.json").write_text("{}")
    receipt = folder / "build.json"
    receipt.write_text(json.dumps({"binaries": {"accel": {"sha256": "expected"}}}))
    monkeypatch.setattr(reg.timing, "bound", lambda path: "source")
    monkeypatch.setattr(reg.timing, "matched_sources", lambda path: None)
    monkeypatch.setattr(reg.timing.ledger, "checked_counter", lambda *_: "counter")
    image = SimpleNamespace(sha256="expected")
    monkeypatch.setattr(reg.sites.worker_image.Image, "load", lambda path: image)
    monkeypatch.setattr(reg.sites, "inventory", lambda *args, **kwargs: [reg.sites.Site(8, "site", 0, {"aese": 1})])
    info, table = reg.identity(root, "accel")
    assert info["build_sha256"] == reg.timing.hash_file(receipt) and table[0].address == 8
    image.sha256 = "different"
    with pytest.raises(ValueError, match="image differs"):
        reg.identity(root, "accel")
    (folder / "other").hardlink_to(worker)
    with pytest.raises(ValueError, match="linked registration"):
        reg.identity(root, "accel")


def test_driver_serializes_build_and_both_modes_even_on_failure(tmp_path, monkeypatch):
    root = tmp_path.resolve()
    driver = reg.timing.driver
    library = root / driver.COUNTER
    library.write_bytes(b"test")
    monkeypatch.setattr(driver, "bound_inputs", lambda _: {})
    monkeypatch.setattr(driver.ledger, "checked_counter", lambda *_: reg.timing.hash_file(library))
    calls = []

    def run(log, command):
        calls.append((log.name, command))
        if log.name == "registration-build":
            (root / "timing").mkdir()
        elif log.name == "registration-accel":
            raise subprocess.CalledProcessError(1, command)

    monkeypatch.setattr(driver, "run", run)
    assert driver.registration(root) == 1
    assert [name for name, _ in calls] == ["registration-build", "registration-accel", "registration-portable",
                                             "signed-registration-accel", "signed-registration-portable"]
    assert all("scripts/parliament_ballot_signed_sites.py" in cmd for _, cmd in calls[-2:])
    assert calls[0][1][-2:] == ["--stage", "build"]
    calls.clear()
    assert driver.registration(root) == 1
    assert [cmd[-1] for _, cmd in calls] == ["accel", "portable"] * 2


def reseal(folder):
    """Simulate a modified archive with a recomputed outer file list."""
    manifest = folder / "SHA256SUMS"
    manifest.write_text("".join(f"{reg.timing.hash_file(p)}  {p.relative_to(folder)}\n"
                                for p in sorted(folder.rglob("*")) if p.is_file() and p != manifest))


@pytest.mark.parametrize("mode", ["accel", "portable"])
def test_real_collector_and_offline_replay_check_each_batch(tmp_path, monkeypatch, plans, mode):
    root = tmp_path.resolve()
    root.chmod(0o700)
    (root / mode).mkdir()
    (root / "timing").mkdir()
    worker = root / "timing" / f"release-{mode}-resource_contract"
    worker.write_bytes(b"test binary")
    counter = root / "site_counter.dylib"
    counter.write_bytes(b"test observer")
    units = ["proof_verifications", "keccak_f1600", "keccak_round_bcax", "keccak_round_rax1",
             "aese", "aesmc", "clmul64", "soft_aes256_key_schedule", "soft_aes256_encrypt", "scalar_clmul64"]
    table = [reg.sites.Site(4 * (i + 1), "site", 0, {unit: 1}) for i, unit in enumerate(units)]
    header = {"worker_sha256": reg.timing.hash_file(worker), "counter_sha256": reg.timing.hash_file(counter),
              "mode": mode}
    monkeypatch.setattr(reg, "identity", lambda *args: (header, table))
    monkeypatch.setattr(reg, "plans", lambda _: plans)
    monkeypatch.setattr(reg.timing.driver, "idle", lambda: None)
    calls = []

    def execute(command, *, cwd, env, capture_output):
        folder = Path(cwd)
        case, w = plans[reg.CASES.index(folder.name)]
        assert command == [str(worker), "candidate", "registration", str(folder / "record.bin"), *case["flags"]]
        assert set(env) == {"DYLD_INSERT_LIBRARIES", "SITE_COUNTER_FILE"} and capture_output
        control = Path(env["SITE_COUNTER_FILE"])
        calls.append(control)
        assert control.stat().st_mode & 0o777 == 0o600
        page = bytearray(control.read_bytes())
        slots = struct.unpack_from("<Q", page, 8)[0]
        struct.pack_into("<Q", page, 16 + reg.sites.SLOTS * 16, 1)
        perms, keys, blocks = (w[k] for k in ("keccak_f1600", "aes256_keys", "aes256_blocks"))
        hits = [w["proof_verifications"], perms, 600 * perms, 120 * perms]
        hits += ([14 * blocks + 13 * keys, 13 * blocks, w["field_word_products"], 0, 0, 0] if mode == "accel"
                 else [0, 0, 0, keys, w["soft_aes256_encrypt"], w["scalar_word_products"]])
        for i in range(slots):
            address = struct.unpack_from("<Q", page, 16 + 16 * i)[0]
            struct.pack_into("<Q", page, 24 + 16 * i, hits[address // 4 - 1])
        control.write_bytes(page)
        data = observation(case)
        data["accelerated"] = mode == "accel"
        if case["expected_exit"] == 2:
            data["verifier_stage"] = "reserve"
        elif case["expected_exit"] == 73:
            data.pop("verifier_stage")
        elif case["case"] in ("truncated_record", "impossible_proof_length"):
            data["verifier_stage"] = "codec"
        return subprocess.CompletedProcess(command, case["expected_exit"], reg.sites.canonical(data), b"")

    monkeypatch.setattr(reg.subprocess, "run", execute)
    assert reg.main(["--workers", str(root), "--mode", mode]) == 0
    with pytest.raises(FileExistsError):
        reg.campaign(root, mode, collect=True)
    actual = reg.campaign(root, mode)
    assert len(calls) == 2 * len(reg.CASES) and len(actual) == len(reg.CASES)
    assert actual["valid"]["keccak_f1600"] == 9104
    assert actual["valid"]["scalar_word_products"] == (8250072 if mode == "portable" else 0)
    folder = root / mode / "registration"
    target = folder / "valid/0.json"
    previous = target.read_bytes()
    for key, value in [("exit", False), ("stderr_hex", "00"), ("stdout_hex", "7b7d"), ("request", {})]:
        target.write_bytes(reg.sites.canonical({**json.loads(previous), key: value}))
        reseal(folder)
        with pytest.raises((ValueError, KeyError)):
            reg.campaign(root, mode)
    target.write_bytes(previous)
    page = calls[0]
    data = bytearray(page.read_bytes())
    data[24] ^= 1
    page.write_bytes(data)
    with pytest.raises(ValueError, match="missing or changed file"):
        reg.campaign(root, mode)
    reseal(folder)
    with pytest.raises(ValueError, match="number of proof verifications"):
        reg.campaign(root, mode)
    page.unlink()
    with pytest.raises(ValueError, match="missing or changed file"):
        reg.campaign(root, mode)
