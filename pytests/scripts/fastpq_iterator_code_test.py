"""Validate the exact object and provider images for the library iterator."""

import importlib
import os
from pathlib import Path

import pytest


@pytest.fixture(scope="module")
def code():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_iterator_code")


def test_identity(code):
    assert len(set(code.NAMES)) == 3
    assert [w[3] for w in code.WINDOWS] == [26, 42, 4]
    assert code.TARGET.is_file()
    for name in (*code.NAMES, code.PANIC):
        assert code.TARGET.read_text().count(f'"{name}"') == 1


@pytest.fixture(scope="module")
def images(code, tmp_path_factory):
    libs = os.getenv("FASTPQ_ITERATOR_AHO"), os.getenv("FASTPQ_ITERATOR_BIGINT")
    if not all(libs):
        pytest.skip("set FASTPQ_ITERATOR_AHO and FASTPQ_ITERATOR_BIGINT")
    objects = code.members(Path(libs[0]), code.NAMES[:2]) + code.members(Path(libs[1]), code.NAMES[2:])
    return objects, code.build(objects, tmp_path_factory.mktemp("library"))


def test_capture(code, images):
    code.check(*images, code.TARGET.read_text())


def test_stale_source(code, images):
    text = code.TARGET.read_text()
    for old in (*code.NAMES, code.PANIC, "def sliceObject", "def nextText", "def derefObject"):
        with pytest.raises(ValueError, match="stale Lean"):
            code.check(*images, text.replace(old, old + "_"))


@pytest.mark.parametrize("word", range(72))
def test_changed_instruction(code, images, word):
    objects, linked = images
    changed = bytearray(linked)
    changed[1456 + 4 * word] ^= 1
    with pytest.raises(ValueError, match="changed provider code"):
        code.capture(objects, bytes(changed))


@pytest.mark.parametrize("entry", range(4))
def test_relocation(code, images, entry):
    objects, linked = images
    middle = bytearray(objects[1])
    middle[code.RELOCS[entry][0]] ^= 1
    with pytest.raises(ValueError):
        code.capture([objects[0], bytes(middle), objects[2]], linked)


def test_wrong_definition(code, images):
    objects, linked = images
    with pytest.raises(ValueError, match="symbol or extent"):
        code.capture(list(reversed(objects)), linked)


def test_missing_member(code):
    lib = os.getenv("FASTPQ_ITERATOR_BIGINT")
    if not lib:
        pytest.skip("set FASTPQ_ITERATOR_BIGINT")
    with pytest.raises(ValueError, match="missing provider"):
        code.members(Path(lib), ("__not_a_provider",))
