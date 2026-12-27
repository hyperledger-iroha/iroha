"""Exercise the pinned rustdoc extraction and detect drift on both sides."""

import importlib
from pathlib import Path
import shutil
import subprocess
import sys

import pytest


@pytest.fixture(scope="module")
def tool():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_iterator_source")


@pytest.fixture(scope="module")
def code(tool):
    if not shutil.which("rustc") or tool.RUST not in subprocess.check_output(["rustc", "-Vv"], text=True):
        pytest.skip("the source replay requires rustc 1.99.1")
    try:
        return tool.sources()
    except FileNotFoundError:
        pytest.skip("the source replay requires the rust-docs component")


def test_listing(tool):
    text = '<code><a href=#90 id=90>90</a><span>fn</span> x&lt;T&gt;(s: &amp;T) {}</code>'
    assert tool.rustdoc(text) == "fn x<T>(s: &T) {}"
    for page in ("", text + text):
        with pytest.raises(ValueError, match="single rustdoc"):
            tool.rustdoc(page)


def test_body(tool):
    text = "fn x() {\n  // test\n  self.inner.ptr()\n}\n"
    assert tool.body(text, 1, 4) == "    self .inner .ptr()"
    for bad in (text[:-3], text.replace("ptr()", "ptr!(@)")):
        with pytest.raises(ValueError):
            tool.body(bad, 1, 4)


def test_unpinned_rustc(tool, monkeypatch):
    monkeypatch.setattr(subprocess, "check_output", lambda *_a, **_k: "commit-hash: wrong")
    with pytest.raises(ValueError, match="pinned rustc"):
        tool.sources()


def test_immutable_path(tool, code):
    generated = tool.fragments(code)
    assert len(tool.VEC) == 10
    assert "T::IS_ZST" in generated["next"]
    assert "Some({ptr} .as_ref())" in generated["next"]
    assert "*const T, NonNull<T>" in generated["next"]
    assert "self .iter .next()?" in generated["next"]
    assert "self .count += 1;" in generated["next"]
    assert "self .pointer .cast()" in generated["vec"]
    tool.check(tool.TARGET.read_text(), code)


@pytest.mark.parametrize("path,part", [
    ("core/slice/iter", "as_ref, each_ref"),
    ("core/slice/iter/macros", "self.ptr = ptr.add(1);"),
    ("core/iter/adapters/enumerate", "#[rustc_inherit_overflow_checks]"),
    ("alloc/vec/mod", "self.as_ptr(), self.len"),
    ("alloc/raw_vec/mod", "self.inner.ptr()"),
    ("core/ptr/non_null", "intrinsics::offset(self.as_ptr(), count)"),
    ("core/ptr/unique", "self.pointer.cast()"),
])
def test_full_file_drift(tool, code, path, part):
    assert part in code[path]
    with pytest.raises(ValueError, match="pinned Rust source"):
        tool.fragments({**code, path: code[path].replace(part, part + " ")})


@pytest.mark.parametrize("fragment", [
    "ptr .add(1)", "return None;", "self .iter .next()?", "let i = self .count;",
    "self .count += 1;", "Some((i, a))", "self .buf .ptr()", "self .inner .ptr()",
    "self .non_null::<T>() .as_ptr()", "self .as_ptr(), self .len", "self .as_slice()",
])
def test_lean_drift(tool, code, fragment):
    text = tool.TARGET.read_text()
    assert fragment in text
    with pytest.raises(ValueError, match="stale iterator"):
        tool.check(text.replace(fragment, fragment + " "), code)


def test_boundaries_and_cli(tool, code, monkeypatch):
    text = tool.TARGET.read_text()
    for marker in ("-- BEGIN iterator-source vec\n", "\n-- END iterator-source next"):
        for changed in (text + marker, text.replace(marker, "")):
            with pytest.raises(ValueError, match="missing or duplicate"):
                tool.check(changed, code)
    monkeypatch.setattr(tool, "sources", lambda: code)
    monkeypatch.setattr(sys, "argv", ["iterator-source", "--check"])
    tool.main()
