"""Check isolated Norito instrumentation and rustc argument forwarding."""

import importlib
import os
from pathlib import Path
import subprocess
from unittest.mock import Mock

import pytest


@pytest.fixture(scope="module")
def trace():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_child_trace")


def test_current_hooks(trace):
    source = (trace.SOURCE / "core.rs").read_text(encoding="utf-8")
    result = trace.instrument(source)
    probes = [line.strip() for line in result.splitlines() if 'eprintln!("@' in line]
    assert sorted(probes) == [
        'eprintln!("@B {length}");',
        'eprintln!("@D {depth}");',
        'eprintln!("@E {length}");',
        'eprintln!("@F {length}");',
        'eprintln!("@F {length}");',
        'eprintln!("@S {length}");',
    ]
    for site, tag in trace.SITES:
        hook = site + ' -> Result<(), Error> {\n    eprintln!("@' + tag + ' {length}");'
        assert hook in result
    assert 'eprintln!("@D {depth}");\n    ' + trace.DEPTH in result
    assert "".join(line for line in result.splitlines(True) if 'eprintln!("@' not in line) == source


def test_missing_ambiguous_and_changed_sites(trace):
    source = (trace.SOURCE / "core.rs").read_text(encoding="utf-8")
    for site in [s for s, _ in trace.SITES] + [trace.DEPTH]:
        for text in (source.replace(site, ""), source + "\n" + site):
            with pytest.raises(ValueError, match="expected one"):
                trace.instrument(text)
    with pytest.raises(ValueError, match="check_field_length"):
        trace.instrument(source.replace(trace.SITES[0][0], trace.SITES[0][0] + ";"))


@pytest.fixture
def cargo(trace, monkeypatch):
    runner = Mock()
    monkeypatch.setattr(trace.subprocess, "run", runner)
    return runner


@pytest.mark.parametrize("existing", [False, True])
def test_cli_isolated_build(trace, tmp_path, monkeypatch, cargo, existing):
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv("CARGO_INCREMENTAL", "1")
    source = trace.SOURCE / "core.rs"
    original = source.read_bytes()
    folder = tmp_path / "local trace"
    if existing:
        folder.mkdir()
    trace.main([folder.name])
    copied = folder / "instrumented"
    wrapper = folder / "observe"
    assert wrapper.stat().st_mode & 0o777 == 0o700
    assert (copied / "lib.rs").read_bytes() == (trace.SOURCE / "lib.rs").read_bytes()
    assert (copied / "core.rs").read_text() == trace.instrument(original.decode())
    assert source.read_bytes() == original
    env = dict(os.environ, RUSTC_WORKSPACE_WRAPPER=str(wrapper), NORITO_TRACE_SRC=str(copied),
               CARGO_PROFILE_DEV_DEBUG="0", CARGO_INCREMENTAL="0")
    cargo.assert_called_once_with(
        ["cargo", "build", "--offline", "--locked", "-p", "iroha_data_model",
         "--no-default-features", "--features", "bls,transparent_api", "--lib", "-j", "8",
         "--target-dir", str(folder / "target")],
        cwd=trace.ROOT, env=env, check=True,
    )
    with pytest.raises(ValueError, match="new or empty"):
        trace.build(folder)
    assert cargo.call_count == 1


def test_wrapper_only_redirects_norito(trace, tmp_path):
    wrapper = tmp_path / "observe"
    wrapper.write_text(trace.WRAPPER)
    wrapper.chmod(0o700)
    src = tmp_path / "instrumented source"
    for entry in ("crates/norito/src/lib.rs", str(trace.SOURCE / "lib.rs")):
        run = subprocess.run(
            [wrapper, "printf", "%s\n", "crates/other/src/lib.rs", entry, "a b"],
            env=dict(os.environ, NORITO_TRACE_SRC=str(src)), capture_output=True, text=True,
            check=True,
        )
        assert run.stdout.splitlines() == ["crates/other/src/lib.rs", str(src / "lib.rs"), "a b"]
        assert run.stderr == "> instrumented norito\n"


def test_reject_existing_data_and_recursive_copy(trace, tmp_path, cargo, capsys):
    retained = tmp_path / ".keep"
    retained.write_text("untouched")
    with pytest.raises(SystemExit) as error:
        trace.main([str(tmp_path)])
    assert error.value.code == 2
    assert "new or empty" in capsys.readouterr().err
    with pytest.raises(ValueError, match="new or empty"):
        trace.build(retained)
    with pytest.raises(ValueError, match="outside"):
        trace.build(trace.SOURCE / "trace-output")
    assert retained.read_text() == "untouched"
    cargo.assert_not_called()


def test_propagate_cargo_failure(trace, cargo, tmp_path):
    cargo.side_effect = subprocess.CalledProcessError(101, ["cargo", "build"])
    with pytest.raises(SystemExit) as error:
        trace.main([str(tmp_path)])
    assert error.value.code == 101
    assert cargo.call_count == 1
