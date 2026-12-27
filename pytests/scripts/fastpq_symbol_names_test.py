"""Compare both SymbolNames.lean tables with FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE."""

import ast
import os
from pathlib import Path
import struct
import subprocess

import pytest


SECURITY = Path(__file__).resolve().parents[2] / "formal/lean/Fastpq/Security"


def table(module, name):
    source = (SECURITY / f"{module}.lean").read_text(encoding="utf-8")
    body = source.split(f"def {name} :", 1)[1].split(":=", 1)[1].split("\n\n", 1)[0]
    return ast.literal_eval(body.strip())


def slices(kind):
    entries = table("SymbolNames", kind + "Names")
    assert len(entries) == len({off for off, _, _ in entries}) == 24
    return {off: packed.to_bytes(width, "big") for off, width, packed in entries}


def test_both_tables_encode_the_exact_terminated_labels():
    original, linked = slices("object"), slices("bundle")
    rows = table("RelocationBytes", "names")
    assert set(original) == {row[0] for row in rows}
    assert set(linked) == {row[2] for row in rows}
    for old, _, new, name in rows:
        assert original[old] == linked[new] == name.encode("ascii") + b"\0"
        assert name and "\0" not in name


def read_image(path):
    if not path.endswith(".rlib"):
        return Path(path).read_bytes()
    members = subprocess.check_output(["ar", "-t", path], text=True).splitlines()
    (unit,) = [member for member in members if member.endswith(".o")]
    return subprocess.check_output(["ar", "-p", path, unit])


def selected_names(data, kind):
    """Follow the actual nlist string offsets and stop at the first NUL."""
    count = struct.unpack_from("<I", data, 16)[0]
    pos, tables = 32, []
    for _ in range(count):
        command, length = struct.unpack_from("<II", data, pos)
        if command == 2:
            tables.append(struct.unpack_from("<4I", data, pos + 8))
        pos += length
    ((start, count, strings, size),) = tables
    assert strings + size <= len(data)
    result = {}
    for loc, _ in table("RelocationBytes", kind + "Symbols"):
        assert start <= loc < start + 16 * count and (loc - start) % 16 == 0
        off = strings + struct.unpack_from("<I", data, loc)[0]
        stop = data.index(b"\0", off, strings + size)
        assert off not in result
        result[off] = data[off:stop + 1]
    return result


@pytest.mark.parametrize("kind,key", [("object", "FASTPQ_TEST_RLIB"), ("bundle", "FASTPQ_TEST_BUNDLE")])
def test_image_names_and_embedded_nul(kind, key):
    path = os.getenv(key)
    if not path:
        pytest.skip(f"set {key} to replay the {kind} string table")
    data = bytearray(read_image(path))
    expected = slices(kind)
    assert selected_names(data, kind) == expected
    for off, raw in expected.items():
        middle = off + len(raw) // 2
        data[middle] = 0
        assert selected_names(data, kind) != expected
        data[middle] = raw[len(raw) // 2]
