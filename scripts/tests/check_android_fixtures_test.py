"""Tests for scripts/check_android_fixtures.py."""

from __future__ import annotations

import base64
import importlib.util
import json
import struct
import sys
from typing import Optional
from pathlib import Path

import pytest

MODULE_PATH = Path(__file__).resolve().parents[1] / "check_android_fixtures.py"
SPEC = importlib.util.spec_from_file_location("check_android_fixtures", MODULE_PATH)
MODULE = importlib.util.module_from_spec(SPEC)
assert SPEC and SPEC.loader  # pragma: no cover - defensive
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)

TEST_NETWORK_ID = (
    "hash:32C903E5B3497E34C2B844EBFE8A39C19E6CF8F95D44C1FFB8BA9DCB42F91149#A2F0"
)
TEST_OTHER_NETWORK_ID = (
    "hash:82531CE8EAE8BFF6BEECA4698BFD13A3BC8BEC5F0EE0D23D428C97FC17AB0F3B#3E94"
)


def _field(value: bytes) -> bytes:
    return MODULE.compact_length(len(value)) + value


def _signed_transaction(payload: bytes, signature: bytes) -> bytes:
    return _field(signature) + _field(payload) + _field(b"\x00") + _field(b"witness")


def _crc64_xz(data: bytes) -> int:
    crc = 0xFFFF_FFFF_FFFF_FFFF
    for value in data:
        crc ^= value
        for _ in range(8):
            crc = (crc >> 1) ^ 0xC96C_5795_D787_0F42 if crc & 1 else crc >> 1
    return crc ^ 0xFFFF_FFFF_FFFF_FFFF


def _canonical_frame(payload: bytes, schema: bytes) -> bytes:
    return b"".join(
        (
            b"NRT0\x00\x00",
            schema,
            b"\x00",
            struct.pack("<Q", len(payload)),
            struct.pack("<Q", _crc64_xz(payload)),
            b"\x02",
            payload,
        )
    )


def _payload_frame(payload: bytes) -> bytes:
    return _canonical_frame(payload, MODULE.TRANSACTION_PAYLOAD_SCHEMA)


def _signed_frame(signed: bytes) -> bytes:
    return _canonical_frame(signed, MODULE.SIGNED_TRANSACTION_SCHEMA)


def _transaction_payload(
    suffix: bytes = b"", network_id: str = TEST_NETWORK_ID
) -> bytes:
    identity = bytes.fromhex(network_id[5:69])
    domain = (0).to_bytes(4, "little") + _field(identity)
    return _field(domain) + suffix


def _write_payloads(path: Path, entries: list[dict]) -> Path:
    enriched: list[dict] = []
    for original in entries:
        entry = dict(original)
        payload_base64 = entry.get("payload_base64")
        name = entry.get("name")
        if isinstance(payload_base64, str) and isinstance(name, str):
            payload_bare = base64.b64decode(payload_base64, validate=True)
            payload_bytes = _payload_frame(payload_bare)
            signed_bare = _signed_transaction(
                payload_bare, f"{name}-signed".encode()
            )
            signed_bytes = _signed_frame(signed_bare)
            entry["payload_base64"] = base64.b64encode(payload_bytes).decode()
            entry.setdefault("payload_hash", MODULE.iroha_hash(payload_bytes))
            entry.setdefault("signed_base64", base64.b64encode(signed_bytes).decode())
            entry.setdefault(
                "signed_hash",
                MODULE.signed_transaction_entrypoint_hash(signed_bare),
            )
        entry.setdefault(
            "payload",
            {
                "authority": entry.get("authority"),
                "network_id": entry.get("network_id"),
                "creation_time_ms": entry.get("creation_time_ms"),

                "executable": {"Instructions": []},
                "fee_payment": {
                    "payer": "authority",
                    "value": {"charge_limits": [], "gas_limit": None},
                },
                "metadata": {},
                "nonce": entry.get("nonce"),
                "time_to_live_ms": entry.get("time_to_live_ms"),
            },
        )
        enriched.append(entry)
    path.write_text(json.dumps(enriched, indent=2), encoding="utf-8")
    return path


def test_fee_payment_requires_explicit_gas_limit() -> None:
    with pytest.raises(ValueError, match="gas_limit"):
        MODULE.validate_fee_payment(
            {"payer": "authority", "value": {"charge_limits": []}},
            "fee payment",
        )


@pytest.mark.parametrize("gas_limit", [None, 1, MODULE.MAX_U64])
def test_fee_payment_accepts_explicit_nullable_u64_gas_limit(
    gas_limit: Optional[int],
) -> None:
    MODULE.validate_fee_payment(
        {
            "payer": "authority",
            "value": {"charge_limits": [], "gas_limit": gas_limit},
        },
        "fee payment",
    )


@pytest.mark.parametrize(
    "gas_limit", [False, 0, -1, MODULE.MAX_U64 + 1, 1.5, "1"]
)
def test_fee_payment_rejects_noncanonical_gas_limit(gas_limit: object) -> None:
    with pytest.raises(ValueError, match="gas_limit"):
        MODULE.validate_fee_payment(
            {
                "payer": "authority",
                "value": {"charge_limits": [], "gas_limit": gas_limit},
            },
            "fee payment",
        )


def test_fee_payment_requires_exact_authority_shape() -> None:
    with pytest.raises(ValueError, match="payer"):
        MODULE.validate_fee_payment(
            {
                "payer": "sponsor",
                "value": {"charge_limits": [], "gas_limit": None},
            },
            "fee payment",
        )
    with pytest.raises(ValueError, match="unexpected=.*program_id"):
        MODULE.validate_fee_payment(
            {
                "payer": "authority",
                "value": {
                    "charge_limits": [],
                    "gas_limit": None,
                    "program_id": "legacy",
                },
            },
            "fee payment",
        )


def _charge_limit(
    kind: object = "nexus",
    max_amount: object = "1",
    *,
    asset_definition_id: object = "asset",
    value: object = None,
) -> dict:
    return {
        "asset_definition_id": asset_definition_id,
        "kind": {"kind": kind, "value": value},
        "max_amount": max_amount,
    }


def _validate_charge_limits(limits: object) -> None:
    MODULE.validate_fee_payment(
        {
            "payer": "authority",
            "value": {"charge_limits": limits, "gas_limit": None},
        },
        "fee payment",
    )


def test_fee_payment_accepts_positive_canonical_quantity_limits_in_kind_order() -> None:
    _validate_charge_limits(
        [
            _charge_limit("nexus", "0." + "0" * 27 + "1"),
            _charge_limit(
                "pipeline_gas", MODULE.MAX_QUANTITY_MANTISSA_TEXT
            ),
        ]
    )


@pytest.mark.parametrize(
    "max_amount",
    [
        None,
        1,
        "",
        "0",
        "-1",
        "+1",
        "01",
        ".1",
        "1.",
        "1.0",
        "0.10",
        "1e1",
        "0." + "0" * 28 + "1",
        str(1 << 511),
    ],
)
def test_fee_payment_rejects_noncanonical_or_nonpositive_quantity_limits(
    max_amount: object,
) -> None:
    with pytest.raises(ValueError, match="max_amount"):
        _validate_charge_limits([_charge_limit(max_amount=max_amount)])


@pytest.mark.parametrize(
    "kind",
    [
        {},
        {"kind": "nexus"},
        {"kind": "nexus", "value": None, "legacy": True},
        {"kind": "Nexus", "value": None},
        {"kind": "unknown", "value": None},
        {"kind": {}, "value": None},
        {"kind": "nexus", "value": {}},
    ],
)
def test_fee_payment_rejects_noncanonical_charge_kind(kind: object) -> None:
    limit = _charge_limit()
    limit["kind"] = kind
    with pytest.raises(ValueError, match="kind"):
        _validate_charge_limits([limit])


def test_fee_payment_requires_distinct_canonically_ordered_charge_kinds() -> None:
    with pytest.raises(ValueError, match="duplicate kind"):
        _validate_charge_limits([_charge_limit("nexus"), _charge_limit("nexus")])
    with pytest.raises(ValueError, match="canonical fee-component order"):
        _validate_charge_limits(
            [_charge_limit("pipeline_gas"), _charge_limit("nexus")]
        )


def test_fee_payment_requires_exact_charge_limit_fields_and_nonempty_asset() -> None:
    limit = _charge_limit()
    limit["legacy"] = True
    with pytest.raises(ValueError, match="unexpected=.*legacy"):
        _validate_charge_limits([limit])

    limit = _charge_limit()
    limit.pop("max_amount")
    with pytest.raises(ValueError, match="missing=.*max_amount"):
        _validate_charge_limits([limit])

    for asset_definition_id in (None, "", "   "):
        with pytest.raises(ValueError, match="asset_definition_id"):
            _validate_charge_limits(
                [_charge_limit(asset_definition_id=asset_definition_id)]
            )


@pytest.mark.parametrize("field", ["admission_intent", "admissionIntent"])
@pytest.mark.parametrize("value", [None, {"intent": "ordinary", "value": None}, {"intent": "queue_plan_synced", "value": None}])
def test_payload_rejects_retired_admission_field(field: str, value: object) -> None:
    payload = dict.fromkeys(MODULE.PAYLOAD_FIELDS)
    payload[field] = value
    with pytest.raises(ValueError, match=field):
        MODULE.validate_payload_descriptor({"payload": payload}, "retired", Path("fixture.json"))


def _write_manifest(path: Path, fixtures: list[dict]) -> Path:
    path.write_text(json.dumps({"fixtures": fixtures}, indent=2), encoding="utf-8")
    return path


def _fixture_entry(
    name: str,
    encoded_file: str,
    payload: bytes,
    signed: bytes,
    creation_time_ms: int,
    network_id: str,
    authority: str,
    time_to_live_ms: int,
    nonce: Optional[int],
) -> dict:
    signed_bare = _signed_transaction(payload, signed)
    payload_frame = _payload_frame(payload)
    signed_frame = _signed_frame(signed_bare)
    payload_b64 = base64.b64encode(payload_frame).decode()
    signed_b64 = base64.b64encode(signed_frame).decode()
    return {
        "name": name,
        "encoded_file": encoded_file,
        "payload_base64": payload_b64,
        "payload_hash": MODULE.iroha_hash(payload_frame),  # type: ignore[attr-defined]
        "encoded_len": len(payload_frame),
        "signed_base64": signed_b64,
        "signed_hash": MODULE.signed_transaction_entrypoint_hash(signed_bare),  # type: ignore[attr-defined]
        "signed_len": len(signed_frame),
        "creation_time_ms": creation_time_ms,
        "network_id": network_id,
        "authority": authority,
        "time_to_live_ms": time_to_live_ms,
        "nonce": nonce,
    }


def _payload_entry(name: str = "alpha") -> dict:
    return {
        "name": name,
        "payload_base64": base64.b64encode(
            _transaction_payload(f"{name}-payload".encode())
        ).decode(),
        "network_id": TEST_NETWORK_ID,
        "authority": "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        "creation_time_ms": 1,
        "time_to_live_ms": 100_000,
        "nonce": None,
    }


def test_native_json_loader_rejects_duplicate_payload_and_manifest_keys(
    tmp_path: Path,
) -> None:
    payloads_path = tmp_path / "transaction_payloads.json"
    payloads_path.write_text(
        '[{"name":"first","na\\u006de":"second"}]', encoding="utf-8"
    )
    with pytest.raises(ValueError, match="duplicate JSON object key 'name'"):
        MODULE.load_payload_fixtures(payloads_path)

    manifest_path = tmp_path / "transaction_fixtures.manifest.json"
    manifest_path.write_text('{"fixtures":[],"fixtures":[]}', encoding="utf-8")
    with pytest.raises(ValueError, match="duplicate JSON object key 'fixtures'"):
        MODULE.load_manifest(manifest_path)


def test_payload_loader_requires_exact_top_level_and_payload_fields(
    tmp_path: Path,
) -> None:
    entry = _payload_entry()
    entry["unexpected"] = True
    path = _write_payloads(tmp_path / "extra-top-level.json", [entry])
    with pytest.raises(ValueError, match=r"unexpected=\['unexpected'\]"):
        MODULE.load_payload_fixtures(path)

    path = _write_payloads(
        tmp_path / "extra-payload.json", [_payload_entry("payload-extra")]
    )
    document = json.loads(path.read_text(encoding="utf-8"))
    document[0]["payload"]["unexpected"] = True
    path.write_text(json.dumps(document), encoding="utf-8")
    with pytest.raises(ValueError, match=r"unexpected=\['unexpected'\]"):
        MODULE.load_payload_fixtures(path)


@pytest.mark.parametrize("legacy_key", ("chain", "chainId", "chain_id"))
def test_fixture_schemas_reject_all_legacy_chain_fields(
    tmp_path: Path, legacy_key: str
) -> None:
    top_level = _payload_entry(f"legacy-top-level-{legacy_key}")
    top_level.pop("network_id")
    top_level[legacy_key] = "legacy"
    path = _write_payloads(
        tmp_path / f"legacy-top-level-{legacy_key}.json", [top_level]
    )
    with pytest.raises(
        ValueError,
        match=rf"missing=\['network_id'\], unexpected=\['{legacy_key}'\]",
    ):
        MODULE.load_payload_fixtures(path)

    nested_path = _write_payloads(
        tmp_path / f"legacy-payload-{legacy_key}.json",
        [_payload_entry(f"legacy-payload-{legacy_key}")],
    )
    document = json.loads(nested_path.read_text(encoding="utf-8"))
    document[0]["payload"][legacy_key] = document[0]["payload"].pop("network_id")
    nested_path.write_text(json.dumps(document), encoding="utf-8")
    with pytest.raises(
        ValueError,
        match=rf"missing=\['network_id'\], unexpected=\['{legacy_key}'\]",
    ):
        MODULE.load_payload_fixtures(nested_path)

    manifest_entry = _fixture_entry(
        f"legacy-manifest-{legacy_key}",
        f"legacy-manifest-{legacy_key}.norito",
        _transaction_payload(b"payload"),
        b"signed",
        1,
        TEST_NETWORK_ID,
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        100_000,
        None,
    )
    manifest_entry[legacy_key] = manifest_entry.pop("network_id")
    assert MODULE.compare(tmp_path, {"fixtures": [manifest_entry]}, {}) == [
        "manifest fixture has invalid fields: "
        f"missing=['network_id'], unexpected=['{legacy_key}']"
    ]


def test_network_id_validator_requires_exact_canonical_hash_identity() -> None:
    assert MODULE.validate_network_id(TEST_NETWORK_ID, "fixture") == TEST_NETWORK_ID

    unmarked_body = "00" * 32
    unmarked_checksum = MODULE._crc16_ccitt_false(  # type: ignore[attr-defined]
        f"hash:{unmarked_body}".encode("ascii")
    )
    unmarked = f"hash:{unmarked_body}#{unmarked_checksum:04X}"
    invalid = [
        "00000002",
        TEST_NETWORK_ID.lower(),
        f"{TEST_NETWORK_ID[:-4]}0000",
        unmarked,
        None,
    ]
    for value in invalid:
        with pytest.raises(ValueError, match="network_id"):
            MODULE.validate_network_id(value, "fixture")


def test_transaction_payload_network_id_requires_exact_network_domain() -> None:
    canonical = _transaction_payload(b"tail")
    assert MODULE.transaction_payload_network_id(canonical, "fixture") == bytes.fromhex(
        TEST_NETWORK_ID[5:69]
    )
    MODULE.require_transaction_network_id(canonical, TEST_NETWORK_ID, "fixture")

    with pytest.raises(ValueError, match="does not match"):
        MODULE.require_transaction_network_id(
            canonical,
            TEST_OTHER_NETWORK_ID,
            "fixture",
        )

    genesis = _field((1).to_bytes(4, "little"))
    with pytest.raises(ValueError, match="genesis-only"):
        MODULE.transaction_payload_network_id(genesis, "fixture")

    malformed = _field((0).to_bytes(4, "little") + _field(b"short"))
    with pytest.raises(ValueError, match="malformed transaction network_id"):
        MODULE.transaction_payload_network_id(malformed, "fixture")


def test_payload_loader_requires_one_executable_variant_and_accepts_direct_call(
    tmp_path: Path,
) -> None:
    direct_path = _write_payloads(
        tmp_path / "direct-call.json", [_payload_entry("direct_call")]
    )
    direct_document = json.loads(direct_path.read_text(encoding="utf-8"))
    direct_document[0]["payload"]["executable"] = {
        "ContractCall": {
            "contract_address": "irohac1example",
            "expected_code_hash": "hash:example",
            "entrypoint": "main",
            "arguments": [],
        }
    }
    direct_path.write_text(json.dumps(direct_document), encoding="utf-8")
    with pytest.raises(ValueError, match="gas_limit"):
        MODULE.load_payload_fixtures(direct_path)

    direct_document[0]["payload"]["fee_payment"]["value"]["gas_limit"] = 1
    direct_path.write_text(json.dumps(direct_document), encoding="utf-8")
    assert set(MODULE.load_payload_fixtures(direct_path)) == {"direct_call"}

    ambiguous_path = _write_payloads(
        tmp_path / "ambiguous.json", [_payload_entry("ambiguous")]
    )
    ambiguous_document = json.loads(ambiguous_path.read_text(encoding="utf-8"))
    ambiguous_document[0]["payload"]["executable"] = {
        "Instructions": [],
        "ContractCall": {},
    }
    ambiguous_path.write_text(json.dumps(ambiguous_document), encoding="utf-8")
    with pytest.raises(ValueError, match="exactly one executable variant"):
        MODULE.load_payload_fixtures(ambiguous_path)


@pytest.mark.parametrize(
    "executable",
    [
        {"Ivm": "AQ=="},
        {
            "Batch": [
                {
                    "ContractCall": {
                        "contract_address": "irohac1example",
                        "expected_code_hash": "hash:example",
                        "entrypoint": "main",
                        "arguments": None,
                    }
                }
            ]
        },
    ],
)
def test_payload_loader_requires_gas_for_executable_code(
    tmp_path: Path, executable: dict
) -> None:
    path = _write_payloads(
        tmp_path / "requires-gas.json", [_payload_entry("requires_gas")]
    )
    document = json.loads(path.read_text(encoding="utf-8"))
    document[0]["payload"]["executable"] = executable
    path.write_text(json.dumps(document), encoding="utf-8")

    with pytest.raises(ValueError, match="gas_limit"):
        MODULE.load_payload_fixtures(path)


def test_payload_loader_validates_exact_executable_variant_bodies() -> None:
    instruction = {
        "wire_name": "iroha.test",
        "payload_base64": "AQ==",
    }
    contract_call = {
        "contract_address": "irohac1example",
        "expected_code_hash": "hash:example",
        "entrypoint": "main",
        "arguments": [0, 255],
    }
    for executable in (
        {"Ivm": "AQ=="},
        {"Instructions": [instruction]},
        {"ContractCall": {**contract_call, "arguments": None}},
        {
            "Batch": [
                {"Instruction": instruction},
                {"ContractCall": contract_call},
            ]
        },
    ):
        MODULE.validate_executable(executable, "executable")

    invalid_executables = (
        ({"Ivm": 1}, r"Ivm must be a base64 string"),
        ({"Ivm": "YR=="}, r"non-canonical base64"),
        ({"Instructions": {}}, r"Instructions must be an array"),
        (
            {"Instructions": [{**instruction, "unexpected": True}]},
            r"unexpected=\['unexpected'\]",
        ),
        (
            {"Instructions": [{**instruction, "wire_name": ""}]},
            r"wire_name must be a non-empty string",
        ),
        (
            {"Instructions": [{**instruction, "payload_base64": ""}]},
            r"payload_base64 must encode non-empty bytes",
        ),
        (
            {"Instructions": [{**instruction, "payload_base64": "YR=="}]},
            r"non-canonical base64",
        ),
        (
            {"ContractCall": {**contract_call, "unexpected": True}},
            r"unexpected=\['unexpected'\]",
        ),
        (
            {
                "ContractCall": {
                    "contract_address": contract_call["contract_address"],
                    "entrypoint": contract_call["entrypoint"],
                    "arguments": None,
                }
            },
            r"missing=\['expected_code_hash'\]",
        ),
        (
            {"ContractCall": {**contract_call, "arguments": [256]}},
            r"arguments must be null or an array of bytes",
        ),
        ({"Batch": []}, r"Batch must contain at least one item"),
        ({"Batch": {}}, r"Batch must be an array"),
        (
            {
                "Batch": [
                    {
                        "Instruction": instruction,
                        "ContractCall": contract_call,
                    }
                ]
            },
            r"must contain exactly one variant",
        ),
        (
            {"Batch": [{"Instruction": {**instruction, "unexpected": True}}]},
            r"unexpected=\['unexpected'\]",
        ),
    )
    for executable, diagnostic in invalid_executables:
        with pytest.raises(ValueError, match=diagnostic):
            MODULE.validate_executable(executable, "executable")


def test_manifest_requires_exact_schema_and_canonical_encoded_file(
    tmp_path: Path,
) -> None:
    entry = _fixture_entry(
        "alpha",
        "alpha.norito",
        _transaction_payload(b"payload"),
        b"signed",
        1,
        TEST_NETWORK_ID,
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        100_000,
        None,
    )

    assert MODULE.compare(tmp_path, {"fixtures": [], "unexpected": True}, {}) == [
        "manifest has invalid fields: missing=[], unexpected=['unexpected']"
    ]
    errors = MODULE.compare(
        tmp_path, {"fixtures": [{**entry, "unexpected": True}]}, {}
    )
    assert errors == [
        "manifest fixture has invalid fields: missing=[], unexpected=['unexpected']"
    ]

    renamed = {**entry, "encoded_file": "renamed.norito"}
    errors = MODULE.compare(tmp_path, {"fixtures": [renamed]}, {})
    assert any("encoded_file must be exactly 'alpha.norito'" in error for error in errors)

    traversing = {
        **entry,
        "name": "../alpha",
        "encoded_file": "../alpha.norito",
    }
    errors = MODULE.compare(tmp_path, {"fixtures": [traversing]}, {})
    assert any("must not traverse directories" in error for error in errors)


@pytest.mark.parametrize(
    "encoded",
    [
        "YQ!!",
        "Y Q==",
        "YQ=",
        "YQ===",
        "YR==",
    ],
    ids=["invalid-char", "whitespace", "missing-padding", "excess-padding", "noncanonical-bits"],
)
def test_decode_base64_rejects_noncanonical_encodings(encoded: str) -> None:
    with pytest.raises(ValueError, match="(?:invalid|non-canonical) base64"):
        MODULE.decode_base64(encoded, "adversarial fixture")


@pytest.mark.parametrize("nonce", [None, 1, 0xFFFF_FFFF])
def test_transaction_nonce_validator_accepts_nonzero_u32_range(
    nonce: Optional[int],
) -> None:
    assert MODULE.is_valid_transaction_nonce(nonce)


@pytest.mark.parametrize("ttl", [1, 100_000, 0xFFFF_FFFF_FFFF_FFFF])
def test_transaction_ttl_validator_accepts_positive_integers(ttl: int) -> None:
    assert MODULE.is_valid_transaction_ttl(ttl)


@pytest.mark.parametrize("nonce", [-1, 0, 0x1_0000_0000, True])
def test_payload_loader_rejects_nonce_outside_nonzero_u32_range(
    tmp_path: Path,
    nonce: object,
) -> None:
    entry = {
        "name": "invalid-nonce",
        "payload_base64": base64.b64encode(_transaction_payload(b"payload")).decode(),
        "network_id": TEST_NETWORK_ID,
        "authority": "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        "creation_time_ms": 1,
        "time_to_live_ms": 100_000,
        "nonce": nonce,
    }
    path = _write_payloads(tmp_path / "transaction_payloads.json", [entry])

    with pytest.raises(ValueError, match="invalid nonce"):
        MODULE.load_payload_fixtures(path)


@pytest.mark.parametrize(
    "ttl",
    [None, 0, -1, True, False, 1.5, "100000"],
    ids=["null", "zero", "negative", "true", "false", "float", "string"],
)
def test_payload_loader_rejects_non_positive_integer_ttl(
    tmp_path: Path, ttl: object
) -> None:
    entry = {
        "name": "invalid-ttl",
        "payload_base64": base64.b64encode(_transaction_payload(b"payload")).decode(),
        "network_id": TEST_NETWORK_ID,
        "authority": "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        "creation_time_ms": 1,
        "time_to_live_ms": ttl,
        "nonce": None,
    }
    path = _write_payloads(tmp_path / "transaction_payloads.json", [entry])

    with pytest.raises(ValueError, match="invalid time_to_live_ms"):
        MODULE.load_payload_fixtures(path)


def test_payload_loader_rejects_missing_ttl(tmp_path: Path) -> None:
    entry = {
        "name": "missing-ttl",
        "payload_base64": base64.b64encode(_transaction_payload(b"payload")).decode(),
        "network_id": TEST_NETWORK_ID,
        "authority": "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        "creation_time_ms": 1,
        "nonce": None,
    }
    path = _write_payloads(tmp_path / "transaction_payloads.json", [entry])

    with pytest.raises(ValueError, match="missing time_to_live_ms field"):
        MODULE.load_payload_fixtures(path)


def test_payload_loader_rejects_retired_encoded_alias(tmp_path: Path) -> None:
    payload_base64 = base64.b64encode(_transaction_payload(b"payload")).decode()
    entry = {
        "name": "retired-alias",
        "payload_base64": payload_base64,
        "encoded": payload_base64,
        "network_id": TEST_NETWORK_ID,
        "authority": "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        "creation_time_ms": 1,
        "time_to_live_ms": 100_000,
        "nonce": None,
    }
    path = _write_payloads(tmp_path / "transaction_payloads.json", [entry])

    with pytest.raises(ValueError, match="retired encoded alias"):
        MODULE.load_payload_fixtures(path)


def test_payload_loader_rejects_duplicate_fixture_names(tmp_path: Path) -> None:
    entry = {
        "name": "duplicate",
        "payload_base64": base64.b64encode(_transaction_payload(b"payload")).decode(),
        "network_id": TEST_NETWORK_ID,
        "authority": "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        "creation_time_ms": 1,
        "time_to_live_ms": 100_000,
        "nonce": None,
    }
    path = _write_payloads(tmp_path / "transaction_payloads.json", [entry, entry])

    with pytest.raises(ValueError, match="duplicate fixture name 'duplicate'"):
        MODULE.load_payload_fixtures(path)


def test_payload_loader_rejects_renamed_cloned_payloads(tmp_path: Path) -> None:
    first = {
        "name": "first",
        "payload_base64": base64.b64encode(_transaction_payload(b"payload")).decode(),
        "network_id": TEST_NETWORK_ID,
        "authority": "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        "creation_time_ms": 1,
        "time_to_live_ms": 100_000,
        "nonce": None,
    }
    second = {**first, "name": "renamed-clone"}
    path = _write_payloads(tmp_path / "transaction_payloads.json", [first, second])

    with pytest.raises(ValueError, match="duplicate fixture payload bytes for 'renamed-clone'"):
        MODULE.load_payload_fixtures(path)


def test_manifest_checker_rejects_duplicate_names_and_files(tmp_path: Path) -> None:
    entry = _fixture_entry(
        "duplicate",
        "duplicate.norito",
        _transaction_payload(b"payload"),
        b"signed",
        1,
        TEST_NETWORK_ID,
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        100_000,
        None,
    )

    errors = MODULE.compare(tmp_path, {"fixtures": [entry, entry]}, {})

    assert "manifest contains duplicate fixture name: duplicate" in errors
    assert "manifest contains duplicate encoded_file: duplicate.norito" in errors


def test_manifest_checker_rejects_renamed_cloned_payloads(tmp_path: Path) -> None:
    first = _fixture_entry(
        "first",
        "first.norito",
        _transaction_payload(b"payload"),
        b"signed",
        1,
        TEST_NETWORK_ID,
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        100_000,
        None,
    )
    clone = {**first, "name": "renamed-clone", "encoded_file": "renamed-clone.norito"}

    errors = MODULE.compare(tmp_path, {"fixtures": [first, clone]}, {})

    assert f"manifest contains duplicate payload_hash: {first['payload_hash']}" in errors
    assert "manifest contains duplicate payload bytes: renamed-clone" in errors
    assert f"manifest contains duplicate signed_hash: {first['signed_hash']}" in errors
    assert "manifest contains duplicate signed bytes: renamed-clone" in errors


@pytest.mark.parametrize("nonce", [-1, 0, 0x1_0000_0000, True])
def test_manifest_checker_rejects_nonce_outside_nonzero_u32_range(
    tmp_path: Path,
    nonce: object,
) -> None:
    entry = _fixture_entry(
        "invalid-nonce",
        "invalid-nonce.norito",
        _transaction_payload(b"payload"),
        b"signed",
        1,
        TEST_NETWORK_ID,
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        100_000,
        nonce,  # type: ignore[arg-type]
    )

    errors = MODULE.compare(tmp_path, {"fixtures": [entry]}, {})

    assert any("manifest fixture has invalid nonce" in error for error in errors)


@pytest.mark.parametrize(
    "ttl",
    [None, 0, -1, True, False, 1.5, "100000"],
    ids=["null", "zero", "negative", "true", "false", "float", "string"],
)
def test_manifest_checker_rejects_non_positive_integer_ttl(
    tmp_path: Path, ttl: object
) -> None:
    entry = _fixture_entry(
        "invalid-ttl",
        "invalid-ttl.norito",
        _transaction_payload(b"payload"),
        b"signed",
        1,
        TEST_NETWORK_ID,
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        100_000,
        None,
    )
    entry["time_to_live_ms"] = ttl

    errors = MODULE.compare(tmp_path, {"fixtures": [entry]}, {})

    assert any(
        "manifest fixture has invalid time_to_live_ms" in error for error in errors
    )


def test_manifest_checker_rejects_missing_ttl(tmp_path: Path) -> None:
    entry = _fixture_entry(
        "missing-ttl",
        "missing-ttl.norito",
        _transaction_payload(b"payload"),
        b"signed",
        1,
        TEST_NETWORK_ID,
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        100_000,
        None,
    )
    entry.pop("time_to_live_ms")

    errors = MODULE.compare(tmp_path, {"fixtures": [entry]}, {})

    assert any("manifest fixture missing time_to_live_ms field" in error for error in errors)


def test_summary_includes_artifact_metadata(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"alpha-payload")
    signed_bytes = b"alpha-signed"
    (resources / "alpha.norito").write_bytes(_payload_frame(payload_bytes))

    creation_time_ms = 1_735_000_000_123
    network_id = TEST_NETWORK_ID
    authority = "soraQｺUS3ｷaaｶヰﾛRkﾃgyYﾚMQｱFQ3ｶﾚﾁbPKﾔﾁﾕuﾕ98FJFｾzｽﾍﾙr4jWNKヰHｦfAﾒvgDDU8SJ"
    time_to_live_ms = 5000
    nonce = 42
    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "alpha",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": creation_time_ms,
                "network_id": network_id,
                "authority": authority,
                "time_to_live_ms": time_to_live_ms,
                "nonce": nonce,
            }
        ],
    )
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [
            _fixture_entry(
                "alpha",
                "alpha.norito",
                payload_bytes,
                signed_bytes,
                creation_time_ms,
                network_id=network_id,
                authority=authority,
                time_to_live_ms=time_to_live_ms,
                nonce=nonce,
            )
        ],
    )
    summary_path = tmp_path / "summary.json"

    exit_code = MODULE.main(
        [
          "--resources",
          str(resources),
          "--fixtures",
          str(payloads_path),
          "--manifest",
          str(manifest_path),
          "--json-out",
          str(summary_path),
          "--quiet",
        ]
    )
    assert exit_code == 0

    summary = json.loads(summary_path.read_text(encoding="utf-8"))
    assert summary["result"]["status"] == "ok"
    artifacts = summary["artifacts"]
    assert artifacts["manifest"]["fixture_count"] == 1
    assert artifacts["manifest"]["sha256"] == MODULE.sha256_file(manifest_path)  # type: ignore[attr-defined]
    assert artifacts["payloads"]["entry_count"] == 1
    assert artifacts["payloads"]["sha256"] == MODULE.sha256_file(payloads_path)  # type: ignore[attr-defined]
    assert artifacts["encoded"]["file_count"] == 1
    assert artifacts["encoded"]["aggregate_sha256"] == MODULE.hash_encoded_directory(resources)  # type: ignore[attr-defined]


def test_signed_hash_uses_compact_external_entrypoint_domain() -> None:
    payload = b"x" * 128
    signed = _signed_transaction(payload, b"first-signature")
    differently_signed = _signed_transaction(payload, b"second-signature")
    expected_prefix = b"\x00\x00\x00\x00\x80\x01"
    assert MODULE.compact_length(len(payload)) == b"\x80\x01"  # type: ignore[attr-defined]
    assert MODULE.signed_transaction_entrypoint_hash(signed) == MODULE.iroha_hash(  # type: ignore[attr-defined]
        expected_prefix + payload
    )
    assert (
        MODULE.signed_transaction_entrypoint_hash(signed)
        == MODULE.signed_transaction_entrypoint_hash(differently_signed)
    )
    assert MODULE.signed_transaction_entrypoint_hash(signed) != MODULE.iroha_hash(signed)  # type: ignore[attr-defined]
    with pytest.raises(ValueError, match="trailing or legacy"):
        MODULE.signed_transaction_entrypoint_hash(signed + _field(b"\x00"))


def test_signed_envelope_must_embed_exact_declared_payload(tmp_path: Path) -> None:
    name = "payload-binding"
    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json", [_payload_entry(name)]
    )
    payload_document = json.loads(payloads_path.read_text(encoding="utf-8"))
    declared_frame = base64.b64decode(
        payload_document[0]["payload_base64"], validate=True
    )
    declared_payload = MODULE.decode_canonical_norito_frame(
        declared_frame,
        "declared payload",
        expected_schema=MODULE.TRANSACTION_PAYLOAD_SCHEMA,
    )
    alternate_payload = _transaction_payload(b"different-same-network-payload")
    assert alternate_payload != declared_payload
    alternate_signed = _signed_transaction(alternate_payload, b"replacement-signature")
    payload_document[0]["signed_base64"] = base64.b64encode(
        _signed_frame(alternate_signed)
    ).decode()
    payload_document[0]["signed_hash"] = MODULE.signed_transaction_entrypoint_hash(
        alternate_signed
    )
    payloads_path.write_text(json.dumps(payload_document), encoding="utf-8")

    with pytest.raises(ValueError, match="signed payload does not match payload_base64"):
        MODULE.load_payload_fixtures(payloads_path)

    manifest_entry = _fixture_entry(
        name,
        f"{name}.norito",
        declared_payload,
        b"declared-signature",
        1,
        TEST_NETWORK_ID,
        "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E",
        100_000,
        None,
    )
    manifest_entry["signed_base64"] = base64.b64encode(
        _signed_frame(alternate_signed)
    ).decode()
    manifest_entry["signed_hash"] = MODULE.signed_transaction_entrypoint_hash(
        alternate_signed
    )
    manifest_entry["signed_len"] = len(
        base64.b64decode(manifest_entry["signed_base64"], validate=True)
    )

    errors = MODULE.compare(tmp_path, {"fixtures": [manifest_entry]}, {})
    assert (
        f"manifest signed payload does not match payload_base64 for {name}" in errors
    )


def test_errors_propagate_into_summary(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"bravo")
    signed_bytes = b"bravo-signed"
    (resources / "bravo.norito").write_bytes(_payload_frame(payload_bytes))

    creation_time_ms = 1_735_000_000_222
    network_id = TEST_NETWORK_ID
    authority = "soraQﾌaHｲﾇｷﾀZQMｻDA6aﾔｸ7ｹｾBCBwL87ﾂﾋyﾙ8vDﾚAmrbXP4QﾙｻSｹｦﾗxﾅS56rVb7KCP25P"
    time_to_live_ms = 100_000
    nonce = None
    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "bravo",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": creation_time_ms,
                "network_id": network_id,
                "authority": authority,
                "time_to_live_ms": time_to_live_ms,
                "nonce": nonce,
            }
        ],
    )
    bad_manifest = _fixture_entry(
        "bravo",
        "bravo.norito",
        payload_bytes,
        signed_bytes,
        creation_time_ms,
        network_id=network_id,
        authority=authority,
        time_to_live_ms=time_to_live_ms,
        nonce=nonce,
    )
    bad_manifest["payload_hash"] = "deadbeef"
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [bad_manifest],
    )
    summary_path = tmp_path / "summary.json"

    exit_code = MODULE.main(
        [
          "--resources",
          str(resources),
          "--fixtures",
          str(payloads_path),
          "--manifest",
          str(manifest_path),
          "--json-out",
          str(summary_path),
          "--quiet",
        ]
    )
    assert exit_code == 1
    summary = json.loads(summary_path.read_text(encoding="utf-8"))
    assert summary["result"]["status"] == "error"
    assert summary["result"]["error_count"] >= 1
    assert summary["artifacts"]["manifest"]["fixture_count"] == 1


def test_creation_time_mismatch_triggers_error(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"charlie-payload")
    signed_bytes = b"charlie-signed"
    (resources / "charlie.norito").write_bytes(_payload_frame(payload_bytes))

    network_id = TEST_NETWORK_ID
    authority = "soraQｹPﾁEﾁGﾁojﾖEzｲnNﾚqYnR5ﾘ1ﾘWVｺ4ヰkｶｲﾙﾎﾁWdｷﾕaﾇﾂZHｿｿｵbﾎaspﾓヰhaﾑdGV6P6E"
    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "charlie",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": 1_735_000_000_333,
                "network_id": network_id,
                "authority": authority,
                "time_to_live_ms": 100_000,
                "nonce": None,
            }
        ],
    )
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [
            _fixture_entry(
                "charlie",
                "charlie.norito",
                payload_bytes,
                signed_bytes,
                creation_time_ms=1_735_000_000_999,
                network_id=network_id,
                authority=authority,
                time_to_live_ms=100_000,
                nonce=None,
            )
        ],
    )

    exit_code = MODULE.main(
        [
            "--resources",
            str(resources),
            "--fixtures",
            str(payloads_path),
            "--manifest",
            str(manifest_path),
            "--quiet",
        ]
    )
    assert exit_code == 1


def test_network_id_mismatch_triggers_error(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"delta-payload")
    signed_bytes = b"delta-signed"
    (resources / "delta.norito").write_bytes(_payload_frame(payload_bytes))

    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "delta",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": 1_735_000_000_444,
                "network_id": TEST_NETWORK_ID,
                "authority": "soraQｹCﾓLKVgﾈMﾀgeﾉｽPｽzJR5wdsｿﾂﾐｼﾊｹﾑWﾙouﾀﾚWｶij9ﾄUm5ｾcTUSGVｴﾛburvENA316",
                "time_to_live_ms": 100_000,
                "nonce": None,
            }
        ],
    )
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [
            _fixture_entry(
                "delta",
                "delta.norito",
                payload_bytes,
                signed_bytes,
                creation_time_ms=1_735_000_000_444,
                network_id=TEST_OTHER_NETWORK_ID,
                authority="soraQｹCﾓLKVgﾈMﾀgeﾉｽPｽzJR5wdsｿﾂﾐｼﾊｹﾑWﾙouﾀﾚWｶij9ﾄUm5ｾcTUSGVｴﾛburvENA316",
                time_to_live_ms=100_000,
                nonce=None,
            )
        ],
    )

    exit_code = MODULE.main(
        [
            "--resources",
            str(resources),
            "--fixtures",
            str(payloads_path),
            "--manifest",
            str(manifest_path),
            "--quiet",
        ]
    )
    assert exit_code == 1


def test_authority_mismatch_triggers_error(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"golf-payload")
    signed_bytes = b"golf-signed"
    (resources / "golf.norito").write_bytes(_payload_frame(payload_bytes))

    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "golf",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": 1_735_000_000_777,
                "network_id": TEST_NETWORK_ID,
                "authority": "soraQｹﾔｹﾕｱｲﾙS1ﾂｶﾆﾁﾆｳrSX7ｾｿﾖAmSjﾉﾇDCﾇﾁﾉﾃｺyvﾋmﾕﾙ5TyﾘRBﾜﾎﾁﾁkt46RUEUMVMBD",
                "time_to_live_ms": 100_000,
                "nonce": None,
            }
        ],
    )
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [
            _fixture_entry(
                "golf",
                "golf.norito",
                payload_bytes,
                signed_bytes,
                creation_time_ms=1_735_000_000_777,
                network_id=TEST_NETWORK_ID,
                authority="soraQﾌemcAsbﾑﾙﾀXAﾆﾍTﾈs29JxﾖtJﾗｷgt4CRiﾒｦDﾈﾎ7gﾃyoﾛ9ｿZGbｵdﾏｶｺjﾙﾗCwX32QNS",
                time_to_live_ms=100_000,
                nonce=None,
            )
        ],
    )

    exit_code = MODULE.main(
        [
            "--resources",
            str(resources),
            "--fixtures",
            str(payloads_path),
            "--manifest",
            str(manifest_path),
            "--quiet",
        ]
    )
    assert exit_code == 1


def test_time_to_live_mismatch_triggers_error(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"hotel-payload")
    signed_bytes = b"hotel-signed"
    (resources / "hotel.norito").write_bytes(_payload_frame(payload_bytes))

    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "hotel",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": 1_735_000_000_888,
                "network_id": TEST_NETWORK_ID,
                "authority": "soraQﾌemcAsbﾑﾙﾀXAﾆﾍTﾈs29JxﾖtJﾗｷgt4CRiﾒｦDﾈﾎ7gﾃyoﾛ9ｿZGbｵdﾏｶｺjﾙﾗCwX32QNS",
                "time_to_live_ms": 5000,
                "nonce": 7,
            }
        ],
    )
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [
            _fixture_entry(
                "hotel",
                "hotel.norito",
                payload_bytes,
                signed_bytes,
                creation_time_ms=1_735_000_000_888,
                network_id=TEST_NETWORK_ID,
                authority="soraQﾌemcAsbﾑﾙﾀXAﾆﾍTﾈs29JxﾖtJﾗｷgt4CRiﾒｦDﾈﾎ7gﾃyoﾛ9ｿZGbｵdﾏｶｺjﾙﾗCwX32QNS",
                time_to_live_ms=6000,
                nonce=7,
            )
        ],
    )

    exit_code = MODULE.main(
        [
            "--resources",
            str(resources),
            "--fixtures",
            str(payloads_path),
            "--manifest",
            str(manifest_path),
            "--quiet",
        ]
    )
    assert exit_code == 1


def test_nonce_mismatch_triggers_error(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"india-payload")
    signed_bytes = b"india-signed"
    (resources / "india.norito").write_bytes(_payload_frame(payload_bytes))

    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "india",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": 1_735_000_000_999,
                "network_id": TEST_NETWORK_ID,
                "authority": "soraQﾌﾔfowﾐﾘｼﾈsLehﾓﾜﾎﾘciｴEﾀU2EﾎｱﾙPXwﾙ8HxｴﾍｹRyPGﾖeBtb3RﾉHﾁUﾂﾀXuE3PKN5E",
                "time_to_live_ms": 100_000,
                "nonce": 9,
            }
        ],
    )
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [
            _fixture_entry(
                "india",
                "india.norito",
                payload_bytes,
                signed_bytes,
                creation_time_ms=1_735_000_000_999,
                network_id=TEST_NETWORK_ID,
                authority="soraQﾌﾔfowﾐﾘｼﾈsLehﾓﾜﾎﾘciｴEﾀU2EﾎｱﾙPXwﾙ8HxｴﾍｹRyPGﾖeBtb3RﾉHﾁUﾂﾀXuE3PKN5E",
                time_to_live_ms=100_000,
                nonce=11,
            )
        ],
    )

    exit_code = MODULE.main(
        [
            "--resources",
            str(resources),
            "--fixtures",
            str(payloads_path),
            "--manifest",
            str(manifest_path),
            "--quiet",
        ]
    )
    assert exit_code == 1


def test_missing_nonce_field_fails(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"echo-payload")
    signed_bytes = b"echo-signed"
    (resources / "echo.norito").write_bytes(_payload_frame(payload_bytes))

    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "echo",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": 1_735_000_000_555,
                "network_id": TEST_NETWORK_ID,
                "authority": "soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8",
                "time_to_live_ms": 100_000,
            }
        ],
    )
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [
            _fixture_entry(
                "echo",
                "echo.norito",
                payload_bytes,
                signed_bytes,
                creation_time_ms=1_735_000_000_555,
                network_id=TEST_NETWORK_ID,
                authority="soraQﾌbﾏUｴﾙNﾆcNｶ3a4ヱ7ｺuｳMpRﾃBﾑﾈｼｻGxｵﾄEG9pXi7ﾂﾓｱｸUUﾙJﾛKyFﾛヰjWKNﾋ8N74X8",
                time_to_live_ms=100_000,
                nonce=None,
            )
        ],
    )

    exit_code = MODULE.main(
        [
            "--resources",
            str(resources),
            "--fixtures",
            str(payloads_path),
            "--manifest",
            str(manifest_path),
            "--quiet",
        ]
    )
    assert exit_code == 1


def test_missing_time_to_live_field_fails(tmp_path: Path) -> None:
    resources = tmp_path / "resources"
    resources.mkdir()

    payload_bytes = _transaction_payload(b"foxtrot-payload")
    signed_bytes = b"foxtrot-signed"
    (resources / "foxtrot.norito").write_bytes(_payload_frame(payload_bytes))

    payloads_path = _write_payloads(
        tmp_path / "transaction_payloads.json",
        [
            {
                "name": "foxtrot",
                "payload_base64": base64.b64encode(payload_bytes).decode(),
                "creation_time_ms": 1_735_000_000_666,
                "network_id": TEST_NETWORK_ID,
                "authority": "soraQｺ6cﾌn8ﾋjagKｼヱﾄｸEﾒﾍCaｳ4ﾕiX9dﾆhiﾗcﾏn4CxKcnP7ﾋ8ﾚｻ9ｵtｿﾅｸYﾏtK1ｼEDA664",
                "nonce": None,
            }
        ],
    )
    manifest_path = _write_manifest(
        tmp_path / "transaction_fixtures.manifest.json",
        [
            _fixture_entry(
                "foxtrot",
                "foxtrot.norito",
                payload_bytes,
                signed_bytes,
                creation_time_ms=1_735_000_000_666,
                network_id=TEST_NETWORK_ID,
                authority="soraQｺ6cﾌn8ﾋjagKｼヱﾄｸEﾒﾍCaｳ4ﾕiX9dﾆhiﾗcﾏn4CxKcnP7ﾋ8ﾚｻ9ｵtｿﾅｸYﾏtK1ｼEDA664",
                time_to_live_ms=100_000,
                nonce=None,
            )
        ],
    )

    exit_code = MODULE.main(
        [
            "--resources",
            str(resources),
            "--fixtures",
            str(payloads_path),
            "--manifest",
            str(manifest_path),
            "--quiet",
        ]
    )
    assert exit_code == 1
