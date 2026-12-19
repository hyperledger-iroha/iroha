"""Tests for `scripts/account_qr_roundtrip.py`, the reading side of the account QR code.

`fixtures/account/id_commitment_qr_vectors.json` holds the symbols that the in-tree encoder
(`crates/iroha_torii_shared/src/qr.rs`) renders for the I105 literals of the account ID vectors
under the named and numeric sentinels its `sentinels` field lists; the encoder's own test pins
it. These tests recompute every literal with the reference algorithm of
`scripts/account_id_commitment_vectors.py`, read every symbol back with the script, which shares
no code with the encoder, and require the exact UTF-8 bytes of the literal. They also check the
reader's building blocks against values stated in ISO/IEC 18004 and show that a damaged symbol
is refused.
"""

from __future__ import annotations

import importlib.util
import io
import json
import sys
import unicodedata
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "account_qr_roundtrip.py"
REFERENCE = ROOT / "scripts" / "account_id_commitment_vectors.py"
VECTORS = ROOT / "fixtures" / "account" / "id_commitment_vectors.json"
QR_VECTORS = ROOT / "fixtures" / "account" / "id_commitment_qr_vectors.json"


def _load_script(name: str = "account_qr_roundtrip", path: Path = SCRIPT):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


qr = _load_script()
reference = _load_script("account_id_commitment_vectors", REFERENCE)
FIXTURE = json.loads(QR_VECTORS.read_text(encoding="utf-8"))
SYMBOLS = FIXTURE["symbols"]


def _modules(symbol: dict) -> list[list[bool]]:
    width = symbol["width"]
    rows = []
    for row in symbol["modules"]:
        packed = bytes.fromhex(row)
        assert len(packed) == (width + 7) // 8
        rows.append([bool(packed[x // 8] & 0x80 >> x % 8) for x in range(width)])
    assert len(rows) == width
    return rows


def _svg(modules: list[list[bool]]) -> str:
    total = len(modules) + 2 * qr.QUIET_ZONE_MODULES
    path = "".join(
        f"M{x + qr.QUIET_ZONE_MODULES},{y + qr.QUIET_ZONE_MODULES}h1v1h-1z"
        for y, row in enumerate(modules)
        for x, dark in enumerate(row)
        if dark
    )
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" width="192" height="192" '
        f'viewBox="0 0 {total} {total}" shape-rendering="crispEdges">'
        f'<rect width="100%" height="100%" fill="#FFFFFF"/><path d="{path}" fill="#000000"/></svg>'
    )


def _symbol(case_id: str, sentinel: str) -> dict:
    return next(
        symbol
        for symbol in SYMBOLS
        if symbol["case_id"] == case_id and symbol["sentinel"] == sentinel
    )


def test_fixture_covers_every_literal_of_the_account_id_vectors():
    vectors = json.loads(VECTORS.read_text(encoding="utf-8"))
    # The named sentinels and the shortest and longest numeric ones (`n` and five digits).
    sentinels = FIXTURE["sentinels"]
    assert sentinels == ["sora", "test", "dev", "n1", "n65535"]
    expected = {}
    for case in vectors["positive"]:
        identifier = bytes.fromhex(case["id_hex"])
        for sentinel in sentinels:
            literal = reference.i105_encode(identifier, sentinel)
            # The sentinel changes only the sentinel length, never the version.
            version = reference.qr_version_m(len(literal.encode("utf-8")))
            assert version == case["qr_version_m"], (case["case_id"], sentinel)
            expected[case["case_id"], sentinel] = (literal, version)
        for sentinel, literal in case["i105"].items():
            assert expected[case["case_id"], sentinel][0] == literal
    found = {
        (symbol["case_id"], symbol["sentinel"]): (symbol["literal"], symbol["version"])
        for symbol in SYMBOLS
    }
    assert found == expected
    assert len(SYMBOLS) == len(expected) == 10 * len(sentinels)
    assert FIXTURE["error_correction"] == "M"
    assert FIXTURE["quiet_zone_modules"] == qr.QUIET_ZONE_MODULES
    # Every account class is present, the default ML-DSA-65 among the single keys.
    assert {case["class"] for case in vectors["positive"]} == {"single", "multisig", "protocol"}
    assert any(case["name"] == "single-ml-dsa-65" for case in vectors["positive"])


@pytest.mark.parametrize(
    "symbol", SYMBOLS, ids=[f"{symbol['case_id']}-{symbol['sentinel']}" for symbol in SYMBOLS]
)
def test_every_symbol_reads_back_to_the_exact_literal(symbol):
    read = qr.read_symbol(_modules(symbol))
    assert read.payload == symbol["literal"].encode("utf-8")
    assert read.payload.decode("utf-8") == symbol["literal"]
    assert len(read.payload) == symbol["utf8_bytes"]
    assert read.version == symbol["version"]
    assert read.level == "M"
    assert symbol["literal"].startswith(symbol["sentinel"])
    assert 65 <= len(symbol["literal"]) - len(symbol["sentinel"]) <= 66
    assert 5 <= read.version <= 10


def test_the_rendered_svg_reads_back_to_the_ml_dsa_literal():
    sample = FIXTURE["svg_sample"]
    symbol = _symbol(sample["case_id"], sample["sentinel"])
    assert qr.modules_from_svg(sample["svg"]) == _modules(symbol)
    read, problems = qr.check_round_trip(sample["svg"], symbol["literal"])
    assert problems == []
    assert read.payload == symbol["literal"].encode("utf-8")
    # The test's own rendering of the documented path format parses to the same matrix.
    assert _svg(_modules(symbol)) == sample["svg"]


def test_a_different_literal_is_reported():
    sample = FIXTURE["svg_sample"]
    other = _symbol("V1", "sora")["literal"]
    _, problems = qr.check_round_trip(sample["svg"], other)
    assert len(problems) == 1 and "not the literal's UTF-8 bytes" in problems[0]
    # A width-normalised literal is another byte string and is not accepted as equal.
    literal = _symbol(sample["case_id"], sample["sentinel"])["literal"]
    assert unicodedata.normalize("NFKC", literal) != literal
    _, problems = qr.check_round_trip(sample["svg"], unicodedata.normalize("NFKC", literal))
    assert problems


def test_every_single_module_change_is_refused():
    symbol = _symbol("V3", "sora")
    width = symbol["width"]
    for y in range(width):
        for x in range(width):
            modules = _modules(symbol) if (x, y) == (0, 0) else modules
            modules[y][x] = not modules[y][x]
            with pytest.raises(qr.QrReadError):
                qr.read_symbol(modules)
            modules[y][x] = not modules[y][x]
    assert qr.read_symbol(modules).payload == symbol["literal"].encode("utf-8")


def test_malformed_svg_documents_are_refused():
    symbol = _symbol("V5", "test")
    svg = _svg(_modules(symbol))
    assert qr.read_svg(svg).payload == symbol["literal"].encode("utf-8")
    total = symbol["width"] + 2 * qr.QUIET_ZONE_MODULES
    cases = {
        "no square view box": svg.replace(
            f'viewBox="0 0 {total} {total}"', f'viewBox="0 0 {total} 9"'
        ),
        "view box leaves": svg.replace(f"0 0 {total} {total}", "0 0 189 189"),
        "no module path": svg.replace("<path d=", "<path data="),
        "other than unit module squares": svg.replace("h1v1h-1z", "h2v1h-2z", 1),
        "lies in the quiet zone": svg.replace('<path d="', '<path d="M0,0h1v1h-1z'),
        "is drawn twice": svg.replace('<path d="', '<path d="M4,4h1v1h-1z'),
    }
    for message, document in cases.items():
        with pytest.raises(qr.QrReadError, match=message):
            qr.read_svg(document)
    with pytest.raises(qr.QrReadError, match="no QR Code version has width"):
        qr.read_symbol([[False] * 22 for _ in range(22)])
    with pytest.raises(qr.QrReadError, match="not square"):
        qr.read_symbol([[False] * 21 for _ in range(20)] + [[False] * 20])


def test_format_and_version_words_match_the_standard():
    # ISO/IEC 18004 annex C: level M with mask 5 is 100000011001110, and annex D: version 7
    # is 000111110010010100.
    assert qr.format_word("M", 5) == 0b100000011001110
    assert qr.version_word(7) == 0b000111110010010100
    assert len({qr.format_word(level, mask) for level in "LMQH" for mask in range(8)}) == 32
    # Annex E, table E.1.
    assert qr.alignment_positions(1) == []
    assert qr.alignment_positions(2) == [6, 18]
    assert qr.alignment_positions(7) == [6, 22, 38]
    assert qr.alignment_positions(32) == [6, 34, 60, 86, 112, 138]
    assert qr.alignment_positions(40) == [6, 30, 58, 86, 114, 142, 170]
    # Table 1: total codewords of versions 1, 7 and 40.
    assert [qr.raw_codeword_count(version) for version in (1, 7, 40)] == [26, 196, 3706]


@pytest.mark.parametrize("version,count", [(9, b"\x03"), (10, b"\x00\x03")])
def test_utf8_eci_and_byte_segment_are_the_entire_payload(version, count):
    body = "ア".encode("utf-8")
    segment = b"\x71\xa4" + count + body
    assert qr._account_segment(segment, version) == body
    assert qr._account_segment(segment + bytes.fromhex("00ec11ec"), version) == body
    for malformed in (
        b"\x40" + count + body,  # missing ECI
        b"\x71\x94" + count + body,  # another character set
        segment[:-1],
        segment[:-1] + b"\xff",
        segment + b"\x40",
        segment + b"\x00\x11",
    ):
        with pytest.raises(qr.QrReadError):
            qr._account_segment(malformed, version)


def test_block_tables_fill_every_version_exactly():
    # Level M data capacity in bytes for byte mode, versions 1 to 10 (ISO/IEC 18004 table 7).
    expected = [14, 26, 42, 62, 84, 106, 122, 152, 180, 213]
    capacities = []
    text_capacities = []
    for version in range(1, 41):
        for level in "LMQH":
            blocks = qr.ERROR_CORRECTION_BLOCKS[level][version]
            check = qr.ECC_CODEWORDS_PER_BLOCK[level][version]
            data = qr.raw_codeword_count(version) - blocks * check
            assert data > 0
            if level == "M" and version <= 10:
                count_bits = 8 if version <= 9 else 16
                capacities.append((data * 8 - 4 - count_bits) // 8)
                text_capacities.append((data * 8 - 16 - count_bits) // 8)
    assert capacities == expected
    assert text_capacities == [value - 1 for value in expected]


def test_endpoint_response_is_checked_against_its_own_fields():
    sample = FIXTURE["svg_sample"]
    symbol = _symbol(sample["case_id"], sample["sentinel"])
    body = {
        "canonical_id": symbol["literal"],
        "literal": symbol["literal"],
        "network_prefix": 753,
        "error_correction": "M",
        "modules": 192,
        "qr_version": symbol["version"],
        "svg": sample["svg"],
    }
    for key, invalid in (("literal", None), ("network_prefix", True), ("network_prefix", 65536),
                         ("modules", "192"), ("svg", []), ("qr_version", 7.0)):
        with pytest.raises(qr.QrReadError, match=key):
            qr.check_response({**body, key: invalid})
    for changes in (
        {"network_prefix": 369},
        {"modules": 193},
        {"svg": body["svg"].replace('width="192"', 'width="193"')},
        {"svg": body["svg"].replace("</svg>", '<rect width="192" height="192"/></svg>')},
    ):
        assert qr.check_response({**body, **changes})[1]
    read, problems = qr.check_response(body)
    assert problems == [] and read.version == symbol["version"]
    with pytest.raises(qr.QrReadError, match="unexpected"):
        qr.check_response({**body, "address_format": "i105"})
    with pytest.raises(qr.QrReadError, match="duplicate"):
        qr.parse_response(b'{"modules":192,"modules":192}')
    _, problems = qr.check_response({**body, "qr_version": symbol["version"] + 1})
    assert any("the response says" in problem for problem in problems)
    _, problems = qr.check_response({**body, "error_correction": "H"})
    assert any("level M" in problem for problem in problems)
    other = _symbol("V1", "sora")["literal"]
    _, problems = qr.check_response({**body, "literal": other, "canonical_id": other})
    assert any("not the literal's UTF-8 bytes" in problem for problem in problems)
    _, problems = qr.check_response({**body, "canonical_id": other})
    assert problems == ["the literal is not the canonical account ID"]


def test_command_line_reports_success_and_failure(tmp_path, capsys):
    sample = FIXTURE["svg_sample"]
    symbol = _symbol(sample["case_id"], sample["sentinel"])
    svg = tmp_path / "account.svg"
    svg.write_text(sample["svg"], encoding="utf-8")
    assert qr.main(["--svg", str(svg), "--expect", symbol["literal"]]) == 0
    out = capsys.readouterr().out
    assert out.startswith(f"ok: version {symbol['version']}, level M, mask ")
    assert f"{symbol['utf8_bytes']} UTF-8 bytes, {len(symbol['literal'])} characters" in out

    assert qr.main(["--svg", str(svg), "--expect", symbol["literal"] + "1"]) == 1
    assert "FAIL: the symbol carries" in capsys.readouterr().err

    svg.write_text(sample["svg"].replace("h1v1h-1z", "", 1), encoding="utf-8")
    assert qr.main(["--svg", str(svg), "--expect", symbol["literal"]]) == 1
    assert capsys.readouterr().err.startswith("FAIL: ")

    response = tmp_path / "response.json"
    response.write_text(
        json.dumps(
            {
                "canonical_id": symbol["literal"],
                "literal": symbol["literal"],
                "error_correction": "M",
                "modules": 192,
                "network_prefix": 753,
                "qr_version": symbol["version"],
                "svg": sample["svg"],
            }
        ),
        encoding="utf-8",
    )
    assert qr.main(["--response", str(response)]) == 0
    assert capsys.readouterr().out.startswith("ok: ")


def test_fetch_asks_the_account_qr_route(monkeypatch):
    sample = FIXTURE["svg_sample"]
    symbol = _symbol(sample["case_id"], sample["sentinel"])
    seen = {}

    class Response:
        def __enter__(self):
            return self

        def __exit__(self, *_):
            return False

        def read(self):
            return json.dumps({"literal": symbol["literal"]}).encode("utf-8")

    def urlopen(request, timeout):
        seen["url"] = request.full_url
        seen["timeout"] = timeout
        return Response()

    monkeypatch.setattr(qr.urllib.request, "urlopen", urlopen)
    body = qr.fetch_response("http://127.0.0.1:8080/", symbol["literal"], 3.0)
    assert body == {"literal": symbol["literal"]}
    assert seen["timeout"] == 3.0
    prefix = "http://127.0.0.1:8080/v1/explorer/accounts/"
    assert seen["url"].startswith(prefix) and seen["url"].endswith("/qr")
    quoted = seen["url"][len(prefix):-len("/qr")]
    assert qr.urllib.parse.unquote(quoted) == symbol["literal"]
    assert quoted.isascii()


def test_an_http_refusal_is_reported_with_its_status_and_body(monkeypatch, capsys):
    literal = _symbol("V1", "sora")["literal"]
    refusal = (
        '{"code":"query_validation_failed","message":"failed to render account QR: '
        'payload of 4431 bytes does not fit in a QR Code"}'
    )

    def urlopen(request, timeout):
        raise qr.urllib.error.HTTPError(
            request.full_url, 400, "Bad Request", {}, io.BytesIO(refusal.encode("utf-8"))
        )

    monkeypatch.setattr(qr.urllib.request, "urlopen", urlopen)
    assert qr.main(["--torii", "http://127.0.0.1:8080", "--account", literal]) == 1
    captured = capsys.readouterr()
    assert captured.out == ""
    assert captured.err == f"FAIL: the node answered HTTP 400: {refusal}\n"
