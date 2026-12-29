"""Reproduce the deploy return projection and exercise its rejection paths."""

import importlib.util
from pathlib import Path
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
IR = ROOT / "formal/lean/tools/FastpqDeployResult.ll"
SCRIPT = ROOT / "scripts/formal/fastpq_deploy_result.py"
SPEC = importlib.util.spec_from_file_location("deploy_result", SCRIPT)
project = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(project)
TEXT = IR.read_text()
BODY = project.extract(TEXT)


def test_pinned_projection(monkeypatch, tmp_path):
    output = tmp_path / "Program.lean"
    monkeypatch.setattr(sys, "argv", [str(SCRIPT), "--ir", str(IR), "--lean", str(output)])
    project.main()
    paths, edges = project.translate(BODY)
    assert edges == {7: (11, 8, 13, 25), 13: (15, 2, 19, 18), 18: (22,),
                     19: (22,), 22: (33,), 25: (33,), 33: ()}
    assert paths[19] == [".move 8 6 9 6 96"]
    assert ".move 0 112 10 112 360" in paths[25]
    assert output.read_text() == project.lean(paths, edges)


@pytest.mark.parametrize("before,after", [
    ("arm64-apple", "x86_64-apple"), ("!range !412", "!range !395"),
    ("i64 -9223372036854775808", "i64 127"), ("i64 112", "i64 111"),
    ("label %19", "label %18"), ("align 2", "align 1"),
    ("initializes((0, 112))", "initializes((0, 472))"),
])
def test_deploy_drift(before, after):
    assert before in TEXT
    with pytest.raises(ValueError, match="different LLVM excerpt"):
        project.extract(TEXT.replace(before, after, 1))


@pytest.mark.parametrize("before,after", [
    ("i64 noundef %2", "i64 noundef %1"),
    ("alloca [102 x i8]", "alloca [99 x i8]"),
    ("icmp eq i64", "icmp ne i64"),
    ("icmp eq i16", "icmp eq i64"),
    ("br i1 %12", "br i1 %3"),
    ("store i16 %15", "store i16 %11"),
    ("i64 102, i1 false", "i64 101, i1 false"),
    ("i64 360, i1 false", "i64 360, i1 true"),
    ("ptr %10, i64 112", "ptr %10, i64 113"),
    ("ptr %8, i64 6", "ptr %8, i64 7"),
    ("ptr %9, i64 6", "ptr %71, i64 6"),
    ("ret void", "unreachable"),
])
def test_unsupported_or_inconsistent_operands(before, after):
    assert before in BODY
    with pytest.raises(ValueError):
        project.translate(BODY.replace(before, after, 1))


@pytest.mark.parametrize("destination", [7, 13, 97])
def test_bad_return_edge(destination):
    paths, edges = project.translate(BODY)
    edges[22] = (destination,)
    with pytest.raises(ValueError, match="loop or missing successor"):
        project.lean(paths, edges)


@pytest.mark.parametrize("archive", [True, False])
def test_different_artifact_rejected(tmp_path, archive):
    path = tmp_path / "wrong"
    path.write_bytes(b"wrong artifact")
    with pytest.raises(ValueError, match="different"):
        project.disassemble(path, archive)


POOL_TEXT = IR.with_name("FastpqDeployPool.ll").read_text()
POOL = project.extract_pool(POOL_TEXT)


def test_pool_projection(monkeypatch, tmp_path):
    output = tmp_path / "PoolProjection.lean"
    path = IR.with_name("FastpqDeployPool.ll")
    monkeypatch.setattr(sys, "argv", [str(SCRIPT), "--pool", "--ir", str(path), "--lean", str(output)])
    project.main()
    lean = output.read_text()
    assert ".read 14 11, .read 15 13" in lean
    assert ".offset 20 4 224, .read 21 3, .offset 22 3 8" in lean
    assert "(24, 21), (32, 22), (40, 5), (48, 6)" in lean


@pytest.mark.parametrize("before,after", [
    ("i64 224", "i64 216"), ("i64 48", "i64 40"), ("align 8", "align 1"),
    ("store ptr %6", "store ptr %5"), ("with_decode_limits_scope", "other_scope"),
])
def test_pool_drift(before, after):
    assert before in POOL_TEXT
    with pytest.raises(ValueError):
        project.extract_pool(POOL_TEXT.replace(before, after, 1))


@pytest.mark.parametrize("before,after", [
    ("label %19, label %17", "label %17, label %19"),
    ("store i16 8", "store i16 9"), ("store i64 -1", "store i64 0"),
    ("icmp eq ptr %14, %15", "icmp eq ptr %10, %12"),
    ("%20, i64 40", "%20, i64 32"),
    ("store i64 %2", "store i32 %2"),
])
def test_pool_transfer_rejects_bad_operations(before, after):
    assert before in POOL
    with pytest.raises(ValueError):
        project.pool_projection(POOL.replace(before, after, 1))
