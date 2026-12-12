"""Tests for the Python Norito RPC fixture mirror policy."""

from __future__ import annotations

import base64
import hashlib
import json
from pathlib import Path

import pytest

import check_python_fixtures as MODULE
from norito_fixture_builders import canonical_frame
from norito_fixture_frame import (
    SIGNED_TRANSACTION_SCHEMA,
    TRANSACTION_PAYLOAD_SCHEMA,
    decode_canonical_norito_frame,
    iroha_hash_hex,
    signed_transaction_entrypoint_hash_hex,
)


def write(root: Path, relative: str, contents: str) -> None:
    path = root / relative
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(contents, encoding="utf-8")


def test_compare_only_manages_descriptors_and_rejects_redundant_blobs(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setattr(MODULE, "validate_canonical_frames", lambda _path: None)
    monkeypatch.setattr(MODULE, "validate_payload_descriptors", lambda _path: None)
    source = tmp_path / "source"
    target = tmp_path / "target"
    write(source, "transaction_payloads.json", "payloads")
    write(source, "transaction_fixtures.manifest.json", "manifest")
    write(source, "transfer_asset.norito", "canonical")
    write(target, "transaction_payloads.json", "payloads")
    write(target, "transaction_fixtures.manifest.json", "manifest")
    write(target, "unrelated.json", "{}")

    assert MODULE.compare(source, target) == ([], [], [])

    write(target, "nested/transfer_asset.norito", "redundant")
    assert MODULE.compare(source, target) == (
        [],
        [Path("nested/transfer_asset.norito")],
        [],
    )


def test_compare_reports_missing_and_content_drift(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(MODULE, "validate_canonical_frames", lambda _path: None)
    monkeypatch.setattr(MODULE, "validate_payload_descriptors", lambda _path: None)
    source = tmp_path / "source"
    target = tmp_path / "target"
    write(source, "transaction_payloads.json", "source")
    write(source, "transaction_fixtures.manifest.json", "source")
    write(target, "transaction_fixtures.manifest.json", "target")

    missing, extra, diffs = MODULE.compare(source, target)

    assert missing == [Path("transaction_payloads.json")]
    assert extra == []
    assert [
        (src.relative_to(source), dst.relative_to(target)) for src, dst in diffs
    ] == [
        (
            Path("transaction_fixtures.manifest.json"),
            Path("transaction_fixtures.manifest.json"),
        )
    ]


def test_compare_requires_both_canonical_descriptors(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    monkeypatch.setattr(MODULE, "validate_canonical_frames", lambda _path: None)
    monkeypatch.setattr(MODULE, "validate_payload_descriptors", lambda _path: None)
    source = tmp_path / "source"
    target = tmp_path / "target"
    write(source, "transaction_payloads.json", "payloads")
    target.mkdir()

    with pytest.raises(FileNotFoundError, match="missing canonical fixture"):
        MODULE.compare(source, target)


def test_invalid_source_is_reported_before_reading_mirror(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source, target = tmp_path / "source", tmp_path / "target"
    write(source, "transaction_payloads.json", "[")
    write(source, "transaction_fixtures.manifest.json", '{"fixtures":[]}')
    write(target, "transaction_payloads.json", "[]")
    read_bytes = Path.read_bytes

    def read_source_only(path: Path) -> bytes:
        if path.parent == target:
            raise PermissionError(path)
        return read_bytes(path)

    monkeypatch.setattr(Path, "read_bytes", read_source_only)
    with pytest.raises(ValueError, match="invalid JSON in .*transaction_payloads.json"):
        MODULE.compare(source, target)


def test_cli_reports_all_mirror_differences_in_order(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    source, target = tmp_path / "source", tmp_path / "target"
    manifest = "transaction_fixtures.manifest.json"
    write(source, "transaction_payloads.json", "[]")
    write(source, manifest, '{"fixtures":[]}')
    write(target, manifest, '{"fixtures":[]}\n')
    write(target, "extra.norito", "extra")

    assert MODULE.main(["--source", str(source), "--target", str(target)]) == 1
    assert capsys.readouterr().out.splitlines() == [
        "[error] missing files in target:",
        "    transaction_payloads.json",
        "[error] unexpected files in target:",
        "    extra.norito",
        "[error] content mismatches:",
        f"    {manifest} (source={source / manifest}, target={target / manifest})",
    ]


def _field(payload: bytes) -> bytes:
    assert len(payload) < 128
    return bytes((len(payload),)) + payload


def _payload_descriptor(
    *,
    executable: object | None = None,
    gas_limit: object = None,
) -> dict:
    common = {
        "authority": "authority",
        "creation_time_ms": 1,
        "network_id": "network",
        "nonce": None,
        "time_to_live_ms": 1000,
    }
    return {
        **common,
        "name": "fixture",
        "payload": {
            **common,
            "executable": (
                {"Instructions": []} if executable is None else executable
            ),
            "fee_payment": {
                "payer": "authority",
                "value": {"charge_limits": [], "gas_limit": gas_limit},
            },
            "metadata": {},
        },
        "payload_base64": "payload",
        "payload_hash": "payload-hash",
        "signed_base64": "signed",
        "signed_hash": "signed-hash",
    }


def _write_payload_descriptor(path: Path, entries: list[dict]) -> Path:
    path.write_text(json.dumps(entries), encoding="utf-8")
    return path


def test_payload_descriptor_accepts_exact_ordinary_authority_shape(
    tmp_path: Path,
) -> None:
    path = _write_payload_descriptor(
        tmp_path / "transaction_payloads.json", [_payload_descriptor()]
    )
    MODULE.validate_payload_descriptors(path)

    executable = {"Ivm": "AA=="}
    path = _write_payload_descriptor(
        path, [_payload_descriptor(executable=executable, gas_limit=(1 << 64) - 1)]
    )
    MODULE.validate_payload_descriptors(path)


def test_payload_descriptor_rejects_duplicate_and_unknown_fields(
    tmp_path: Path,
) -> None:
    path = tmp_path / "duplicate.json"
    path.write_text('[{"name":"first","name":"second"}]', encoding="utf-8")
    with pytest.raises(ValueError, match="duplicate JSON object key 'name'"):
        MODULE.validate_payload_descriptors(path)

    descriptor = _payload_descriptor()
    descriptor["payload"]["legacy"] = True
    path = _write_payload_descriptor(path, [descriptor])
    with pytest.raises(ValueError, match=r"unexpected=\['legacy'\]"):
        MODULE.validate_payload_descriptors(path)


@pytest.mark.parametrize(
    "admission_intent",
    [
        {"intent": "ordinary", "value": None},
        None,
        {},
        {"intent": "ordinary"},
        {"intent": "ordinary", "value": None, "legacy": True},
        {"intent": "queue_plan_synced", "value": None},
        {"intent": "Ordinary", "value": None},
        {"intent": "ordinary", "value": 0},
    ],
)
def test_payload_descriptor_rejects_retired_admission_intent(
    tmp_path: Path, admission_intent: object
) -> None:
    descriptor = _payload_descriptor()
    descriptor["payload"]["admission_intent"] = admission_intent
    path = _write_payload_descriptor(
        tmp_path / "transaction_payloads.json", [descriptor],
    )
    with pytest.raises(ValueError, match="admission_intent"):
        MODULE.validate_payload_descriptors(path)


@pytest.mark.parametrize("gas_limit", [False, 0, -1, 2**64, 1.5, "1"])
def test_payload_descriptor_rejects_noncanonical_gas_limit(
    tmp_path: Path, gas_limit: object
) -> None:
    path = _write_payload_descriptor(
        tmp_path / "transaction_payloads.json",
        [_payload_descriptor(gas_limit=gas_limit)],
    )
    with pytest.raises(ValueError, match="gas_limit"):
        MODULE.validate_payload_descriptors(path)


def test_payload_descriptor_requires_explicit_gas_limit_and_authority_shape(
    tmp_path: Path,
) -> None:
    descriptor = _payload_descriptor()
    descriptor["payload"]["fee_payment"]["value"].pop("gas_limit")
    path = _write_payload_descriptor(
        tmp_path / "transaction_payloads.json", [descriptor]
    )
    with pytest.raises(ValueError, match="gas_limit"):
        MODULE.validate_payload_descriptors(path)

    descriptor = _payload_descriptor()
    descriptor["payload"]["fee_payment"]["payer"] = "sponsor"
    path = _write_payload_descriptor(path, [descriptor])
    with pytest.raises(ValueError, match="payer"):
        MODULE.validate_payload_descriptors(path)


@pytest.mark.parametrize(
    "executable",
    [
        {"Ivm": "AA=="},
        {"ContractCall": {}},
        {"Batch": [{"ContractCall": {}}]},
    ],
)
def test_payload_descriptor_requires_gas_for_executable_code(
    tmp_path: Path, executable: object
) -> None:
    path = _write_payload_descriptor(
        tmp_path / "transaction_payloads.json",
        [_payload_descriptor(executable=executable)],
    )
    with pytest.raises(ValueError, match="gas_limit"):
        MODULE.validate_payload_descriptors(path)


def test_manifest_frame_guard_hashes_the_complete_frame_and_rejects_bare(
    tmp_path: Path,
) -> None:
    payload_bare = b"payload"
    payload_frame = canonical_frame(payload_bare, TRANSACTION_PAYLOAD_SCHEMA)
    signed_bare = _field(b"signature") + _field(payload_bare) + _field(b"")
    signed_frame = canonical_frame(signed_bare, SIGNED_TRANSACTION_SCHEMA)
    digest = bytearray(hashlib.blake2b(payload_frame, digest_size=32).digest())
    digest[-1] |= 1
    entry = {
        "name": "fixture",
        "payload_base64": base64.b64encode(payload_frame).decode("ascii"),
        "signed_base64": base64.b64encode(signed_frame).decode("ascii"),
        "payload_hash": digest.hex(),
        "signed_hash": signed_transaction_entrypoint_hash_hex(signed_bare),
    }
    manifest = tmp_path / "manifest.json"
    manifest.write_text(json.dumps({"fixtures": [entry]}), encoding="utf-8")
    MODULE.validate_canonical_frames(manifest)

    entry["payload_base64"] = base64.b64encode(b"payload").decode("ascii")
    manifest.write_text(json.dumps({"fixtures": [entry]}), encoding="utf-8")
    with pytest.raises(ValueError, match="mandatory Norito header"):
        MODULE.validate_canonical_frames(manifest)


def test_typed_frame_guard_rejects_inserted_or_removed_payload_bytes() -> None:
    frame = canonical_frame(b"payload", TRANSACTION_PAYLOAD_SCHEMA)
    inserted = frame[:40] + b"\x00" + frame[40:]
    with pytest.raises(ValueError, match="exact canonical padding"):
        decode_canonical_norito_frame(
            inserted,
            "inserted padding",
            expected_schema=TRANSACTION_PAYLOAD_SCHEMA,
        )

    removed = frame[:40] + frame[41:]
    with pytest.raises(ValueError, match="exact canonical padding"):
        decode_canonical_norito_frame(
            removed,
            "removed payload byte",
            expected_schema=TRANSACTION_PAYLOAD_SCHEMA,
        )


def test_manifest_frame_guard_checks_signed_hash_and_embedded_payload(
    tmp_path: Path,
) -> None:
    payload_bare = b"payload"
    payload_frame = canonical_frame(payload_bare, TRANSACTION_PAYLOAD_SCHEMA)
    signed_bare = _field(b"signature") + _field(payload_bare) + _field(b"")
    signed_frame = canonical_frame(signed_bare, SIGNED_TRANSACTION_SCHEMA)
    entry = {
        "name": "fixture",
        "payload_base64": base64.b64encode(payload_frame).decode("ascii"),
        "signed_base64": base64.b64encode(signed_frame).decode("ascii"),
        "payload_hash": iroha_hash_hex(payload_frame),
        "signed_hash": signed_transaction_entrypoint_hash_hex(signed_bare),
    }
    manifest = tmp_path / "manifest.json"
    manifest.write_text(json.dumps({"fixtures": [entry]}), encoding="utf-8")
    MODULE.validate_canonical_frames(manifest)

    entry["signed_hash"] = "00" * 32
    manifest.write_text(json.dumps({"fixtures": [entry]}), encoding="utf-8")
    with pytest.raises(ValueError, match="compact External semantics"):
        MODULE.validate_canonical_frames(manifest)

    other_payload = b"other"
    other_signed = _field(b"signature") + _field(other_payload) + _field(b"")
    entry["signed_base64"] = base64.b64encode(
        canonical_frame(other_signed, SIGNED_TRANSACTION_SCHEMA)
    ).decode("ascii")
    entry["signed_hash"] = signed_transaction_entrypoint_hash_hex(other_signed)
    manifest.write_text(json.dumps({"fixtures": [entry]}), encoding="utf-8")
    with pytest.raises(ValueError, match="does not contain its payload"):
        MODULE.validate_canonical_frames(manifest)
