"""Tests for the re-keying vectors (`specs/account_id_commitment.md` sections 9.3.2 and 9.3.5).

They run the generator's `--check` against the committed fixture and show that a
drifted fixture or a changed input fails. They recompute every re-keyed ID twice,
apart from the generator: from the sentence of section 9.3.2 (new header, curve
byte, BLAKE2b-384 over the new header and the retired bytes after the header)
with `hashlib` alone, and from the specification's Appendix A reference algorithm
over the decoded controller. They pin the protocol-key derivation, the refusal
codes and the burn page model.

TODO(account-id cutover): deleted with `scripts/account_rekey_vectors.py` after
Minamoto's adoption.
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import shutil
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "account_rekey_vectors.py"
FIXTURE = ROOT / "fixtures" / "account" / "rekey_vectors.json"
SPEC = ROOT / "specs" / "account_id_commitment.md"
PERSON = b"iroha:acct:id:v1"


def _load_generator():
    spec = importlib.util.spec_from_file_location("account_rekey_vectors", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


generator = _load_generator()
VECTORS = json.loads(FIXTURE.read_text(encoding="utf-8"))
POSITIVE = {case["case_id"]: case for case in VECTORS["positive"]}
NEGATIVE = {case["case_id"]: case for case in VECTORS["negative"]}
DERIVED = {case["case_id"]: case for case in VECTORS["derived"]}


def _appendix_a():
    text = SPEC.read_text(encoding="utf-8")
    appendix = text.split("## Appendix A. Reference algorithm", 1)[1]
    code = appendix.split("```python", 1)[1].split("```", 1)[0]
    namespace: dict = {}
    exec(compile(code, "specs/account_id_commitment.md Appendix A", "exec"), namespace)
    return namespace


def _copy_inputs(destination: Path) -> Path:
    for relative in (
        "fixtures/account",
        "fixtures/soranet_pq/pq_kat.json",
        "crates/iroha_aigis/tests/fixtures/empty-context.bin",
    ):
        source, target = ROOT / relative, destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        if source.is_dir():
            shutil.copytree(source, target)
        else:
            shutil.copyfile(source, target)
    return destination


def test_check_mode_passes_on_the_committed_fixture(capsys) -> None:
    assert generator.main(["--check"]) == 0
    assert "30 positive, 23 negative and 4 derived vectors" in capsys.readouterr().out


def test_check_mode_fails_on_a_drifted_fixture(tmp_path: Path, capsys) -> None:
    root = _copy_inputs(tmp_path)
    fixture = root / "fixtures/account/rekey_vectors.json"
    new_id = POSITIVE["R1"]["new_id_hex"]
    fixture.write_text(fixture.read_text(encoding="utf-8").replace(new_id, new_id[:-1] + "0"), encoding="utf-8")
    assert generator.main(["--check", "--root", str(root)]) == 1
    assert "is stale" in capsys.readouterr().err
    assert generator.main(["--root", str(root)]) == 0
    assert generator.main(["--check", "--root", str(root)]) == 0
    assert fixture.read_bytes() == FIXTURE.read_bytes()


def test_check_mode_fails_when_a_retired_literal_changes(tmp_path: Path, capsys) -> None:
    root = _copy_inputs(tmp_path)
    source = root / "fixtures/account/rekey_vectors.json"
    literal = POSITIVE["R1"]["retired_i105"]["sora"]
    respelled = literal[:-1] + ("2" if literal[-1] != "2" else "3")
    source.write_text(source.read_text(encoding="utf-8").replace(literal, respelled), encoding="utf-8")
    assert generator.main(["--check", "--root", str(root)]) == 1
    assert "retired account inputs differ" in capsys.readouterr().err


def test_rekey_inputs_survive_sdk_regeneration(tmp_path: Path) -> None:
    root = _copy_inputs(tmp_path)
    for name in ("address_vectors.json", "multisig_wire_v1.json"):
        (root / "fixtures/account" / name).unlink()
    assert generator.main(["--check", "--root", str(root)]) == 0


def _section_932(retired: bytes) -> bytes:
    """Section 9.3.2 as written, with `hashlib` only."""

    header = {0x02: 0x04, 0x0A: 0x0C}[retired[0]]
    curve = retired[2] if header == 0x04 else 0x00
    digest = hashlib.blake2b(bytes([header]) + retired[1:], digest_size=48, person=PERSON).digest()
    return bytes([header, curve]) + digest


def test_every_positive_vector_follows_section_932() -> None:
    for case in VECTORS["positive"]:
        retired = bytes.fromhex(case["retired_id_hex"])
        assert _section_932(retired).hex() == case["new_id_hex"], case["case_id"]
        if "preimage_hex" in case:
            assert case["preimage_hex"] == ("04" if retired[0] == 0x02 else "0c") + case["retired_id_hex"][2:]


def test_appendix_a_reproduces_every_positive_vector() -> None:
    reference = _appendix_a()
    # Appendix A lists a subset of the section 3.2 curves; add the rest.
    reference["CURVE"].update(generator.commitment.CURVE)
    for case in VECTORS["positive"]:
        controller = generator.decode_retired_id(bytes.fromhex(case["retired_id_hex"]))
        if controller.kind == "single":
            member = controller.members[0]
            identifier = reference["single_id"](member.algorithm, member.key)
        else:
            members = [(m.algorithm, m.weight, m.key) for m in reversed(controller.members)]
            identifier = reference["multisig_id"](controller.threshold, members)
        assert identifier.hex() == case["new_id_hex"], case["case_id"]
        assert reference["i105"](identifier) == case["new_i105"]["sora"], case["case_id"]
        assert reference["i105"](identifier, "test") == case["new_i105"]["test"], case["case_id"]


def test_commitment_vectors_are_the_images_of_their_retired_forms() -> None:
    commitment = json.loads((ROOT / "fixtures/account/id_commitment_vectors.json").read_text(encoding="utf-8"))
    by_id = {case["case_id"]: case for case in commitment["positive"]}
    mapped = [case for case in VECTORS["positive"] if "commitment_vector" in case]
    assert sorted(case["commitment_vector"] for case in mapped) == sorted(
        case_id for case_id, case in by_id.items() if case["class"] != "protocol"
    )
    for case in mapped:
        assert case["new_id_hex"] == by_id[case["commitment_vector"]]["id_hex"]


def test_re_keyed_ids_are_distinct() -> None:
    retired = [case["retired_id_hex"] for case in VECTORS["positive"]]
    new = [case["new_id_hex"] for case in VECTORS["positive"]]
    assert len(set(retired)) == len(retired)
    assert len(set(new)) == len(new)


def test_protocol_key_derivation_matches_the_rust_unit_vector() -> None:
    key, _ = generator.derive_non_signing_ed25519_key(b"iroha:test:protocol-account:v1", [b"alpha", b"beta"])
    assert key.hex() == "d6b6ade89559b7d0843988f5e07512785d2d3637ba7af99eba93f8c36c7a36a1"


def test_derived_vectors_pair_the_retired_and_protocol_ids() -> None:
    reference = _appendix_a()
    for case in VECTORS["derived"]:
        domain, fields = case["domain_ascii"].encode("ascii"), [bytes.fromhex(f) for f in case["fields_hex"]]
        key, counter = generator.derive_non_signing_ed25519_key(domain, fields)
        assert key.hex() == case["derived_ed25519_key_hex"]
        assert counter == case["derivation_counter"]
        assert case["retired_id_hex"] == "02000120" + key.hex()
        assert reference["protocol_id"](domain, fields).hex() == case["new_id_hex"]
        wrong = _section_932(bytes.fromhex(case["retired_id_hex"]))
        assert wrong.hex() == case["single_key_branch_id_hex"]
        assert wrong.hex() != case["new_id_hex"]


def test_derived_domains_are_registered_protocol_domains() -> None:
    registry = (ROOT / "crates/iroha_data_model/src/account/protocol_domains.rs").read_text(encoding="utf-8")
    for case in VECTORS["derived"]:
        assert f'b"{case["domain_ascii"]}"' in registry, case["case_id"]


@pytest.mark.parametrize("case_id", sorted(NEGATIVE))
def test_negative_vectors_are_refused_with_their_code(case_id: str) -> None:
    case = NEGATIVE[case_id]
    with pytest.raises(generator.RetiredIdError) as raised:
        if "input_hex" in case:
            generator.decode_retired_id(bytes.fromhex(case["input_hex"]))
        generator.decode_retired_literal(case["i105"])
    assert raised.value.code == case["retired_decoder_error"]
    assert generator.refusal_category(raised.value) == case["refusal"]
    assert case["spec_reason"] == VECTORS["refusals"][case["refusal"]]


def test_every_refusal_category_of_the_brief_has_a_vector() -> None:
    categories = {case["refusal"] for case in VECTORS["negative"]}
    assert {
        "non_canonical_encoding",
        "invalid_key",
        "unassigned_curve",
        "malformed_literal",
        "bad_checksum",
        "commitment_form_literal",
    } <= categories


def test_commitment_form_literals_parse_as_commitment_ids_only() -> None:
    commitment = generator.commitment
    for case_id in ("RL6", "RL7", "RL8", "RL9"):
        literal = NEGATIVE[case_id]["i105"]
        assert len(commitment.i105_decode(literal)) == commitment.ID_LEN
        assert not generator.burn_page_accepts(literal)


def test_burn_page_curves_are_all_assigned() -> None:
    assigned = {curve for _, curve, _, _, _ in generator.commitment.ALGORITHMS}
    assert set(VECTORS["burn_page_curves"]) <= assigned
    assert 0x06 not in assigned


def test_burn_page_gaps_are_pinned() -> None:
    # Accepted by the page, refused by the retired decoder: an unread header
    # version or normalization version, an invalid key, a policy rule.
    for case_id in ("RN2", "RN3", "RN4", "RN6", "RN11", "RN12", "RN13", "RN14"):
        assert NEGATIVE[case_id]["burn_page_accepts"], case_id
    # Refused by both.
    for case_id in ("RN1", "RN5", "RN10", "RL1", "RL3", "RL5"):
        assert not NEGATIVE[case_id]["burn_page_accepts"], case_id
    # Valid IDs the page refuses: curves it does not list.
    refused = {case["case_id"] for case in VECTORS["positive"] if not case["burn_page_accepts"]}
    assert refused == {"R8", "R9", "R20", "R25", "R28"}


def test_ed25519_checks() -> None:
    commitment = generator.commitment
    for key in (commitment.RFC8032_TEST1, commitment.RFC8032_TEST2, commitment.RFC8032_TEST3):
        assert generator.ed25519_rejection(bytes.fromhex(key)) is None
    assert generator.ed25519_rejection(bytes(32)) == "all-zero Ed25519 key"
    assert generator.ed25519_rejection(b"\x01" + bytes(31)) == "small-order Ed25519 point"
    point = generator.ed25519_decompress(bytes.fromhex(commitment.RFC8032_TEST1))
    assert generator.ed25519_compress(point).hex() == commitment.RFC8032_TEST1


def test_retired_literals_require_the_canonical_spelling() -> None:
    literal = POSITIVE["R1"]["retired_i105"]["sora"]
    with pytest.raises(generator.RetiredIdError) as raised:
        generator.decode_retired_literal(" " + literal)
    assert raised.value.code == "ERR_MISSING_I105_SENTINEL"
    data, controller = generator.decode_retired_literal(literal)
    assert data.hex() == POSITIVE["R1"]["retired_id_hex"]
    assert controller.kind == "single"


def test_fixture_text_is_canonical() -> None:
    assert FIXTURE.read_text(encoding="utf-8") == generator.commitment.render(VECTORS)
