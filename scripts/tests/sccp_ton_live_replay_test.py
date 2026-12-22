"""Input and rendering checks for original-certificate TON replay tooling.

Synthetic sequence edits here test the adapter's structure only. They are never
submitted to Acton or reported as native cryptographic qualification.
"""

from __future__ import annotations

import binascii
import copy
import dataclasses
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))

import sccp_ton_live_replay as replay  # noqa: E402


@pytest.fixture
def ordinary() -> dict:
    """Use public independent fixture bytes for decoder tests, not live claims."""
    vectors = json.loads((ROOT / "fixtures/sccp/finality_v1.json").read_text())
    row = next(row for row in vectors["certificates"] if row["label"] == "n4_lowest_q")
    keys = bytes.fromhex(row["evm"]["committee"][2:])
    committee = [keys[offset:offset + 48].hex() for offset in range(0, len(keys), 48)]
    return {
        "version": 1,
        "chain_id": "structural-test-only",
        "network_id": row["header_fields"]["network_id"],
        # Global instance for this synthetic scope. Its raw Blake2b digest ends in 00.
        "consensus_instance": "0x5a3baf2f085f10bc775a6e51de4e18260c12edb284e7f28a6ebc1b9190b22701",
        "signed_genesis_wire": [1],  # presence only; the adapter does not authenticate it
        "initial_generation": {
            **row["pin"], "keys": committee, "deadline_ms": row["pin"]["until_ms"],
            "cause": {"cause": "heartbeat", "detail": None},
            "start_timestamp_ms": row["pin"]["until_ms"] - 1_209_600_000, "validity_ms": 1_209_600_000, "end": None,
        },
        "certificate": {
            "height": row["header_fields"]["height"],
            "committee": committee,
            "qc": row["evm"]["qc"],
            "header": row["evm"]["header"],
            "aggregate_signature": row["aggregate_signature"]["compressed"],
        },
    }


@pytest.fixture
def heartbeat(ordinary: dict) -> dict:
    """Structurally valid but deliberately unsigned header edits for decoder tests."""
    first = replay.decode_bundle(ordinary).certificates[0].parsed
    beat = dataclasses.replace(first, height=first.height + 1, timestamp_ms=first.timestamp_ms + 3_600_000,
                               flags=3, next_committee_root=first.committee_root, validity_ms=1_209_600_000)
    successor = dataclasses.replace(first, height=first.height + 2, timestamp_ms=beat.timestamp_ms + 1_000,
                                    generation=first.generation + 1)
    result = copy.deepcopy(ordinary)
    base = result.pop("certificate")
    result["certificate_roles"] = list(replay.ROLES)
    result["certificates"] = [base, {**base, "height": beat.height, "header": beat.encode().hex()},
                              {**base, "height": successor.height, "header": successor.encode().hex()}]
    result["heartbeat"] = {"height": beat.height, "signed_block_wire": [1]}
    result["generations"] = [
        {**copy.deepcopy(result["initial_generation"]), "end": {
            "end_height": beat.height, "end_timestamp_ms": beat.timestamp_ms,
            "next_committee_root": beat.next_committee_root.hex(), "successor_validity_ms": beat.validity_ms,
        }},
        {"keys": base["committee"], "committee_root": beat.next_committee_root.hex(),
         "cause": {"cause": "heartbeat", "detail": None},
         "generation": successor.generation, "start_height": successor.height,
         "start_timestamp_ms": beat.timestamp_ms, "validity_ms": beat.validity_ms,
         "deadline_ms": beat.timestamp_ms + beat.validity_ms, "end": None},
    ]
    result["destination_latch"] = {
        "version": 1, "provenance": replay.LATCH_PROVENANCE, "rule": "V1",
        "certificate": {**base, "header": dataclasses.replace(first, timestamp_ms=first.timestamp_ms + 1).encode().hex()},
    }
    return result


@pytest.fixture
def key_change(heartbeat: dict) -> dict:
    """Unsigned structural 4→7 transition; never a native or Acton receipt."""
    result = copy.deepcopy(heartbeat)
    vectors = json.loads((ROOT / "fixtures/sccp/finality_v1.json").read_text())
    row = next(row for row in vectors["certificates"] if row["label"] == "n7_lowest_q")
    key_bytes = bytes.fromhex(row["evm"]["committee"][2:])
    keys = [key_bytes[offset:offset + 48].hex() for offset in range(0, len(key_bytes), 48)]
    decoded = replay.decode_bundle(heartbeat)
    root = replay.ton.committee_root(tuple(bytes.fromhex(key) for key in keys)).to_bytes(32, "big")
    boundary = dataclasses.replace(decoded.certificates[1].parsed, next_committee_root=root)
    successor = dataclasses.replace(decoded.certificates[2].parsed, committee_root=root)
    del result["destination_latch"]
    del result["heartbeat"]
    result["certificate_roles"] = list(replay.KEY_CHANGE_ROLES)
    result["certificates"][1]["header"] = boundary.encode().hex()
    preparing = replay.parse_qc_fixed(decoded.certificates[1].qc)
    successor_qc = dataclasses.replace(preparing, epoch=preparing.epoch + 1,
                                       epoch_context=bytes(byte ^ 1 for byte in preparing.epoch_context),
                                       signers=31)
    result["certificates"][2].update({"header": successor.encode().hex(), "committee": keys,
                                      "qc": successor_qc.encode().hex()})
    literal = "hash:" + decoded.network.hex().upper()
    length = 64
    result["transition"] = {
        "selection_height": boundary.height - length,
        "target_epoch": successor_qc.epoch,
        "preparation": {
            "version": 1,
            "network_id": f"{literal}#{binascii.crc_hqx(literal.encode('ascii'), 0xffff):04X}",
            "authority_generation": 1,
            "selection_height": boundary.height - length,
            "selection_epoch": preparing.epoch - 1,
            "target_epoch": successor_qc.epoch,
            "first_height": successor.height,
            "last_height": successor.height + length - 1,
            "eligibility": {"epoch_length_blocks": length, "max_validators": 7},
            "committee": [{"validator": "ea0130" + key.upper()} for key in keys],
        },
        "ordered_old_committee": result["initial_generation"]["keys"],
        "ordered_new_committee": keys,
        "boundary_height": boundary.height,
        "successor_height": successor.height,
        "original_boundary_wire": [1], "original_successor_wire": [1],
    }
    result["generations"][0]["end"]["next_committee_root"] = root.hex()
    result["generations"][1].update(keys=keys, committee_root=root.hex(), cause={"cause": "key_change", "detail": None})
    return result


@pytest.mark.parametrize("value", [[True], [256], [-1], [1.0], "0x0", "0xgg", "aa bb", None])
def test_bytes_reject_noncanonical_inputs(value: object) -> None:
    with pytest.raises(ValueError):
        replay.raw_bytes(value, 1, "test")


def test_original_bytes_remain_exact(ordinary: dict) -> None:
    bundle = replay.decode_bundle(ordinary)
    cert = bundle.certificates[0]
    assert cert.qc.hex() == ordinary["certificate"]["qc"][2:]
    assert cert.header.hex() == ordinary["certificate"]["header"][2:]
    assert cert.signature.hex() == ordinary["certificate"]["aggregate_signature"][2:]
    assert replay.raw_bytes([0, 255], 2, "test") == b"\x00\xff"
    with pytest.raises(ValueError, match="expected 3"):
        replay.raw_bytes("0x00ff", 3, "test")


@pytest.mark.parametrize("value", [True, 1.0, -1, 1 << 64, "1"])
def test_u64_rejects_aliases(value: object) -> None:
    with pytest.raises(ValueError, match="u64"):
        replay.uint(value, "test")


def test_decoder_requires_original_keys_and_exact_quorum(ordinary: dict) -> None:
    wrong_keys = copy.deepcopy(ordinary)
    wrong_keys["certificate"]["committee"] = wrong_keys["certificate"]["committee"][::-1]
    with pytest.raises(ValueError, match="retain original"):
        replay.decode_bundle(wrong_keys)
    for signers in (0b0011, 0b1111, 0b10101):
        bad = copy.deepcopy(ordinary)
        qc = bytes.fromhex(bad["certificate"]["qc"][2:])
        bad["certificate"]["qc"] = (qc[:112] + signers.to_bytes(4, "big")).hex()
        with pytest.raises(ValueError, match="exact quorum"):
            replay.decode_bundle(bad)


def test_decoder_rejects_foreign_scope_and_missing_genesis(ordinary: dict) -> None:
    foreign = copy.deepcopy(ordinary)
    foreign["network_id"] = bytes(32).hex()
    with pytest.raises(ValueError, match="network/active"):
        replay.decode_bundle(foreign)
    with pytest.raises(ValueError, match="consensus instance"):
        replay.decode_bundle({**ordinary, "chain_id": "another-chain"})
    with pytest.raises(ValueError, match="consensus instance"):
        replay.decode_bundle({**ordinary, "consensus_instance": ordinary["consensus_instance"][:-1] + "0"})
    ordinary["signed_genesis_wire"] = []
    with pytest.raises(ValueError, match="signed genesis required"):
        replay.decode_bundle(ordinary)


def test_decoder_rejects_ambiguous_sequences_and_version_alias(ordinary: dict) -> None:
    bad = copy.deepcopy(ordinary)
    bad["certificates"] = [bad["certificate"]]
    with pytest.raises(ValueError, match="ambiguous"):
        replay.decode_bundle(bad)
    ordinary["version"] = True
    with pytest.raises(ValueError, match="version"):
        replay.decode_bundle(ordinary)


@pytest.mark.parametrize("field", ["certificate_roles", "generations", "transition", "heartbeat", "idle", "destination_latch"])
def test_ordinary_checkpoint_cannot_discard_handoff_history(ordinary: dict, field: str) -> None:
    ordinary[field] = None
    with pytest.raises(ValueError, match="ambiguous"):
        replay.decode_bundle(ordinary)


@pytest.mark.parametrize("field", ["validity_ms", "start_timestamp_ms", "deadline_ms", "end", "cause"])
def test_ordinary_checkpoint_requires_original_open_pin(ordinary: dict, field: str) -> None:
    pin = ordinary["initial_generation"]
    if field in ("end", "cause"):
        del pin[field]
    else:
        pin[field] += 1
    with pytest.raises(ValueError):
        replay.decode_bundle(ordinary)


def test_named_heartbeat_sequence_and_generation_are_checked(heartbeat: dict) -> None:
    bundle = replay.decode_bundle(heartbeat)
    assert tuple(cert.role for cert in bundle.certificates) == replay.ROLES
    bad = copy.deepcopy(heartbeat)
    bad["certificate_roles"][1] = "rotation"
    with pytest.raises(ValueError, match="named"):
        replay.decode_bundle(bad)
    bad = copy.deepcopy(heartbeat)
    successor = bundle.certificates[2].parsed
    bad["certificates"][2]["header"] = dataclasses.replace(successor, generation=successor.generation - 1).encode().hex()
    with pytest.raises(ValueError, match="current original-key generation"):
        replay.decode_bundle(bad)


@pytest.mark.parametrize("source", ["heartbeat", "key_change"])
def test_original_handoff_requires_matching_history(request, source: str) -> None:
    original = request.getfixturevalue(source)
    for mutate in (
        lambda bundle: bundle.pop("generations"),
        lambda bundle: bundle.update(certificate_roles=dict.fromkeys(bundle["certificate_roles"])),
        lambda bundle: bundle["generations"].reverse(),
        lambda bundle: bundle["generations"][0].update(end=None),
        lambda bundle: bundle["generations"][0]["end"].update(end_height=1),
        lambda bundle: bundle["generations"][0]["end"].update(next_committee_root="00" * 32),
        lambda bundle: bundle["generations"][0].update(cause={"cause": "resync", "detail": None}),
        lambda bundle: bundle["generations"][1].update(cause={"cause": "resync", "detail": None}),
        lambda bundle: bundle["generations"][1].pop("cause"),
        lambda bundle: bundle["generations"][1].update(validity_ms=1),
        lambda bundle: bundle["generations"][1].update(end=bundle["generations"][0]["end"]),
    ):
        bad = copy.deepcopy(original)
        mutate(bad)
        with pytest.raises(ValueError):
            replay.decode_bundle(bad)


@pytest.mark.parametrize("source", ["heartbeat", "key_change"])
def test_handoff_rejects_rewritten_generation_times_and_mixed_roles(request, source: str) -> None:
    original = request.getfixturevalue(source)
    for mutate in (
        lambda bundle: bundle["generations"][0].update(start_timestamp_ms=1),
        lambda bundle: bundle.update(chain_id="another-chain"),
        lambda bundle: bundle["initial_generation"].update(end=bundle["generations"][0]["end"]),
        lambda bundle: bundle.update({"heartbeat" if source == "key_change" else "transition": {}}),
    ):
        bad = copy.deepcopy(original)
        mutate(bad)
        with pytest.raises(ValueError):
            replay.decode_bundle(bad)
    for field in ("validity_ms", "deadline_ms"):
        bad = copy.deepcopy(original)
        bad["initial_generation"][field] += 1
        bad["generations"][0][field] += 1
        with pytest.raises(ValueError, match="initial deadline"):
            replay.decode_bundle(bad)
    bad = copy.deepcopy(original)
    rotation, successor = replay.decode_bundle(original).certificates[1:]
    bad["certificates"][2]["header"] = dataclasses.replace(
        successor.parsed, timestamp_ms=rotation.parsed.timestamp_ms,
    ).encode().hex()
    with pytest.raises(ValueError, match="increasing"):
        replay.decode_bundle(bad)


def test_heartbeat_retains_its_original_block_and_predecessor(heartbeat: dict) -> None:
    for change in ({"height": 1}, {"signed_block_wire": []}):
        bad = copy.deepcopy(heartbeat)
        bad["heartbeat"].update(change)
        with pytest.raises(ValueError, match="heartbeat"):
            replay.decode_bundle(bad)
    normal = replay.decode_bundle(heartbeat).certificates[0].parsed
    for row in (heartbeat["certificates"][0], heartbeat["destination_latch"]["certificate"]):
        x = replay.parse_header(replay.raw_bytes(row["header"], 221, "X"))
        row.update(height=normal.height - 1, header=dataclasses.replace(x, height=normal.height - 1).encode().hex())
    with pytest.raises(ValueError, match="missing predecessor"):
        replay.decode_bundle(heartbeat)


def test_successor_must_be_first_height_and_deadline_live(heartbeat: dict) -> None:
    bad = copy.deepcopy(heartbeat)
    successor = replay.decode_bundle(bad).certificates[2].parsed
    bad["certificates"][2]["header"] = dataclasses.replace(successor, height=successor.height + 1).encode().hex()
    bad["certificates"][2]["height"] += 1
    with pytest.raises(ValueError, match="first height"):
        replay.decode_bundle(bad)
    bad = copy.deepcopy(heartbeat)
    bad["initial_generation"]["deadline_ms"] = 1
    with pytest.raises(ValueError, match="live at replay"):
        replay.decode_bundle(bad)


def test_render_forces_full_verification_before_acceptance(heartbeat: dict) -> None:
    bundle = replay.decode_bundle(heartbeat)
    rendered = replay.render_test(bundle, "a" * 64)
    assert rendered.index("SccpErrors.BadSignature") < rendered.index("val result0")
    assert "liveRefusal(env, cert0, SccpErrors.NothingToDo, null)" in rendered
    assert "liveRefusal(env, cert1, SccpErrors.CommitteeNotAccepted, null)" in rendered
    assert "liveRefusal(env, cert2, SccpErrors.NothingToDo, null)" in rendered
    assert "deployWithInit(storage, deployer, REPLAY_VALUE)" in rendered
    assert "secrets: []" in rendered
    assert rendered.count("profile: mainnetProfile()") == 2
    for forbidden in ("deployPinned(", "installPinned(", "setMinterStorage(", "seedCheckpoint(", "signCertificate("):
        assert forbidden not in rendered
    for cert in bundle.certificates:
        assert cert.signature.hex() in rendered
        assert cert.qc[:112].hex() in rendered
        assert cert.header[:109].hex() in rendered
    assert "minterStorage(env).toCell().hash()).toEqual(before)" in rendered
    assert rendered.count("eventRotated(") == 1


def test_key_change_checks_new_keys_quorum_and_retained_generations(key_change: dict) -> None:
    decoded = replay.decode_bundle(key_change)
    assert tuple(len(cert.committee) for cert in decoded.certificates) == (4, 4, 7)
    assert decoded.certificates[1].next_keys == decoded.certificates[2].committee
    assert not decoded.certificates[0].next_keys and not decoded.certificates[2].next_keys
    for signers in (7, 15, 63, 0x8F):
        bad = copy.deepcopy(key_change)
        bad["certificates"][2]["qc"] = (decoded.certificates[2].qc[:112] + signers.to_bytes(4, "big")).hex()
        with pytest.raises(ValueError, match="exact quorum"):
            replay.decode_bundle(bad)
    bad = copy.deepcopy(key_change)
    bad["generations"][1]["deadline_ms"] += 1
    with pytest.raises(ValueError, match="start/deadline"):
        replay.decode_bundle(bad)


@pytest.mark.parametrize("field", [
    "version", "network_id", "authority_generation", "selection_height", "selection_epoch",
    "target_epoch", "first_height", "last_height", "eligibility", "committee",
])
def test_key_change_requires_original_preparation(key_change: dict, field: str) -> None:
    frozen = key_change["transition"]["preparation"]
    del frozen[field]
    with pytest.raises(ValueError):
        replay.decode_bundle(key_change)


@pytest.mark.parametrize("index", [0, 1, 2])
def test_key_change_rejects_displaced_epoch(key_change: dict, index: int) -> None:
    row = key_change["certificates"][index]
    qc = replay.parse_qc_fixed(replay.raw_bytes(row["qc"], 116, "QC"))
    row["qc"] = dataclasses.replace(qc, epoch=qc.epoch + 1).encode().hex()
    with pytest.raises(ValueError, match="checkpoint epochs"):
        replay.decode_bundle(key_change)


@pytest.mark.parametrize("index,donor", [(0, 2), (1, 2), (2, 1)])
def test_key_change_rejects_displaced_epoch_context(key_change: dict, index: int, donor: int) -> None:
    rows = key_change["certificates"]
    qc = replay.parse_qc_fixed(replay.raw_bytes(rows[index]["qc"], 116, "QC"))
    other = replay.parse_qc_fixed(replay.raw_bytes(rows[donor]["qc"], 116, "QC"))
    assert qc.epoch_context != other.epoch_context
    rows[index]["qc"] = dataclasses.replace(qc, epoch_context=other.epoch_context).encode().hex()
    with pytest.raises(ValueError, match="epoch context"):
        replay.decode_bundle(key_change)


@pytest.mark.parametrize("limit", [None, True, 4, 8, 34])
def test_key_change_rejects_invalid_frozen_ceiling(key_change: dict, limit: int | None) -> None:
    policy = key_change["transition"]["preparation"]["eligibility"]
    if limit is None:
        del policy["max_validators"]
    else:
        policy["max_validators"] = limit
    with pytest.raises(ValueError, match="validator ceiling"):
        replay.decode_bundle(key_change)


@pytest.mark.parametrize("limit", [7, 10, 31])
def test_key_change_allows_a_larger_valid_ceiling(key_change: dict, limit: int) -> None:
    key_change["transition"]["preparation"]["eligibility"]["max_validators"] = limit
    assert len(replay.decode_bundle(key_change).certificates[2].committee) == 7


def test_key_change_rejects_reroll_and_incomplete_preparation(key_change: dict) -> None:
    transition = key_change["transition"]
    frozen = transition["preparation"]
    frozen["committee"].reverse()
    with pytest.raises(ValueError, match="ordered successor"):
        replay.decode_bundle(key_change)
    frozen["committee"].reverse()
    transition["selection_height"] += 1
    with pytest.raises(ValueError, match="selection height mismatch"):
        replay.decode_bundle(key_change)
    frozen["selection_height"] += 1
    with pytest.raises(ValueError, match="height interval"):
        replay.decode_bundle(key_change)
    frozen["target_epoch"] -= 1
    transition["target_epoch"] -= 1
    with pytest.raises(ValueError, match=r"E\+2"):
        replay.decode_bundle(key_change)


def test_key_change_cannot_replace_boundary_signers_or_successor_root(key_change: dict) -> None:
    with pytest.raises(ValueError, match="ambiguous"):
        replay.decode_bundle({**key_change, "idle": {}})
    bad = copy.deepcopy(key_change)
    bad["certificates"][1]["committee"] = bad["transition"]["ordered_new_committee"]
    with pytest.raises(ValueError, match="retain original"):
        replay.decode_bundle(bad)
    bad = copy.deepcopy(key_change)
    boundary = replay.decode_bundle(bad).certificates[1].parsed
    bad["certificates"][1]["header"] = dataclasses.replace(boundary, next_committee_root=boundary.committee_root).encode().hex()
    with pytest.raises(ValueError, match="next root"):
        replay.decode_bundle(bad)
    bad = copy.deepcopy(key_change)
    bad["transition"]["original_boundary_wire"] = []
    with pytest.raises(ValueError, match="original block wire"):
        replay.decode_bundle(bad)


def test_key_change_renders_original_next_keys_and_required_data_refusals(key_change: dict) -> None:
    bundle = replay.decode_bundle(key_change)
    rendered = replay.render_test(bundle, "b" * 64)
    assert "sendCheckpoint(env, deployer, cert1, nextKeys1, REPLAY_VALUE)" in rendered
    assert "liveRefusal(env, cert1, SccpErrors.BadCommittee, null)" in rendered
    assert "liveRefusal(env, cert1, SccpErrors.BadCommittee, env.committee.keysCell())" in rendered
    assert "expect(minter.getSccpCommittee().keys.hash()).toEqual(nextKeys1.hash())" in rendered
    assert rendered.count("expect(minter.getSccpCommittee().n).toEqual(7)") == 2
    assert "SccpErrors.CommitteeNotAccepted, null" in rendered
    for key in bundle.certificates[1].next_keys:
        assert key.hex() in rendered
    for cert in bundle.certificates:
        assert cert.signature.hex() in rendered
    assert rendered.count("eventRotated(") == 1


def test_negative_encodings_only_change_designated_unsigned_input(ordinary: dict) -> None:
    cert = replay.decode_bundle(ordinary).certificates[0]
    forged = replay.certificate_expression(cert, forged=True)
    foreign = replay.certificate_expression(cert, foreign=True)
    assert cert.signature.hex() in forged and cert.signature.hex() in foreign
    assert cert.qc[:112].hex() not in forged
    assert cert.qc[:112].hex() in foreign
    assert cert.header[:109].hex() in forged
    assert cert.header[:109].hex() not in foreign


def test_output_cannot_replace_prior_receipts(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(replay, "ROOT", tmp_path)
    source, acton = tmp_path / "missing.json", tmp_path / "acton"
    target = tmp_path / "target"
    with pytest.raises(ValueError, match="repository target"):
        replay.replay(source, tmp_path, acton)
    with pytest.raises(ValueError, match="new output"):
        replay.replay(source, target, acton)
    prior = target / "prior-run"
    prior.mkdir(parents=True)
    with pytest.raises(ValueError, match="new output"):
        replay.replay(source, prior, acton)


def test_replay_rejects_duplicate_transition_fields_before_writing(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(replay, "ROOT", tmp_path)
    source = tmp_path / "export.json"
    source.write_text(r'{"transition":{"target_epoch":1,"target_\u0065poch":2}}')
    output = tmp_path / "target" / "replay"
    with pytest.raises(ValueError, match="duplicate JSON object key"):
        replay.replay(source, output, tmp_path / "unused-acton")
    assert not output.exists()


def test_snapshot_includes_export_validation_source() -> None:
    assert "scripts/norito_fixture_validation.py" in replay.source_snapshot()


@pytest.fixture
def latch_bundle(heartbeat: dict) -> dict:
    """Unsigned malicious-header structure only; never native BLS evidence."""
    result = copy.deepcopy(heartbeat)
    normal = replay.decode_bundle(result).certificates[0]
    result["destination_latch"] = {
        "version": 1, "provenance": replay.LATCH_PROVENANCE, "rule": "V1",
        "certificate": {**result["certificates"][0], "header": dataclasses.replace(normal.parsed, timestamp_ms=normal.parsed.timestamp_ms + 1).encode().hex()},
    }
    return result


def test_latch_retains_original_and_explicit_malicious_bytes(latch_bundle: dict) -> None:
    before = copy.deepcopy(latch_bundle)
    decoded = replay.decode_bundle(latch_bundle)
    assert latch_bundle == before
    assert decoded.latch.qc == decoded.certificates[0].qc
    assert decoded.latch.signature == decoded.certificates[0].signature
    assert decoded.latch.header.hex() == latch_bundle["destination_latch"]["certificate"]["header"]
    assert decoded.latch.committee == decoded.keys
    assert replay.checkpoint_id(decoded.latch.header) != replay.checkpoint_id(decoded.certificates[0].header)


@pytest.mark.parametrize("key,value", [("version", True), ("version", 2), ("provenance", "chain_output"), ("rule", "V2")])
def test_latch_rejects_provenance_and_rule_aliases(latch_bundle: dict, key: str, value: object) -> None:
    latch_bundle["destination_latch"][key] = value
    with pytest.raises(ValueError):
        replay.decode_bundle(latch_bundle)


@pytest.mark.parametrize("field,value", [("generation", 8), ("height", 7), ("timestamp_ms", 1)])
def test_latch_rejects_other_header_changes(latch_bundle: dict, field: str, value: int) -> None:
    cert = replay.decode_bundle(latch_bundle).latch
    changed = dataclasses.replace(cert.parsed, **{field: getattr(cert.parsed, field) + value})
    latch_bundle["destination_latch"]["certificate"].update(header=changed.encode().hex(), height=changed.height)
    with pytest.raises(ValueError, match="only the deliberately"):
        replay.decode_bundle(latch_bundle)


def test_latch_rejects_qc_and_committee_changes(latch_bundle: dict) -> None:
    bad = copy.deepcopy(latch_bundle)
    row = bad["destination_latch"]["certificate"]
    row["committee"] = row["committee"][::-1]
    with pytest.raises(ValueError, match="ordered committee"):
        replay.decode_bundle(bad)
    cert = replay.decode_bundle(latch_bundle).latch
    bad = copy.deepcopy(latch_bundle)
    qc = bytearray(cert.qc); qc[80] ^= 1
    bad["destination_latch"]["certificate"]["qc"] = qc.hex()
    with pytest.raises(ValueError, match="original QC"):
        replay.decode_bundle(bad)


def test_latch_rejects_key_change_or_conflict_at_handoff(latch_bundle: dict, key_change: dict) -> None:
    key_change["destination_latch"] = latch_bundle["destination_latch"]
    with pytest.raises(ValueError, match="heartbeat keys"):
        replay.decode_bundle(key_change)
    decoded = replay.decode_bundle(latch_bundle)
    latch_bundle["certificates"][1]["header"] = dataclasses.replace(decoded.certificates[1].parsed, timestamp_ms=decoded.latch.parsed.timestamp_ms).encode().hex()
    with pytest.raises(ValueError, match="precede authentic handoff"):
        replay.decode_bundle(latch_bundle)


def test_latch_render_requires_persistent_exact_state_and_refusal(latch_bundle: dict) -> None:
    decoded = replay.decode_bundle(latch_bundle)
    rendered = replay.render_test(decoded, "c" * 64)
    assert rendered.count("get fun `test ") == 2
    assert decoded.latch.signature.hex() in rendered and decoded.latch.header[:109].hex() in rendered
    assert rendered.count("eventLatched(1,") == 1
    assert "profile: mainnetProfile()" in replay.render_latch_test(decoded)
    assert "expected.equivocated = true;" in rendered and "expectedCommittee.untilMs = 0;" in rendered
    assert rendered.count("minterStorage(env).toCell().hash()).toEqual(expected.toCell().hash())") == 2
    assert "expectOutcome(later, SccpErrors.Equivocated)" in rendered
    assert "toHaveSuccessfulTx<ReturnExcessesBack>" in rendered
    assert "liveNoMonetaryEffect(env, true)" in rendered
    assert "signCertificate(" not in rendered and "setMinterStorage(" not in rendered
    with pytest.raises(ValueError, match="labeled native test conflict"):
        replay.render_latch_test(dataclasses.replace(decoded, latch=None))


def test_heartbeat_requires_explicit_latch_certificate(heartbeat: dict) -> None:
    del heartbeat["destination_latch"]
    with pytest.raises(ValueError, match="heartbeat export requires"):
        replay.decode_bundle(heartbeat)
