"""Tests for `scripts/account_qr_vector_check.py`, the comparison side of the account QR proof.

The bodies are built from the symbols of `fixtures/account/id_commitment_qr_vectors.json`, in
the shape `GET /v1/explorer/accounts/{account_id}/qr` returns, so every check runs against the
pinned vectors. The tests also show that the capacity table the program uses agrees with the
reader's block tables, and that each kind of disagreement is reported.
"""

from __future__ import annotations

import importlib.util
import json
import sys
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "account_qr_vector_check.py"
VECTORS = ROOT / "fixtures" / "account" / "id_commitment_vectors.json"
QR_VECTORS = ROOT / "fixtures" / "account" / "id_commitment_qr_vectors.json"


def _load_script():
    spec = importlib.util.spec_from_file_location("account_qr_vector_check", SCRIPT)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


check = _load_script()
reader = check.reader
FIXTURE = json.loads(QR_VECTORS.read_text(encoding="utf-8"))
POSITIVE = {
    case["case_id"]: case
    for case in json.loads(VECTORS.read_text(encoding="utf-8"))["positive"]
}
NAMED_PREFIX = {"sora": 753, "test": 369, "dev": 0}


def _prefix(sentinel: str) -> int:
    """The chain discriminant of a sentinel: a named one, or `n` and its decimal value."""

    if sentinel in NAMED_PREFIX:
        return NAMED_PREFIX[sentinel]
    assert sentinel.startswith("n") and sentinel[1:].isdigit()
    return int(sentinel[1:])


def _symbol(case_id: str, sentinel: str) -> dict:
    return next(
        symbol
        for symbol in FIXTURE["symbols"]
        if symbol["case_id"] == case_id and symbol["sentinel"] == sentinel
    )


def _svg(modules: list[list[bool]]) -> str:
    total = len(modules) + 2 * reader.QUIET_ZONE_MODULES
    path = "".join(
        f"M{x + reader.QUIET_ZONE_MODULES},{y + reader.QUIET_ZONE_MODULES}h1v1h-1z"
        for y, row in enumerate(modules)
        for x, dark in enumerate(row)
        if dark
    )
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="192" height="192" '
        f'viewBox="0 0 {total} {total}" shape-rendering="crispEdges">'
        f'<rect width="100%" height="100%" fill="#FFFFFF"/><path d="{path}" fill="#000000"/></svg>'
    )


def _body(case_id: str, sentinel: str, **changes) -> dict:
    symbol = _symbol(case_id, sentinel)
    body = {
        "canonical_id": symbol["literal"],
        "literal": symbol["literal"],
        "network_prefix": _prefix(sentinel),
        "error_correction": "M",
        "modules": 192,
        "qr_version": symbol["version"],
        "svg": _svg(check.fixture_modules(symbol)),
    }
    body.update(changes)
    return body


def _raw(body: dict) -> bytes:
    return json.dumps(body, ensure_ascii=False, separators=(",", ":")).encode("utf-8")


@pytest.mark.parametrize(
    "symbol",
    FIXTURE["symbols"],
    ids=[f"{symbol['case_id']}-{symbol['sentinel']}" for symbol in FIXTURE["symbols"]],
)
def test_every_vector_passes_as_its_case_and_its_controller(symbol):
    case_id, sentinel = symbol["case_id"], symbol["sentinel"]
    raw = _raw(_body(case_id, sentinel))
    case = POSITIVE[case_id]
    controller = case["controller"] if case["class"] in ("single", "multisig") else None
    read, facts, problems = check.check_responses([raw, raw], FIXTURE, case_id, controller)
    assert problems == []
    assert read.payload == symbol["literal"].encode("utf-8")
    assert facts["vector"] == f"{case_id}/{sentinel}"
    assert facts["capacity_version"] == symbol["version"]
    line = check.summary(read, facts)
    assert line.startswith("ok: 2 identical responses")
    assert f"version {symbol['version']}, level M" in line


def test_the_capacity_table_agrees_with_the_reader_block_tables():
    # Two independent sources: the generator's level-M byte capacities and the reader's
    # ISO/IEC 18004 block tables (data codewords less the byte-mode header).
    for version in range(1, 41):
        blocks = reader.ERROR_CORRECTION_BLOCKS["M"][version]
        ecc = reader.ECC_CODEWORDS_PER_BLOCK["M"][version]
        data = reader.raw_codeword_count(version) - blocks * ecc
        count_bits = 8 if version <= 9 else 16
        capacity = (data * 8 - 4 - count_bits) // 8
        assert check.reference.QR_M_BYTES[version - 1] == capacity
        # Account text includes 12 ECI bits in addition to the raw byte header.
        capacity = (data * 8 - 12 - 4 - count_bits) // 8
        assert check.capacity_version(capacity) == version
        if version < 40:
            assert check.capacity_version(capacity + 1) == version + 1


def test_sentinels_follow_the_chain_discriminant():
    assert check.sentinel_for(753) == "sora"
    assert check.sentinel_for(369) == "test"
    assert check.sentinel_for(0) == "dev"
    assert check.sentinel_for(1) == "n1"
    assert check.sentinel_for(42) == "n42"
    assert check.sentinel_for(65535) == "n65535"


def test_the_vectors_cover_named_and_numeric_sentinels_for_every_case():
    sentinels = FIXTURE["sentinels"]
    assert {"sora", "test", "dev"} <= set(sentinels)
    numeric = [sentinel for sentinel in sentinels if sentinel not in NAMED_PREFIX]
    assert numeric and all(check.sentinel_for(_prefix(sentinel)) == sentinel for sentinel in numeric)
    # The longest sentinel a chain discriminant can have: `n` and five digits.
    assert "n65535" in numeric and check.sentinel_for(65535) == "n65535"
    covered = {(symbol["case_id"], symbol["sentinel"]) for symbol in FIXTURE["symbols"]}
    assert covered == {(case_id, sentinel) for case_id in POSITIVE for sentinel in sentinels}


@pytest.mark.parametrize("sentinel", ["dev", "n1", "n65535"])
def test_a_network_under_another_sentinel_compares_with_its_own_symbol(sentinel):
    raw = _raw(_body("V7", sentinel))
    _, facts, problems = check.check_responses([raw] * 2, FIXTURE, "V7", None, sentinel)
    assert problems == [] and facts["vector"] == f"V7/{sentinel}"
    # The sora symbol of the same case is not accepted for that network.
    sora_body = _body("V7", "sora", network_prefix=_prefix(sentinel))
    _, _, problems = check.check_responses([_raw(sora_body)] * 2, FIXTURE, "V7")
    assert f"the literal does not start with the sentinel {sentinel!r}" in problems
    assert f"the literal is not the V7/{sentinel} vector literal" in problems


def test_the_expected_sentinel_is_required():
    raw = _raw(_body("V2", "test"))
    assert check.check_responses([raw] * 2, FIXTURE, None, None, "test")[2] == []
    _, _, problems = check.check_responses([raw] * 2, FIXTURE, None, None, "sora")
    assert problems == ["the network prefix 369 has the sentinel 'test', not the expected 'sora'"]


@pytest.mark.parametrize("count", [0, 1])
def test_fewer_than_two_peers_prove_no_agreement(count):
    bodies = [_raw(_body("V4", "sora"))] * count
    symbol, _, problems = check.check_responses(bodies, FIXTURE, "V4")
    assert symbol is None
    assert problems == [f"two or more peers' responses are required, got {count}"]


def test_peers_that_answer_differently_are_reported():
    first = _raw(_body("V4", "sora"))
    other = _raw(_body("V4", "sora", modules=193))
    _, _, problems = check.check_responses([first, first, other], FIXTURE)
    assert problems == ["response 2 differs from response 0"]


def test_level_and_version_disagreements_are_reported():
    _, _, problems = check.check_responses([_raw(_body("V6", "sora", error_correction="H"))] * 2, FIXTURE)
    assert "the response says level 'H', not M" in problems
    version = _symbol("V6", "sora")["version"]
    _, _, problems = check.check_responses(
        [_raw(_body("V6", "sora", qr_version=version + 1))] * 2, FIXTURE
    )
    assert any("need version" in problem for problem in problems)
    assert any("the response says" in problem for problem in problems)
    _, _, problems = check.check_responses([_raw(_body("V6", "sora"))] * 2, {**FIXTURE, "error_correction": "Q"})
    assert problems == ["the vectors state level 'Q', not M"]


def test_a_literal_under_another_sentinel_is_reported():
    _, _, problems = check.check_responses([_raw(_body("V1", "sora", network_prefix=369))] * 2, FIXTURE)
    assert problems == ["the literal does not start with the sentinel 'test'"]


def test_the_case_check_requires_the_vector_symbol():
    raw = _raw(_body("V3", "test"))
    _, _, problems = check.check_responses([raw] * 2, FIXTURE, "V4")
    assert "the literal is not the V4/test vector literal" in problems
    assert "the module matrix differs from the V4/test vector symbol" in problems
    _, _, problems = check.check_responses(
        [_raw(_body("V3", "test", network_prefix=4242))] * 2, FIXTURE, "V3"
    )
    assert (
        "the vectors hold no symbol for V3 under the sentinel 'n4242' "
        "(they cover sora, test, dev, n1, n65535)"
    ) in problems


def test_the_controller_check_recomputes_the_commitment():
    raw = _raw(_body("V5", "sora"))
    _, facts, problems = check.check_responses([raw] * 2, FIXTURE, None, POSITIVE["V5"]["controller"])
    assert problems == [] and facts["controller"] == "multisig"
    # Members in any order commit to the same policy.
    shuffled = dict(POSITIVE["V5"]["controller"])
    shuffled["members"] = list(reversed(shuffled["members"]))
    assert check.check_responses([raw] * 2, FIXTURE, None, shuffled)[2] == []
    _, _, problems = check.check_responses([raw] * 2, FIXTURE, None, POSITIVE["V1"]["controller"])
    assert problems == [
        "the literal is not the commitment of the expected controller (69 characters, expected 69)"
    ]
    _, _, problems = check.check_responses([raw] * 2, FIXTURE, None, {"kind": "protocol"})
    assert problems == [
        "the expected controller is malformed: controller kind 'protocol' is neither single nor multisig"
    ]


def test_malformed_responses_are_reported():
    repeated = b'{"literal":"a","literal":"b"}'
    assert "duplicate" in check.check_responses([repeated] * 2, FIXTURE)[2][0]
    assert check.check_responses([b"null"] * 2, FIXTURE)[2] == ["response 0 is not an object"]
    # A string prefix alone cannot distinguish n6 from n65535.
    raw = _raw(_body("V3", "n65535", network_prefix=6))
    assert check.check_responses([raw] * 2, FIXTURE)[2] == ["invalid I105 commitment for sentinel 'n6'"]
    assert check.check_responses([b"\xff"] * 2, FIXTURE)[2][0].startswith("response 0 is not JSON")
    body = _body("V1", "sora")
    del body["svg"]
    assert check.check_responses([_raw(body)] * 2, FIXTURE)[2] == ["response 0 lacks svg"]
    broken = _body("V1", "sora")
    broken["svg"] = broken["svg"].replace("h1v1h-1z", "", 1)
    assert check.check_responses([_raw(broken)] * 2, FIXTURE)[2][0].startswith(
        "the symbol does not decode: "
    )


def test_command_line_reports_success_and_failure(tmp_path, capsys):
    first, second = tmp_path / "peer0.json", tmp_path / "peer2.json"
    first.write_bytes(_raw(_body("V4", "sora")))
    second.write_bytes(_raw(_body("V4", "sora")))
    controller = tmp_path / "controller.json"
    controller.write_text(json.dumps(POSITIVE["V4"]["controller"]), encoding="utf-8")
    arguments = ["--response", str(first), "--response", str(second)]
    assert (
        check.main(
            arguments
            + ["--case", "V4", "--expect-controller", str(controller), "--expect-sentinel", "sora"]
        )
        == 0
    )
    out = capsys.readouterr().out
    assert out.startswith("ok: 2 identical responses; 69 characters, 127 UTF-8 bytes; sentinel sora")
    assert "equals vector V4/sora" in out and "commitment of the expected single controller" in out

    assert check.main(arguments[:2] + ["--case", "V4"]) == 1
    assert "FAIL: two or more peers' responses are required, got 1" in capsys.readouterr().err

    assert check.main(arguments + ["--expect-sentinel", "n65535"]) == 1
    assert "not the expected 'n65535'" in capsys.readouterr().err

    second.write_bytes(_raw(_body("V4", "sora", modules=1)))
    assert check.main(arguments) == 1
    assert "FAIL: response 1 differs from response 0" in capsys.readouterr().err
