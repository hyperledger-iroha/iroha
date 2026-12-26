"""SDK forwarding and bounds. The native chain tests exercise actual proof verification."""
import json
from types import SimpleNamespace

import pytest

import iroha_python as sdk
import iroha_python.crypto as crypto


POOL = dict(chain_discriminant=369, pool_id_hex="ab" * 32, asset_definition_id="asset", reserve_account="reserve")
ROWS = [dict(table="world.privacy_" + name, key_hex=f"0{i}") for i, name in
        enumerate(("commitments", "commitments", "root_heads", "roots"), 1)]


@pytest.fixture
def reader(monkeypatch):
    class Schema:
        pass

    args = dict(proof=b"original", schema=Schema(), checkpoint_hex="01", proof_frames_hex=["02", "03"],
                network_id_hex="11" * 32, height=3, admission_height=2, **POOL)
    result = dict(**POOL, network_id_hex=args["network_id_hex"], height=3, admission_height=2,
                  public_balance_scope="Global", epoch=1, leaf_count=0, root_hex="22" * 32,
                  bootstrap_digest_hex="33" * 32, schema_hash_hex="44" * 32, block_hash_hex="55" * 32)
    calls = []

    def verify(*values):
        calls.append(values)
        return json.dumps(result)

    monkeypatch.setattr(crypto, "StateProofSchemaV1", Schema)
    monkeypatch.setattr(crypto, "_crypto", SimpleNamespace(verify_orchard_bootstrap_rows_v1=verify))
    return args, calls, result


def test_exact_original_proof_schema_and_independent_inputs(reader):
    args, calls, result = reader
    assert sdk.verify_orchard_bootstrap_rows_v1(**args) == result
    assert calls == [(b"original", args["schema"], "01", ["02", "03"], "11" * 32, 3, 2,
                      369, "ab" * 32, "asset", "reserve")]


@pytest.mark.parametrize("key,value", [
    ("proof", b""), ("proof", bytearray(b"proof")), ("schema", None), ("height", True),
    ("height", 2**64), ("admission_height", 1), ("admission_height", False), ("admission_height", 4),
    ("proof_frames_hex", []), ("proof_frames_hex", ["01"] * 65), ("proof_frames_hex", ["0"]),
    ("proof_frames_hex", ["0A"]), ("checkpoint_hex", "00 01"), ("checkpoint_hex", 1),
    ("network_id_hex", "12" * 32), ("pool_id_hex", "00" * 32), ("pool_id_hex", "AB" * 32),
    ("chain_discriminant", True), ("chain_discriminant", 65536), ("reserve_account", ""),
    ("asset_definition_id", "x" * 513), ("reserve_account", "x" * 1025),
])
def test_bad_independent_selection_never_reaches_native(reader, key, value):
    args, calls, _ = reader
    with pytest.raises((ValueError, TypeError)):
        sdk.verify_orchard_bootstrap_rows_v1(**{**args, key: value})
    assert not calls


@pytest.mark.parametrize("key,value", [
    ("network_id_hex", "99" * 32), ("pool_id_hex", "cb" * 32), ("height", 4), ("admission_height", 3),
    ("reserve_account", "other"), ("epoch", True), ("leaf_count", False), ("public_balance_scope", "Local"),
    ("schema_hash_hex", None), ("root_hex", "00" * 32), ("bootstrap_digest_hex", "ff"),
    ("block_hash_hex", "AB" * 32), ("unverified", True),
])
def test_refuse_mismatched_native_result(reader, key, value):
    args, _, result = reader
    result[key] = value
    with pytest.raises((ValueError, TypeError)):
        sdk.verify_orchard_bootstrap_rows_v1(**args)


def test_exact_selector_order_and_request_shape(monkeypatch):
    calls = []
    response = dict(rows=ROWS)

    def request(*values):
        calls.append(values)
        return json.dumps(response)

    monkeypatch.setattr(crypto, "_crypto", SimpleNamespace(orchard_bootstrap_rows_request_v1=request))
    assert sdk.orchard_bootstrap_rows_v1(**POOL) == ROWS
    assert calls == [(369, "ab" * 32, "asset", "reserve")]
    for rows in (ROWS[:-1], ROWS[::-1], [ROWS[0], *ROWS[:1], *ROWS[2:]],
                 [dict(ROWS[0], key_hex=""), *ROWS[1:]], [*ROWS[:-1], dict(ROWS[-1], table="wrong")]):
        response["rows"] = rows
        with pytest.raises(ValueError):
            sdk.orchard_bootstrap_rows_v1(**POOL)
    response.update(rows=ROWS, other=True)
    with pytest.raises(ValueError):
        sdk.orchard_bootstrap_rows_v1(**POOL)
