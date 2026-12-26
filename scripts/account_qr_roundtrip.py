#!/usr/bin/env python3
"""Decode the account QR code that Torii renders and compare it with the I105 literal.

`specs/account_id_commitment.md` section 8 makes the I105 literal, encoded as UTF-8 in byte
mode, the QR payload of every account class. Torii renders that code with the in-tree encoder
(`crates/iroha_torii_shared/src/qr.rs`); this script is the independent reading side. It takes
the SVG document that `GET /v1/explorer/accounts/{account_id}/qr` returns, rebuilds the module
matrix, and reads the symbol by the rules of ISO/IEC 18004: format information, mask removal,
codeword placement, block de-interleaving, a Reed-Solomon syndrome check of every block,
the UTF-8 ECI and a single byte segment. The reader rejects any damage.

Usage:
    account_qr_roundtrip.py --svg FILE --expect LITERAL
    account_qr_roundtrip.py --response FILE          # the endpoint's JSON body
    account_qr_roundtrip.py --torii URL --account LITERAL

The exit status is 0 when the decoded bytes equal the UTF-8 bytes of the literal, and 1
otherwise, including when the node answers with an HTTP error, whose status and body are
reported (for example an account whose literal no QR Code can carry). The standard library is
the only dependency.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import urllib.error
import urllib.parse
import urllib.request
from dataclasses import dataclass
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
if str(SCRIPTS) not in sys.path:
    sys.path.insert(0, str(SCRIPTS))

import account_id_commitment_vectors as reference  # noqa: E402

QUIET_ZONE_MODULES = 4
LEVELS = "LMQH"
# The two format-information level bits, by level, in ISO/IEC 18004 table 12 order.
LEVEL_FORMAT_BITS = {"L": 1, "M": 0, "Q": 3, "H": 2}

# ISO/IEC 18004 table 9: error-correction codewords per block, by level and version.
ECC_CODEWORDS_PER_BLOCK = {
    "L": [0, 7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28, 28,
          28, 30, 30, 26, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
    "M": [0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26,
          28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28],
    "Q": [0, 13, 22, 18, 26, 18, 24, 18, 22, 20, 24, 28, 26, 24, 20, 30, 24, 28, 28, 26, 30, 28,
          30, 30, 30, 30, 28, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
    "H": [0, 17, 28, 22, 16, 22, 28, 26, 26, 24, 28, 24, 28, 22, 24, 24, 30, 28, 28, 26, 28, 30,
          24, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30, 30],
}
# ISO/IEC 18004 table 9: number of error-correction blocks, by level and version.
ERROR_CORRECTION_BLOCKS = {
    "L": [0, 1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8, 8, 9, 9, 10, 12, 12, 12,
          13, 14, 15, 16, 17, 18, 19, 19, 20, 21, 22, 24, 25],
    "M": [0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20,
          21, 23, 25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49],
    "Q": [0, 1, 1, 2, 2, 4, 4, 6, 6, 8, 8, 8, 10, 12, 16, 12, 17, 16, 18, 21, 20, 23, 23, 25, 27,
          29, 34, 34, 35, 38, 40, 43, 45, 48, 51, 53, 56, 59, 62, 65, 68],
    "H": [0, 1, 1, 2, 4, 4, 4, 5, 6, 8, 8, 11, 11, 16, 16, 18, 16, 19, 21, 25, 25, 25, 34, 30,
          32, 35, 37, 40, 42, 45, 48, 51, 54, 57, 60, 63, 66, 70, 74, 77, 81],
}

MASKS = (
    lambda x, y: (x + y) % 2 == 0,
    lambda x, y: y % 2 == 0,
    lambda x, y: x % 3 == 0,
    lambda x, y: (x + y) % 3 == 0,
    lambda x, y: (x // 3 + y // 2) % 2 == 0,
    lambda x, y: x * y % 2 + x * y % 3 == 0,
    lambda x, y: (x * y % 2 + x * y % 3) % 2 == 0,
    lambda x, y: ((x + y) % 2 + x * y % 3) % 2 == 0,
)

_SVG_VIEW_BOX = re.compile(r'viewBox="0 0 ([0-9]{1,3}) ([0-9]{1,3})"')
_SVG_PATH = re.compile(r'<path d="([^"]*)"')
_SVG_MODULE = re.compile(r"M([0-9]{1,3}),([0-9]{1,3})h1v1h-1z")
_ACCOUNT_SVG = re.compile(
    r'<svg xmlns="http://www\.w3\.org/2000/svg" width="192" height="192" '
    r'viewBox="0 0 [0-9]+ [0-9]+" shape-rendering="crispEdges">'
    r'<rect width="100%" height="100%" fill="#FFFFFF"/><path d="[^"]*" fill="#000000"/></svg>'
)
RESPONSE_FIELDS = {
    "canonical_id": str, "literal": str, "network_prefix": int, "error_correction": str,
    "modules": int, "qr_version": int, "svg": str,
}


def sentinel_for(network_prefix: int) -> str:
    """Return the exact I105 sentinel for a chain discriminant."""
    return {753: "sora", 369: "test", 0: "dev"}.get(network_prefix, f"n{network_prefix}")


class QrReadError(ValueError):
    """The input is not an exactly valid byte-mode QR Code symbol."""


def parse_response(raw: bytes) -> dict:
    """Read a response without silently overwriting repeated fields."""
    def unique(pairs: list[tuple[str, object]]) -> dict:
        record = dict(pairs)
        if len(record) != len(pairs):
            raise QrReadError("duplicate account QR response field")
        return record

    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique)


@dataclass(frozen=True)
class Symbol:
    """What a symbol says about itself, and the bytes it carries."""

    version: int
    level: str
    mask: int
    payload: bytes


def modules_from_svg(svg: str) -> list[list[bool]]:
    """Rebuild the module matrix from the SVG document the in-tree encoder renders.

    The document has a square view box that includes a four-module quiet zone, and one path of
    unit squares, `M{x},{y}h1v1h-1z`, one for each dark module.
    """
    view_box = _SVG_VIEW_BOX.search(svg)
    if view_box is None or view_box.group(1) != view_box.group(2):
        raise QrReadError("the SVG has no square view box")
    width = int(view_box.group(1)) - 2 * QUIET_ZONE_MODULES
    path = _SVG_PATH.search(svg)
    if path is None:
        raise QrReadError("the SVG has no module path")
    data = path.group(1)
    squares = _SVG_MODULE.findall(data)
    if "".join(f"M{x},{y}h1v1h-1z" for x, y in squares) != data:
        raise QrReadError("the SVG path holds something other than unit module squares")
    if not 21 <= width <= 177 or (width - 17) % 4:
        raise QrReadError(f"the SVG view box leaves a symbol of width {width}")
    modules = [[False] * width for _ in range(width)]
    for column, row in squares:
        x = int(column) - QUIET_ZONE_MODULES
        y = int(row) - QUIET_ZONE_MODULES
        if not (0 <= x < width and 0 <= y < width):
            raise QrReadError(f"module ({column}, {row}) lies in the quiet zone")
        if modules[y][x]:
            raise QrReadError(f"module ({column}, {row}) is drawn twice")
        modules[y][x] = True
    return modules


def alignment_positions(version: int) -> list[int]:
    """Centre coordinates of the alignment patterns (ISO/IEC 18004 annex E)."""
    if version == 1:
        return []
    count = version // 7 + 2
    step = 26 if version == 32 else (version * 4 + count * 2 + 1) // (count * 2 - 2) * 2
    width = version * 4 + 17
    return [6] + sorted(width - 7 - index * step for index in range(count - 1))


def raw_codeword_count(version: int) -> int:
    """Codewords, data and error correction together, that a version holds."""
    modules = (16 * version + 128) * version + 64
    if version >= 2:
        count = version // 7 + 2
        modules -= (25 * count - 10) * count - 55
        if version >= 7:
            modules -= 36
    return modules // 8


def _bch_remainder(value: int, value_bits: int, generator: int, check_bits: int) -> int:
    remainder = value << check_bits
    for shift in range(value_bits - 1, -1, -1):
        if remainder >> (shift + check_bits) & 1:
            remainder ^= generator << shift
    return remainder


def format_word(level: str, mask: int) -> int:
    """The 15-bit format information for a level and a mask, with its fixed mask applied."""
    data = LEVEL_FORMAT_BITS[level] << 3 | mask
    return (data << 10 | _bch_remainder(data, 5, 0x537, 10)) ^ 0x5412


def version_word(version: int) -> int:
    """The 18-bit version information of versions 7 to 40."""
    return version << 12 | _bch_remainder(version, 6, 0x1F25, 12)


def _function_modules(version: int) -> list[list[bool]]:
    width = version * 4 + 17
    function = [[False] * width for _ in range(width)]

    def reserve(left: int, top: int, columns: int, rows: int) -> None:
        for y in range(top, top + rows):
            for x in range(left, left + columns):
                function[y][x] = True

    # Finder patterns with their separators, and the format information beside them.
    reserve(0, 0, 9, 9)
    reserve(width - 8, 0, 8, 9)
    reserve(0, width - 8, 9, 8)
    # Timing patterns.
    reserve(6, 0, 1, width)
    reserve(0, 6, width, 1)
    centres = alignment_positions(version)
    last = len(centres) - 1
    for row, centre_y in enumerate(centres):
        for column, centre_x in enumerate(centres):
            if (column, row) in ((0, 0), (last, 0), (0, last)):
                continue
            reserve(centre_x - 2, centre_y - 2, 5, 5)
    if version >= 7:
        reserve(width - 11, 0, 3, 6)
        reserve(0, width - 11, 6, 3)
    return function


def _expect_fixed_patterns(modules: list[list[bool]], version: int) -> None:
    width = len(modules)
    for left, top in ((0, 0), (width - 7, 0), (0, width - 7)):
        for dy in range(-1, 8):
            for dx in range(-1, 8):
                x, y = left + dx, top + dy
                if not (0 <= x < width and 0 <= y < width):
                    continue
                ring = max(abs(dx - 3), abs(dy - 3))
                if modules[y][x] != (ring in (0, 1, 3)):
                    raise QrReadError(f"finder pattern module ({x}, {y}) is wrong")
    for index in range(8, width - 8):
        if modules[6][index] != (index % 2 == 0) or modules[index][6] != (index % 2 == 0):
            raise QrReadError(f"timing pattern module {index} is wrong")
    centres = alignment_positions(version)
    last = len(centres) - 1
    for row, centre_y in enumerate(centres):
        for column, centre_x in enumerate(centres):
            if (column, row) in ((0, 0), (last, 0), (0, last)):
                continue
            for dy in range(-2, 3):
                for dx in range(-2, 3):
                    if modules[centre_y + dy][centre_x + dx] != (max(abs(dx), abs(dy)) != 1):
                        raise QrReadError(
                            f"alignment pattern at ({centre_x}, {centre_y}) is wrong"
                        )
    if not modules[width - 8][8]:
        raise QrReadError("the dark module is light")


def _read_format(modules: list[list[bool]]) -> tuple[str, int]:
    width = len(modules)
    first = 0
    for index in range(6):
        first |= modules[index][8] << index
    first |= modules[7][8] << 6 | modules[8][8] << 7 | modules[8][7] << 8
    for index in range(9, 15):
        first |= modules[8][14 - index] << index
    second = 0
    for index in range(8):
        second |= modules[8][width - 1 - index] << index
    for index in range(8, 15):
        second |= modules[width - 15 + index][8] << index
    if first != second:
        raise QrReadError("the two copies of the format information differ")
    for level in LEVELS:
        for mask in range(8):
            if format_word(level, mask) == first:
                return level, mask
    raise QrReadError(f"format information {first:#06x} is not a valid code word")


def _expect_version(modules: list[list[bool]], version: int) -> None:
    if version < 7:
        return
    width = len(modules)
    word = version_word(version)
    for index in range(18):
        bit = bool(word >> index & 1)
        a, b = width - 11 + index % 3, index // 3
        if modules[b][a] != bit or modules[a][b] != bit:
            raise QrReadError("the version information does not match the symbol's size")


_EXP = [0] * 510
_LOG = [0] * 256
_value = 1
for _power in range(255):
    _EXP[_power] = _EXP[_power + 255] = _value
    _LOG[_value] = _power
    _value <<= 1
    if _value & 0x100:
        _value ^= 0x11D


def _syndromes_are_zero(block: list[int], check_codewords: int) -> bool:
    """Whether a block is a code word of the Reed-Solomon code with roots 2^0 .. 2^(n-1)."""
    for root in range(check_codewords):
        value = 0
        for codeword in block:
            value = (_EXP[_LOG[value] + root] if value else 0) ^ codeword
        if value:
            return False
    return True


def read_symbol(modules: list[list[bool]]) -> Symbol:
    """Read an undamaged byte-mode QR Code symbol from its module matrix."""
    width = len(modules)
    if any(len(row) != width for row in modules):
        raise QrReadError("the module matrix is not square")
    if width < 21 or width > 177 or (width - 17) % 4:
        raise QrReadError(f"no QR Code version has width {width}")
    version = (width - 17) // 4
    _expect_fixed_patterns(modules, version)
    _expect_version(modules, version)
    level, mask = _read_format(modules)
    function = _function_modules(version)
    in_mask = MASKS[mask]

    bits: list[int] = []
    right = width - 1
    while right >= 1:
        if right == 6:
            right = 5
        upward = (right + 1) & 2 == 0
        for step in range(width):
            y = width - 1 - step if upward else step
            for x in (right, right - 1):
                if not function[y][x]:
                    bits.append(modules[y][x] ^ in_mask(x, y))
        right -= 2

    raw = raw_codeword_count(version)
    if len(bits) // 8 != raw:
        raise QrReadError("the data region does not have the size of its version")
    if any(bits[raw * 8:]):
        raise QrReadError("a remainder bit is set")
    codewords = [
        int("".join(str(int(bit)) for bit in bits[start:start + 8]), 2)
        for start in range(0, raw * 8, 8)
    ]

    blocks = ERROR_CORRECTION_BLOCKS[level][version]
    check = ECC_CODEWORDS_PER_BLOCK[level][version]
    short_blocks = blocks - raw % blocks
    short_length = raw // blocks
    data_lengths = [
        short_length - check + (0 if index < short_blocks else 1) for index in range(blocks)
    ]
    data = [[] for _ in range(blocks)]
    checks = [[] for _ in range(blocks)]
    stream = iter(codewords)
    for position in range(short_length - check + 1):
        for index in range(blocks):
            if position < data_lengths[index]:
                data[index].append(next(stream))
    for _ in range(check):
        for index in range(blocks):
            checks[index].append(next(stream))
    for index in range(blocks):
        if not _syndromes_are_zero(data[index] + checks[index], check):
            raise QrReadError(f"error-correction block {index} is not a code word")

    words = bytes(codeword for block in data for codeword in block)
    return Symbol(version=version, level=level, mask=mask, payload=_account_segment(words, version))


def _account_segment(words: bytes, version: int) -> bytes:
    """Read the sole text segment and verify the remainder of the data region."""
    # ECI mode 0111, assignment 26, byte mode 0100. This makes the count byte-aligned.
    start = 3 if version <= 9 else 4
    if words[:2] != b"\x71\xa4" or len(words) < start:
        raise QrReadError("expected UTF-8 ECI followed by a byte segment")
    end = start + int.from_bytes(words[2:start], "big")
    if end > len(words):
        raise QrReadError("byte segment exceeds the symbol")
    # If any room remains the terminator and byte alignment fill a zero byte.
    if end < len(words) and (words[end] != 0 or any(
        byte != (0xEC, 0x11)[index % 2] for index, byte in enumerate(words[end + 1:])
    )):
        raise QrReadError("unexpected additional segment or invalid padding")
    payload = words[start:end]
    try:
        payload.decode("utf-8")
    except UnicodeDecodeError as error:
        raise QrReadError("invalid UTF-8 payload") from error
    return payload


def read_svg(svg: str) -> Symbol:
    """Read the symbol in an SVG document of the in-tree encoder."""
    return read_symbol(modules_from_svg(svg))


def check_round_trip(svg: str, literal: str) -> tuple[Symbol, list[str]]:
    """Decode `svg` and list every way it fails to carry exactly `literal`."""
    symbol = read_svg(svg)
    problems = []
    if symbol.payload != literal.encode("utf-8"):
        problems.append(
            f"the symbol carries {symbol.payload!r}, not the literal's UTF-8 bytes"
        )
    return symbol, problems


def check_response(body: dict) -> tuple[Symbol, list[str]]:
    """Check the JSON body of `GET /v1/explorer/accounts/{account_id}/qr`."""
    if not isinstance(body, dict):
        raise QrReadError("expected a response object")
    for key, kind in RESPONSE_FIELDS.items():
        if type(body.get(key)) is not kind:
            raise QrReadError(f"missing or invalid {key}")
    if body.keys() != RESPONSE_FIELDS.keys():
        raise QrReadError("unexpected account QR fields")
    if not 0 <= body["network_prefix"] <= 65535:
        raise QrReadError("invalid network_prefix")
    literal = body["literal"]
    try:
        symbol, problems = check_round_trip(body["svg"], literal)
    except UnicodeEncodeError as error:
        raise QrReadError("invalid Unicode in account literal") from error
    if body["modules"] != 192 or not _ACCOUNT_SVG.fullmatch(body["svg"]):
        problems.append("expected the 192-pixel account SVG with one black path on white")
    sentinel = sentinel_for(body["network_prefix"])
    if not 67 <= len(literal) <= 72:
        problems.append("invalid I105 commitment length")
    elif not literal.startswith(sentinel):
        problems.append(f"the literal does not start with the sentinel {sentinel!r}")
    else:
        try:
            identifier = reference.i105_decode(literal, sentinel)
        except (reference.IdError, KeyError, ValueError):
            problems.append(f"invalid I105 commitment for sentinel {sentinel!r}")
        else:
            if reference.i105_encode(identifier, sentinel) != literal:
                problems.append("noncanonical I105 commitment")
    if body["canonical_id"] != literal:
        problems.append("the literal is not the canonical account ID")
    if symbol.version != body["qr_version"]:
        problems.append(
            f"the symbol has version {symbol.version}, the response says {body['qr_version']}"
        )
    if symbol.level != body["error_correction"]:
        problems.append(
            f"the symbol has level {symbol.level}, the response says {body['error_correction']}"
        )
    if body["error_correction"] != "M":
        problems.append(f"the response says level {body['error_correction']!r}, not M")
    if symbol.level != "M":
        problems.append(f"the symbol has level {symbol.level}, not M")
    elif symbol.version != reference.qr_version_m(len(symbol.payload)):
        problems.append("the symbol is not the smallest level M version for UTF-8 ECI")
    return symbol, problems


def fetch_response(torii: str, account: str, timeout: float) -> dict:
    """Ask a Torii root for the QR code of an account."""
    url = f"{torii.rstrip('/')}/v1/explorer/accounts/{urllib.parse.quote(account, safe='')}/qr"
    request = urllib.request.Request(url, headers={"Accept": "application/json"})
    with urllib.request.urlopen(request, timeout=timeout) as response:  # noqa: S310
        return parse_response(response.read())


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n", 1)[0])
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--svg", help="SVG document to decode ('-' reads standard input)")
    source.add_argument("--response", help="JSON body of the account QR endpoint")
    source.add_argument("--torii", help="Torii root URL to fetch the account QR code from")
    parser.add_argument("--expect", help="literal the SVG must carry (with --svg)")
    parser.add_argument("--account", help="canonical I105 account ID (with --torii)")
    parser.add_argument("--timeout", type=float, default=10.0, help="fetch timeout in seconds")
    args = parser.parse_args(argv)
    try:
        if args.svg is not None:
            if args.expect is None:
                parser.error("--svg needs --expect")
            svg = sys.stdin.read() if args.svg == "-" else open(args.svg, encoding="utf-8").read()
            symbol, problems = check_round_trip(svg, args.expect)
            literal = args.expect
        else:
            if args.response is not None:
                body = parse_response(Path(args.response).read_bytes())
            else:
                if args.account is None:
                    parser.error("--torii needs --account")
                try:
                    body = fetch_response(args.torii, args.account, args.timeout)
                except urllib.error.HTTPError as error:
                    detail = error.read().decode("utf-8", errors="replace").strip()
                    print(f"FAIL: the node answered HTTP {error.code}: {detail}", file=sys.stderr)
                    return 1
                if not isinstance(body, dict):
                    raise QrReadError("expected a response object")
                if body.get("literal") != args.account:
                    print(f"FAIL: the node answered for {body.get('literal')!r}", file=sys.stderr)
                    return 1
            symbol, problems = check_response(body)
            literal = body["literal"]
    except (QrReadError, json.JSONDecodeError, UnicodeDecodeError) as error:
        print(f"FAIL: {error}", file=sys.stderr)
        return 1
    for problem in problems:
        print(f"FAIL: {problem}", file=sys.stderr)
    if problems:
        return 1
    print(
        f"ok: version {symbol.version}, level {symbol.level}, mask {symbol.mask}, "
        f"{len(symbol.payload)} UTF-8 bytes, {len(literal)} characters"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
