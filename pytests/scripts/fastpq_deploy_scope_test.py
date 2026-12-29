"""Check the exact deploy excerpt identities and the scope checker's rejection paths."""

from hashlib import sha256
import importlib.util
from pathlib import Path
import re

import pytest

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/formal/fastpq_deploy_scope.py"
SPEC = importlib.util.spec_from_file_location("deploy_scope", SCRIPT)
scope = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(scope)
IR = {key: (scope.TOOLS / f"FastpqDeploy{key}.ll").read_text() for key in scope.EXCERPTS}


@pytest.mark.parametrize("name", list(IR))
def test_retained_file(name):
    data = IR[name].encode()
    assert scope.pinned(data, scope.EXCERPTS[name], name) == data
    with pytest.raises(ValueError, match="different"):
        scope.pinned(data + b" ", scope.EXCERPTS[name], name)


def test_transitive_metadata_and_cycles():
    ir = "attributes #0 = { cold }\n!8 = !{!7}\n!7 = distinct !{!7, !8}\n!1 = !{}\n"
    assert scope.scope_metadata(ir, "#0 !guid !7") == (
        "!7 = distinct !{!7, !8}\n!8 = !{!7}\nattributes #0 = { cold }\n")
    with pytest.raises(ValueError, match="missing metadata"):
        scope.scope_metadata(ir, "!9")
    with pytest.raises(ValueError, match="duplicate metadata"):
        scope.scope_metadata(ir + "!7 = !{}\n", "!7")


def test_duplicate_definition():
    with pytest.raises(ValueError, match="duplicate definition"):
        scope.definitions(IR["Scope"] * 2)


@pytest.fixture
def modules(monkeypatch):
    """Small units exercise the matcher without a deploy build or LLVM installation.

    Use real excerpts with stand-ins for the two external definitions,
    source-unit declarations and metadata not kept in the excerpts.
    """
    _, ctor, layers, glue, slow, shared, panic = re.findall(r"@(_R\w+)\(", IR["Scope"])
    section = re.split(r"^; Norito unit (\d+)\n", IR["Context"], flags=re.M)
    out = {"norito" + k: v for k, v in zip(section[1::2], section[2::2], strict=True)}
    drop, release = scope.definitions(IR["Release"]).values()
    assert "@" + glue + "(" in drop and "@" + slow + "(" in release
    support = scope.FUNCTION.sub("", IR["Release"]).splitlines()[1:]
    split = next(i for i, line in enumerate(support) if "@rust_eh_personality(" in line)
    out["slow"] = release + "\n".join(support[split:]) + "\n"
    out["scope"] = IR["Scope"] + drop + "\n".join(support[:split]) + "\n"
    for name in [ctor, layers, slow, panic]:
        out["scope"] += f"declare void @{name}()\n"
    numbers = set(re.findall(r"[!#]\d+", IR["Scope"]))
    existing = set(re.findall(r"^(?:attributes )?([!#]\d+) =", out["scope"], re.M))
    for key in sorted(numbers - existing):
        out["scope"] += f"{key} = !{{}}\n"
    md = scope.scope_metadata(out["scope"], IR["Scope"])
    monkeypatch.setattr(scope, "METADATA", sha256(md.encode()).hexdigest())
    for key, symbol, attr in (("layers", layers, "LAYERS"), ("ordinary", shared, "SHARED")):
        out[key] = f"define hidden void @{symbol}() {{\n  ret void\n}}\n"
        monkeypatch.setattr(scope, attr, sha256(out[key].encode()).hexdigest())
    return out


def test_matching_units_and_optional_ordinary(modules):
    scope.verify(modules, IR)
    modules.pop("ordinary")
    scope.verify(modules, IR)


@pytest.mark.parametrize("unit,before,after,reason", [
    ("scope", "ptr %4, i64 64", "ptr %4, i64 56", "scope body"),
    ("scope", "unwind label %7", "unwind label %9", "scope body"),
    ("scope", "!674 = !{i64 0, i64 2}", "!674 = !{i64 0, i64 3}", "scope metadata"),
    ("scope", "!1333 = !{}", "!1333 = !{!1333}", "scope metadata"),
    ("scope", "!1333 = !{}", "", "missing metadata"),
    ("scope", "declare hidden void", "declare_ void", "scope declaration"),
    ("scope", "declare void @llvm.experimental", "bad @llvm.experimental", "release declaration"),
    ("scope", "ptr %6, i64 1 release", "ptr %6, i64 2 release", "scope release"),
    ("slow", "fence acquire", "fence release", "slow release"),
    ("slow", "noinline nounwind", "noinline", "release declaration"),
    ("norito00", "i8 0, i64 24", "i8 0, i64 16", "context definition"),
    ("norito00", "i64 48", "i64 40", "context definition"),
    ("norito00", "arm64-apple", "x86_64-apple", "context global"),
    ("norito06", "atomicrmw add", "atomicrmw sub", "context definition"),
    ("norito06", "dereferenceable_or_null(88)", "dereferenceable_or_null(80)", "context definition"),
    ("norito09", "note_fresh_budget0", "note_other_budget0", "context definition"),
    ("layers", "ret void", "unreachable", "with_layers target"),
    ("layers", "11with_layers", "10other_body", "with_layers target"),
    ("ordinary", "ret void", "unreachable", "Shared target"),
])
def test_changed_definition_or_link(modules, unit, before, after, reason):
    assert before in modules[unit]
    modules[unit] = modules[unit].replace(before, after, 1)
    with pytest.raises(ValueError, match=reason):
        scope.verify(modules, IR)


def test_caller_must_target_exact_instantiation(modules):
    caller = IR["Pool"].replace("16execution_effect6verify0", "16execution_effect6verify1")
    with pytest.raises(ValueError, match="pool target"):
        scope.verify(modules, {**IR, "Pool": caller})


@pytest.mark.parametrize("unit,before,after,reason", [
    ("norito00", "DecodeBudgetLayerEBF_(", "OtherLayerEBF_(", "constructor call"),
    ("norito00", "17note_fresh_budget(", "17changed_budget(", "constructor call"),
    ("norito09", "17note_fresh_budget0", "17changed_budget0", "constructor call"),
    ("norito00", "20DECODE_NESTING_DEPTH)", "20OTHER_DEPTH)", "depth TLS selectors"),
])
def test_constructor_targets_even_when_excerpt_agrees(modules, unit, before, after, reason):
    assert before in modules[unit]
    modules[unit] = modules[unit].replace(before, after, 1)
    changed = IR["Context"].replace(before, after, 1)
    with pytest.raises(ValueError, match=reason):
        scope.verify(modules, {**IR, "Context": changed})


def test_reject_swapped_context_groups(modules):
    with pytest.raises(ValueError, match="context unit order"):
        scope.compare_excerpts(modules, IR["Context"].replace("unit 09", "unit 06"), IR["Release"])


@pytest.mark.parametrize("args", [
    [], ["--fastpq", "file"], ["--norito", "file"],
    ["--units", "dir", "--norito", "file"], ["--units", "dir", "--fastpq", "file"],
])
def test_cli_needs_exactly_one_mode(args):
    with pytest.raises(SystemExit) as error:
        scope.main(args)
    assert error.value.code == 2


def test_main_and_sources(monkeypatch, modules, tmp_path, capsys):
    monkeypatch.setattr(scope, "disassemble", lambda directory, archives: modules)
    for name in scope.SOURCES:
        path = tmp_path / name
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_bytes(name.encode())
        monkeypatch.setitem(scope.SOURCES, name, sha256(name.encode()).hexdigest())
    args = ["--units", str(tmp_path), "--source-root", str(tmp_path)]
    scope.main(args)
    text = capsys.readouterr().out
    assert "definition checked" in text and "Three Norito source files matched" in text
    modules.pop("ordinary")
    scope.main(args)
    assert "declaration checked" in capsys.readouterr().out
    path.write_bytes(b"changed")
    with pytest.raises(ValueError, match="decode_attempt.rs"):
        scope.main(args)


def test_extract_authenticated_members(monkeypatch, tmp_path):
    libraries = {}
    members = {}
    for owner, (prefix, _) in scope.ARCHIVES.items():
        path = tmp_path / (owner + ".rlib")
        path.write_bytes(owner.encode())
        libraries[owner] = path
        monkeypatch.setitem(scope.ARCHIVES, owner, (prefix, sha256(path.read_bytes()).hexdigest()))
    for name, (owner, i, _) in scope.UNITS.items():
        data = name.encode()
        members[(str(libraries[owner]), f"{scope.ARCHIVES[owner][0]}-cgu.{i}.rcgu.o")] = data
        monkeypatch.setitem(scope.UNITS, name, (owner, i, sha256(data).hexdigest()))
        if name != "ordinary":
            (tmp_path / (name + ".bc")).write_bytes(data)

    def llvm(args, **kwargs):
        if args[:2] == ["llvm-ar", "p"]:
            return members[tuple(args[2:])]
        assert args == ["llvm-dis", "-o", "-", "-"]
        return kwargs["input"]

    monkeypatch.setattr(scope.subprocess, "check_output", llvm)
    assert scope.disassemble(None, libraries) == {name: name for name in scope.UNITS}
    assert set(scope.disassemble(tmp_path, {})) == set(scope.UNITS) - {"ordinary"}
    (tmp_path / "ordinary.bc").write_bytes(b"bad")
    with pytest.raises(ValueError, match="ordinary unit"):
        scope.disassemble(tmp_path, {})
    libraries["norito"].write_bytes(b"bad")
    with pytest.raises(ValueError, match="norito archive"):
        scope.disassemble(None, libraries)


@pytest.mark.parametrize("name", list(scope.UNITS))
def test_reject_different_bitcode(name):
    with pytest.raises(ValueError, match="different"):
        scope.pinned(b"not the deploy unit", scope.UNITS[name][2], name)
