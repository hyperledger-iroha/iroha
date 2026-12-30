"""Both production MIR gates must compile the requested crate with the pinned compiler."""

import importlib
from pathlib import Path

import pytest


@pytest.mark.parametrize("package", ["iroha_sumeragi", "iroha_core"])
def test_pinned_production_library(package, tmp_path, monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    gate = importlib.import_module("sumeragi_reducer_mir")
    pinned = gate.tomllib.loads((gate.ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    compiler = "/pinned/bin/rustc"
    output = tmp_path / "library.mir"
    commands = []

    def lookup(argv, **kwargs):
        assert kwargs["cwd"] == gate.ROOT
        if argv == ["rustup", "which", "--toolchain", pinned, "rustc"]:
            return compiler
        assert argv == [compiler, "--version"]
        return f"rustc {pinned} (test)"

    monkeypatch.setattr(gate.subprocess, "check_output", lookup)
    monkeypatch.setattr(gate.subprocess, "run", lambda argv, **kwargs: commands.append((argv, kwargs)))
    monkeypatch.setenv("CARGO_ENCODED_RUSTFLAGS", "--cfg=non_production_test")
    gate.compile_library(package, output)
    (args, opts), = commands
    assert args == ["cargo", f"+{pinned}", "rustc", "--locked", "-p", package, "--lib", "--profile", "dev",
                    "--", "-Copt-level=0", "-Cdebug-assertions=yes", "-Coverflow-checks=yes",
                    "-Cpanic=unwind", f"--emit=mir={output}"]
    assert opts["env"]["CARGO_ENCODED_RUSTFLAGS"] == ""
    assert opts["env"]["RUSTC"] == compiler
    assert opts["cwd"] == gate.ROOT and opts["check"]


def test_emit_writes_the_named_library(tmp_path, monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    gate = importlib.import_module("sumeragi_reducer_mir")
    emitted = []
    monkeypatch.setattr(gate, "compile_library", lambda package, output: emitted.append((package, output)))
    monkeypatch.chdir(tmp_path)
    monkeypatch.setattr("sys.argv", ["sumeragi_reducer_mir.py", "--emit", "iroha_core", "node.mir"])
    gate.main()
    assert emitted == [("iroha_core", (tmp_path / "node.mir").resolve())]


def test_emit_refuses_other_packages(tmp_path, monkeypatch):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    gate = importlib.import_module("sumeragi_reducer_mir")
    monkeypatch.setattr(gate, "compile_library", lambda *_: pytest.fail("compiled an unlisted package"))
    monkeypatch.setattr("sys.argv", ["sumeragi_reducer_mir.py", "--emit", "irohad", str(tmp_path / "x.mir")])
    with pytest.raises(SystemExit, match="unsupported package irohad"):
        gate.main()


@pytest.mark.parametrize(("name", "params", "result"), [
    ("empty", "", "()"),
    ("ordered_rows", "_1: &dyn crypto::Crypto, _2: usize, _3: bool, "
     "_4: impl Fn(usize, &dyn Crypto) -> T + Sync, _5: impl FnMut(T) -> Result<(), E>",
     "std::result::Result<(), E>"),
    ("nested", "_1: Option<fn((u64, [u8; 4])) -> (u8, bool)>, _2: &mut Core",
     "Result<fn(u8) -> u64, E>"),
])
def test_function_header_preserves_callback_types(monkeypatch, name, params, result):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    reader = importlib.import_module("sumeragi_reducer_mir")
    header = f"fn {name}({params}) -> {result} {{"
    assert reader.function_header(header) == (name, params, result)


@pytest.mark.parametrize("header", [
    "fn bad(_1: impl Fn(u8) -> bool, _2: &mut Core -> () {",
    "fn bad(_1: Option<fn(u8) -> bool) -> () {",
    "fn bad(_1: [u8; 4>) -> () {",
    "fn bad(_1: u8, _1: &mut Core) -> () {",
    "fn bad(_1: u8, _3: &mut Core) -> () {",
    "fn bad(_1: u8) {",
    "fn bad() -> Option<fn(u8) -> bool {",
])
def test_function_header_rejects_malformed_signatures(monkeypatch, header):
    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
    reader = importlib.import_module("sumeragi_reducer_mir")
    with pytest.raises(reader.Unsupported, match="MIR function header"):
        reader.function_header(header)
