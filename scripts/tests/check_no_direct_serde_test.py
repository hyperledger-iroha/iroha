"""Planted-source tests of the direct Serde guard."""

from __future__ import annotations

import shutil
import subprocess
from pathlib import Path

import pytest

SCRIPTS = Path(__file__).resolve().parents[1]
MANIFEST = '[package]\nname = "sample"\n[dependencies]\n'


def guard(tmp_path: Path, *, crate: str = "crates/sample", manifest: str = MANIFEST,
          source: str = "use norito::json;\n", allowed: str = "") -> subprocess.CompletedProcess[str]:
    """Run the real script on a tree with one crate."""
    (tmp_path / "scripts").mkdir()
    shutil.copy(SCRIPTS / "check_no_direct_serde.sh", tmp_path / "scripts")
    (tmp_path / "scripts/serde_allowlist.txt").write_text("# none\n" + allowed)
    nested = tmp_path / crate / "src/a b"
    nested.mkdir(parents=True)
    (tmp_path / crate / "Cargo.toml").write_text(manifest)
    (nested / "owner.rs").write_text(source)
    (tmp_path / crate / "tests").mkdir()
    (tmp_path / crate / "tests/oracle.rs").write_text("use serde_json::Value;\n")
    return subprocess.run(
        ["bash", str(tmp_path / "scripts/check_no_direct_serde.sh")],
        check=False, capture_output=True, text=True,
    )


@pytest.mark.parametrize("source", (
    "use norito::json;\n",
    "#[derive(Debug, norito::derive::JsonSerialize, NoritoDeserialize)]\nstruct Row;\n",
))
def test_norito_sources_pass(tmp_path: Path, source: str) -> None:
    result = guard(tmp_path, source=source)
    assert (result.returncode, result.stderr) == (0, "")


@pytest.mark.parametrize(("source", "reason"), (
    ("use serde::Serialize;\n", "direct serde/serde_json import"),
    ("fn text() { serde_json::to_string(&1); }\n", "direct serde/serde_json import"),
    ("use serde {};\n", "direct serde/serde_json import"),
    ("#[derive(Serialize)]\nstruct Row;\n", "derives Serialize/Deserialize"),
    ("#[derive(Debug, Clone, Deserialize)]\nstruct Row;\n", "derives Serialize/Deserialize"),
))
@pytest.mark.parametrize("crate", ("crates/sample", "tools/sample"))
def test_direct_serde_in_a_source_is_reported(tmp_path: Path, crate: str, source: str, reason: str) -> None:
    result = guard(tmp_path, crate=crate, source=source)
    assert result.returncode == 1
    assert f"{crate}/src/a b/owner.rs: {reason}" in result.stderr


def test_a_direct_dependency_is_reported(tmp_path: Path) -> None:
    result = guard(tmp_path, manifest=MANIFEST + 'serde_json = "1"\n')
    assert result.returncode == 1
    assert 'crates/sample/Cargo.toml:4:serde_json = "1"' in result.stderr


def test_the_allowlist_and_norito_are_exempt(tmp_path: Path) -> None:
    assert guard(tmp_path, source="use serde::Serialize;\n", allowed="crates/sample\n").returncode == 0
    (tmp_path / "second").mkdir()
    assert guard(tmp_path / "second", crate="crates/norito", source="use serde::Serialize;\n").returncode == 0
