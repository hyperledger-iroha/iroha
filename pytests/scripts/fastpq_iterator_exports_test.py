"""Provider export-trie behavior and mutation controls on the linked image."""
import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def trie():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_iterator_exports")


def test_regular_symbol(trie):
    # Root with one edge and a two-byte relative image address.
    assert trie.exports(b"\x00\x01x\x00\x05\x03\x00\x98\x0c\x00") == {"x": 1560}


def test_internal_terminal(trie):
    # Both a and ab are exported. The child pointer uses the table origin.
    data = b"\x00\x01a\x00\x05\x02\x00\x01\x01b\x00\x0c\x02\x00\x02\x00"
    assert trie.exports(data) == {"a": 1, "ab": 2}


@pytest.mark.parametrize("bad", [
    b"", b"\x80", b"\x00", b"\x00\x01x", b"\x00\x01x\x00",
    b"\x00\x01x\x00\x00", b"\x00\x01x\x00\x7f",
    b"\x00\x01\x00\x04\x00\x00",
    b"\x00\x01\x80\x00\x05\x00\x00",
    b"\x00\x02x\x00\x08x\x00\x0a\x00\x00\x00\x00",
    b"\x00\x01x\x00\x05\x02\x00\x01",
    b"\x00\x01x\x00\x05\x03\x00\x01\x00\x00",
])
def test_malformed(trie, bad):
    with pytest.raises(ValueError):
        trie.exports(bad)


@pytest.mark.parametrize("flag", [1, 2, 4, 8, 16])
def test_only_regular_exports(trie, flag):
    with pytest.raises(ValueError, match="invalid regular terminal"):
        trie.exports(b"\x00\x01x\x00\x05\x02" + bytes([flag, 42, 0]))


@pytest.fixture(scope="module")
def binary():
    path = os.getenv("FASTPQ_ITERATOR_PROVIDER")
    if not path:
        pytest.skip("set FASTPQ_ITERATOR_PROVIDER to the separately linked arm64 provider")
    return Path(path).read_bytes()


def test_capture(trie, binary):
    trie.check(binary, trie.TARGET.read_text())
    assert trie.exports(binary[49272:49784]) == dict(zip(trie.provider.NAMES, [1456, 1560, 1728]))


def test_rebuild(trie):
    libs = os.getenv("FASTPQ_ITERATOR_AHO"), os.getenv("FASTPQ_ITERATOR_BIGINT")
    if not all(libs):
        pytest.skip("set FASTPQ_ITERATOR_AHO and FASTPQ_ITERATOR_BIGINT")
    image = trie.rebuild(*map(Path, libs))
    trie.check(image, trie.TARGET.read_text())
    if path := os.getenv("FASTPQ_ITERATOR_PROVIDER"):
        assert image == Path(path).read_bytes()


def test_stale_lean_input(trie, binary):
    with pytest.raises(ValueError, match="stale Lean"):
        trie.check(binary, trie.TARGET.read_text().replace("def trieBytes", "def unrelated"))


@pytest.mark.parametrize("pos", [
    0, 4, 12, 16, 20, 36, 92, 104, 136, 144, 152, 588, 820, 1048, 1088, 1108,
    1120, 1124, 1160, 1164, 1396, 1456, 1560, 1728, 1743,
    49272, 49273, 49274, 49282, 49283, 49287, 49288, 49289, 49294,
    49299, 49303, 49304, 49505, 49776, 49783,
])
def test_mutation(trie, binary, pos):
    changed = bytearray(binary)
    changed[pos] ^= 1
    with pytest.raises(ValueError):
        trie.check(bytes(changed), trie.TARGET.read_text())
