"""Tests for the account ID commitment vectors (`specs/account_id_commitment.md` section 10).

They run the generator's `--check` against the committed fixture, show that a
drifted fixture or specification fails, recompute every positive vector with
the specification's Appendix A reference algorithm (an implementation separate
from the generator), and pin a few values by hand: V1's ID bytes and literal,
the `abc` check values and one negative vector per parser error code.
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
SCRIPT = ROOT / "scripts" / "account_id_commitment_vectors.py"
FIXTURE = ROOT / "fixtures" / "account" / "id_commitment_vectors.json"
SPEC = ROOT / "specs" / "account_id_commitment.md"


def _load_generator():
    spec = importlib.util.spec_from_file_location("account_id_commitment_vectors", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


generator = _load_generator()
VECTORS = json.loads(FIXTURE.read_text(encoding="utf-8"))
POSITIVE = {case["case_id"]: case for case in VECTORS["positive"]}
NEGATIVE = {case["case_id"]: case for case in VECTORS["negative"]}


def _appendix_a():
    text = SPEC.read_text(encoding="utf-8")
    appendix = text.split("## Appendix A. Reference algorithm", 1)[1]
    code = appendix.split("```python", 1)[1].split("```", 1)[0]
    namespace: dict = {}
    exec(compile(code, "specs/account_id_commitment.md Appendix A", "exec"), namespace)
    return namespace


def _header_outcome(data: bytes) -> str:
    """Section 2.3 written out again for the pins, independent of the generator."""

    if len(data) == 0:
        return "ERR_INVALID_LENGTH"
    header = data[0]
    if header & 0b1:
        return "ERR_UNEXPECTED_EXTENSION_FLAG"
    if (header >> 3) & 0b11 == 0b11:
        return "ERR_UNKNOWN_ADDRESS_CLASS"
    if header >> 5:
        return "ERR_INVALID_HEADER_VERSION"
    if (header >> 1) & 0b11 != 2:
        return "ERR_INVALID_NORM_VERSION"
    if len(data) != 50:
        return "ERR_INVALID_LENGTH"
    single = (header >> 3) & 0b11 == 0
    if single != (data[1] != 0):
        return "ERR_INVALID_CURVE_BYTE"
    return "ok"


def test_check_mode_passes_on_the_committed_fixture(capsys) -> None:
    assert generator.main(["--check"]) == 0
    assert "10 positive and 22 negative vectors" in capsys.readouterr().out


def _copy_inputs(destination: Path) -> Path:
    for relative in (
        "fixtures/account",
        "fixtures/soranet_pq/pq_kat.json",
        "crates/iroha_aigis/tests/fixtures/empty-context.bin",
        "specs/account_id_commitment.md",
    ):
        source, target = ROOT / relative, destination / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        if source.is_dir():
            shutil.copytree(source, target)
        else:
            shutil.copyfile(source, target)
    return destination


def test_check_mode_fails_on_a_drifted_fixture(tmp_path: Path, capsys) -> None:
    root = _copy_inputs(tmp_path)
    fixture = root / "fixtures/account/id_commitment_vectors.json"
    fixture.write_text(fixture.read_text(encoding="utf-8").replace("0401e8e8", "0401e8e9", 1), encoding="utf-8")
    assert generator.main(["--check", "--root", str(root)]) == 1
    assert "is stale" in capsys.readouterr().err
    assert generator.main(["--root", str(root)]) == 0
    assert generator.main(["--check", "--root", str(root)]) == 0
    assert fixture.read_bytes() == FIXTURE.read_bytes()


def test_check_mode_fails_when_the_specification_disagrees(tmp_path: Path, capsys) -> None:
    root = _copy_inputs(tmp_path)
    spec = root / "specs/account_id_commitment.md"
    v5 = POSITIVE["V5"]["id_hex"]
    spec.write_text(spec.read_text(encoding="utf-8").replace(v5, v5[:-1] + "0"), encoding="utf-8")
    assert generator.main(["--check", "--root", str(root)]) == 1
    assert "V5 ID" in capsys.readouterr().err


def test_check_mode_fails_when_an_admission_row_misstates_its_bundle(tmp_path: Path, capsys) -> None:
    root = _copy_inputs(tmp_path)
    spec = root / "specs/account_id_commitment.md"
    row = "| N17 | Transaction with authority V1, V5's policy as witness and no bundle |"
    text = spec.read_text(encoding="utf-8")
    assert row in text
    spec.write_text(text.replace(row, row.replace("no bundle", "a bundle")), encoding="utf-8")
    assert generator.main(["--check", "--root", str(root)]) == 1
    assert "row N17 does not state 'no bundle'" in capsys.readouterr().err


def test_clarified_negative_vectors_are_pinned() -> None:
    assert NEGATIVE["N2b"]["input_hex"] == POSITIVE["V1"]["id_hex"] + "00"
    assert NEGATIVE["N15"]["multisig_signatures"] == "present"
    assert NEGATIVE["N16"]["witness"] == {"kind": "single", "key_from": "V1"}
    assert NEGATIVE["N16"]["multisig_signatures"] == "absent"
    assert NEGATIVE["N17"]["multisig_signatures"] == "absent"


def test_check_mode_fails_when_an_input_key_changes(tmp_path: Path, capsys) -> None:
    root = _copy_inputs(tmp_path)
    key = root / "fixtures/account/secp256k1_public_key.hex"
    key.write_text("02" + key.read_text(encoding="utf-8").strip()[2:] + "\n", encoding="utf-8")
    assert generator.main(["--check", "--root", str(root)]) == 1
    assert "input secp256k1_public_key.hex changed" in capsys.readouterr().err


def test_v1_is_pinned() -> None:
    key = bytes.fromhex("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a")
    preimage = bytes([0x04, 0x00, 0x01, 0x20]) + key
    identifier = bytes([0x04, 0x01]) + hashlib.blake2b(preimage, digest_size=48, person=b"iroha:acct:id:v1").digest()
    expected_hex = (
        "0401e8e885793cf8f8c9b48b2c06414ccadc8ca9490abe2fad797c796e0104e1"
        "77536156d6a62d923013882c2307bc486e10"
    )
    literal = "soraQｺK1ｽevヰhﾄヰKｱCﾀpFﾊsｾW3mヱSPJﾚqｦﾖｾB2ﾉｿWeﾔﾊhpﾒfQqﾓｷScｺｽｶdﾜﾖｽﾇﾂYQFBX1"
    assert identifier.hex() == expected_hex
    assert POSITIVE["V1"]["preimage_hex"] == preimage.hex()
    assert POSITIVE["V1"]["id_hex"] == expected_hex
    assert POSITIVE["V1"]["canonical_hex"] == "0x" + expected_hex
    assert POSITIVE["V1"]["i105"] == {"sora": literal, "test": "test" + literal[4:]}
    assert (len(literal), len(literal.encode("utf-8")), POSITIVE["V1"]["qr_version_m"]) == (69, 127, 8)
    assert generator.i105_decode(literal) == identifier


def test_check_values_are_pinned() -> None:
    person = b"iroha:acct:id:v1"
    long_value = "94288dad9e877de98eb3311679e8c0bdb01ad58327c85972194263470731b4f997b5b20818ab26a410564a1fbfc189c4"
    short_value = "f2798486c175159fbe724098203a8de4b3302f18bc93dbbd9bf648d14cc996ed"
    assert hashlib.blake2b(b"abc", digest_size=48, person=person).hexdigest() == long_value
    assert hashlib.blake2b(b"abc", digest_size=32, person=person).hexdigest() == short_value
    assert [(c["digest_len"], c["digest_hex"]) for c in VECTORS["commitment"]["check_values"]] == [
        (48, long_value),
        (32, short_value),
    ]
    # The 32-byte output is a different BLAKE2b parameter set, never a prefix, and never an ID digest.
    assert not long_value.startswith(short_value)
    assert all(short_value not in case["id_hex"] for case in VECTORS["positive"])


@pytest.mark.parametrize(
    ("case_id", "code"),
    [
        ("N1", "ERR_INVALID_LENGTH"),
        ("N3", "ERR_UNEXPECTED_EXTENSION_FLAG"),
        ("N4", "ERR_INVALID_NORM_VERSION"),
        ("N5", "ERR_INVALID_HEADER_VERSION"),
        ("N6", "ERR_UNKNOWN_ADDRESS_CLASS"),
        ("N8", "ERR_INVALID_CURVE_BYTE"),
    ],
)
def test_one_binary_negative_vector_per_parser_error_code(case_id: str, code: str) -> None:
    case = NEGATIVE[case_id]
    data = bytes.fromhex(case["input_hex"])
    assert case["expected_error"] == code
    assert _header_outcome(data) == code
    with pytest.raises(generator.IdError) as error:
        generator.parse_id(data)
    assert error.value.code == code


@pytest.mark.parametrize(
    ("case_id", "code"),
    [("N7", "ERR_INVALID_NORM_VERSION"), ("N11", "ERR_CHECKSUM_MISMATCH")],
)
def test_text_negative_vectors(case_id: str, code: str) -> None:
    case = NEGATIVE[case_id]
    assert case["expected_error"] == code
    with pytest.raises(generator.IdError) as error:
        generator.i105_decode(case["input"])
    assert error.value.code == code


def test_n21_is_v1_canonical_hex_in_uppercase() -> None:
    v1, n21 = POSITIVE["V1"], NEGATIVE["N21"]
    assert n21["layer"] == "hex" and n21["expected_error"] == "ERR_INVALID_HEX_ADDRESS"
    assert n21["input"] == "0x" + v1["id_hex"].upper()
    assert n21["input"].lower() == v1["canonical_hex"]
    assert generator.canonical_hex_decode(v1["canonical_hex"]) == bytes.fromhex(v1["id_hex"])
    for literal in (n21["input"], v1["id_hex"], v1["canonical_hex"][:-1], "0X" + v1["id_hex"]):
        with pytest.raises(generator.IdError) as error:
            generator.canonical_hex_decode(literal)
        assert error.value.code == "ERR_INVALID_HEX_ADDRESS"


def test_n11_differs_from_v1_only_in_the_checksum() -> None:
    v1, n11 = POSITIVE["V1"]["i105"]["sora"], NEGATIVE["N11"]["input"]
    assert v1[:-6] == n11[:-6] and v1[-6:] != n11[-6:]


def test_parser_reads_no_algorithm_registry() -> None:
    body = bytes.fromhex(POSITIVE["V1"]["id_hex"])[2:]
    for curve in range(1, 256):
        assert generator.parse_id(bytes([0x04, curve]) + body) == {"class": "single", "curve_id": curve}
    assert NEGATIVE["N10"]["parsed"] == {"class": "single", "curve_id": 6}
    assert NEGATIVE["N13"]["parsed"] == {"class": "single", "curve_id": 0x04}
    assert NEGATIVE["N14"]["parsed"] == {"class": "single", "curve_id": 0x01}


def test_appendix_a_reproduces_every_positive_vector() -> None:
    reference = _appendix_a()
    for case in VECTORS["positive"]:
        if case["class"] == "single":
            controller = case["controller"]
            identifier = reference["single_id"](controller["algorithm"], bytes.fromhex(controller["public_key_hex"]))
        elif case["class"] == "multisig":
            controller = case["controller"]
            members = [
                (m["algorithm"], m["weight"], bytes.fromhex(m["public_key_hex"])) for m in reversed(controller["members"])
            ]
            identifier = reference["multisig_id"](controller["threshold"], members)
        else:
            protocol = case["protocol"]
            identifier = reference["protocol_id"](
                bytes.fromhex(protocol["domain_hex"]), [bytes.fromhex(field) for field in protocol["fields_hex"]]
            )
        assert identifier.hex() == case["id_hex"], case["case_id"]
        assert reference["i105"](identifier) == case["i105"]["sora"], case["case_id"]
        assert reference["i105"](identifier, "test") == case["i105"]["test"], case["case_id"]


def test_every_id_has_the_fixed_layout() -> None:
    first_symbols = {"single": set("QRSTUVW"), "multisig": {"ｶ"}, "protocol": {"2"}}
    for case in VECTORS["positive"]:
        identifier = bytes.fromhex(case["id_hex"])
        assert len(identifier) == 50
        assert _header_outcome(identifier) == "ok"
        assert identifier[0] == VECTORS["layout"]["headers"][case["class"]]
        assert case["i105_chars"] == (70 if case["class"] == "protocol" else 69)
        assert case["i105"]["sora"][4] in first_symbols[case["class"]]


@pytest.mark.parametrize(
    "label,first,last,short_prefix,long_prefix,minimum,maximum",
    [
        ("Single key", 0x0401, 0x04FF, (24, 6), (23, 91), 67, 187),
        ("Multisig", 0x0C00, 0x0C00, (71, 47), (71, 47), 69, 187),
        ("Protocol", 0x1400, 0x1400, (1, 14, 8), (1, 14, 8), 68, 186),
    ],
)
def test_qr_size_bounds(label, first, last, short_prefix, long_prefix, minimum, maximum) -> None:
    """Bound every legal header and exhibit both extremes using opaque 48-byte digests."""
    reference = _appendix_a()
    alphabet = reference["SYMBOLS"]
    assert len(alphabet) == 105
    assert alphabet[:32].isascii()  # The six five-bit checksum digits each cost one byte.
    widths = [len(symbol.encode("utf-8")) for symbol in alphabet]
    lower, upper = first << 384, ((last + 1) << 384) - 1
    # Removing 57 base-105 digits leaves only two or three leading digits to enumerate.
    stride = 105**57
    prefix_sizes = set()
    for prefix in range(lower // stride, upper // stride + 1):
        size = 0
        while prefix:
            prefix, digit = divmod(prefix, 105)
            size += widths[digit]
        prefix_sizes.add(size)
    assert minimum == len("n1") + min(prefix_sizes) + 57 * min(widths) + 6
    assert maximum == len("n65535") + max(prefix_sizes) + 57 * max(widths) + 6

    for sentinel, prefix, digit, expected, version in (
        ("n1", short_prefix, 0, minimum, 5),
        ("n65535", long_prefix, 58, maximum, 10),
    ):
        number = 0
        for value in prefix + (digit,) * 57:
            number = number * 105 + value
        assert lower <= number <= upper
        identifier = number.to_bytes(50, "big")
        literal = reference["i105"](identifier, sentinel)
        assert literal[-6:].isascii()
        assert generator.i105_decode(literal, sentinel) == identifier
        assert len(literal.encode("utf-8")) == expected
        assert generator.qr_version_m(expected) == version

    assert f"| {label} | {minimum}–{maximum} | 5–10 |" in SPEC.read_text(encoding="utf-8")


def test_curve_identifiers_are_never_wire_tags() -> None:
    table = VECTORS["algorithms"]
    assert len(table) == 13
    assert all(row["curve_id"] != row["public_key_wire_tag"] for row in table)
    assert 0 not in {row["curve_id"] for row in table}
    for case in VECTORS["positive"]:
        controller = case.get("controller", {})
        members = controller.get("members", [controller] if controller else [])
        for member in members:
            row = next(r for r in table if r["algorithm"] == member["algorithm"])
            assert (member["curve_id"], member["public_key_wire_tag"]) == (row["curve_id"], row["public_key_wire_tag"])


def test_admission_vectors_name_existing_cases() -> None:
    known = set(POSITIVE) | set(NEGATIVE)
    for case in VECTORS["negative"]:
        admission = case if case["layer"] == "admission" else case.get("admission")
        if admission is None:
            continue
        assert admission["authority"] in known
        witness = admission["witness"]
        assert witness.get("key_from", "V1") in known and witness.get("members_from", "V1") in known
        assert admission["expected_step"] in {"W1", "W2", "W2b", "W3", "W4"}
    assert NEGATIVE["N15"]["witness"]["member_order"] == ["ed25519", "ml-dsa", "ml-dsa-87", "aigis-sig2-sm3"]
    assert NEGATIVE["N15"]["forbidden_id_hex"] not in {case["id_hex"] for case in VECTORS["positive"]}


def test_fixture_text_is_canonical() -> None:
    text = FIXTURE.read_text(encoding="utf-8")
    assert text == generator.render(json.loads(text))
    assert VECTORS["schema"] == "iroha.account.id-commitment-vectors.v1"
    assert VECTORS["format_version"] == 1
