"""Exercise the unsigned CLI packager with Git Bash, native Python and an MSVC fixture."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
import tomllib

import pytest

from native_bash_fixture import bash_executable

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="requires native Windows and NTFS")
ROOT = Path(__file__).resolve().parents[2]
TARGET = "x86_64-pc-windows-msvc"
PACKAGE = f"iroha-fixture-{TARGET}"
EPOCH = 1_234_567_890
HEADER = "include/sorafs_reference.h"
ADVERT = "provider_admission/advert_v1.to"


def _fixture_head(root: Path) -> str:
    """Give the temporary input tree its own Git identity using fixture-only plumbing."""
    env = dict(
        os.environ,
        GIT_AUTHOR_NAME="fixture",
        GIT_COMMITTER_NAME="fixture",
        GIT_AUTHOR_EMAIL="fixture@example.invalid",
        GIT_COMMITTER_EMAIL="fixture@example.invalid",
    )

    def git(*args: str) -> str:
        return subprocess.check_output(
            ["git", "-c", "core.autocrlf=false", *args], cwd=root, text=True, env=env
        ).strip()

    git("init", "--quiet")
    git("add", "scripts", "crates", "fixtures", "validator.rs", "advert.json", "bundle.json")
    commit = git("commit-tree", git("write-tree"), "-m", "Windows package fixture")
    git("update-ref", "HEAD", commit)
    return commit


def _make_inputs(root: Path) -> dict[str, bytes]:
    scripts = root / "scripts"
    scripts.mkdir()
    for name in (
        "package_iroha_cli_release.sh", "copy_release_file.py", "capture_release_command.py",
        "build_release_tar_gz.py", "write_release_checksum.py", "release_artifact_contract.py",
        "release_artifact_windows.py", "workspace_source_keeper_windows.py",
    ):
        shutil.copyfile(ROOT / "scripts" / name, scripts / name)
    header = root / "crates/sorafs_manifest" / HEADER
    header.parent.mkdir(parents=True)
    header.write_bytes(b"/* Windows fixture */\r\n#define IROHA_TEST 1\r\n")
    advert = root / "fixtures/sorafs_manifest" / ADVERT
    advert.parent.mkdir(parents=True)
    advert.write_bytes(b"\x00\x1a\xff")

    expected = {HEADER: header.read_bytes(), "HELP.txt": b"fixture help\n"}
    for kind, code in (("advert", "SFS-OK-000"), ("bundle", "SFS-PDP-DIAG-000")):
        tags = [f"sorafs.reference.{kind}", f"sorafs.reference.code.{code}"]
        if kind == "bundle":
            tags.append("sorafs.reference.pdp")
        record = {
            "status": "Ok", "code": code, "category": "validation", "message": "fixture",
            "action": None, "docs_url": "https://docs.iroha.tech/", "telemetry_tags": tags,
            "context": [], "inputs": [{"kind": kind, "path": ADVERT}],
            "version": 1, "generated_at": 123,
        }
        payload = json.dumps(record, separators=(",", ":")).encode() + b"\n"
        (root / f"{kind}.json").write_bytes(payload)
        expected[f"smoke.{kind}.json"] = payload

    # The fixture checks paths after MSYS argument conversion and emits binary stdout.
    (root / "validator.rs").write_text(r'''//! Native PE fixture for the CLI packaging smoke tests.

use std::{io::Write, path::PathBuf};

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(args[..3], ["app", "sorafs", "toolkit"]);
    let output: &[u8] = if args[3..] == ["--help"] {
        b"fixture help\n"
    } else {
        assert_eq!(args[3], "validate");
        assert_eq!(args[7..], ["--now", "120", "--generated-at", "123", "--format", "json"]);
        let path = PathBuf::from(&args[6]);
        assert!(path.is_relative(), "smoke output must not embed the checkout path");
        let (file, bytes): (_, &[u8]) = match (args[4].as_str(), args[5].as_str()) {
            ("advert", "--input") => (path, include_bytes!("advert.json")),
            ("bundle", "--bundle") => (
                path.join("provider_admission/advert_v1.to"),
                include_bytes!("bundle.json"),
            ),
            _ => panic!("unexpected command"),
        };
        assert_eq!(file, PathBuf::from("fixtures/sorafs_manifest/provider_admission/advert_v1.to"));
        assert_eq!(std::fs::read(file).unwrap(), [0, 26, 255]);
        bytes
    };
    std::io::stdout().write_all(output).unwrap();
}
''', encoding="utf-8")
    channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
    subprocess.run(
        ["rustc.exe", "--target", TARGET, "validator.rs", "-o", "validator.exe"],
        cwd=root, env=dict(os.environ, RUSTUP_TOOLCHAIN=f"{channel}-{TARGET}"), check=True,
    )
    expected["iroha.exe"] = (root / "validator.exe").read_bytes()
    return expected


def test_windows_cli_package_replays_native_smoke_and_exact_binary_bytes(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    # A caller's repository or index must never become the fixture repository.
    for name in ("GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE",
                 "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES"):
        monkeypatch.delenv(name, raising=False)
    root = tmp_path / "package inputs"
    root.mkdir()
    expected = _make_inputs(root)
    commit = _fixture_head(root)
    # Exercise Git Bash with the actual Windows installation and no python3 wrapper.
    env = dict(os.environ, PATH=str(Path(sys.executable).parent) + os.pathsep + os.environ["PATH"])
    for output in ("first", "replay"):
        # Repeat from outside the checkout to exercise fixture path resolution.
        cwd = root if output == "first" else root.parent
        workspace = root.relative_to(cwd).as_posix()
        result = subprocess.run(
            [bash_executable(), f"{workspace}/scripts/package_iroha_cli_release.sh",
             "--target", TARGET, "--version", "fixture", "--source-commit", commit,
             "--source-date-epoch", str(EPOCH), "--binary", f"{workspace}/validator.exe",
             "--out-dir", f"{workspace}/{output}"],
            cwd=cwd, env=env, capture_output=True, text=True,
        )
        assert result.returncode == 0, result.stderr

    first, replay = root / "first", root / "replay"
    archive = first / f"{PACKAGE}.tar.gz"
    manifest = first / f"{PACKAGE}.manifest.json"
    for file, listed, sidecar in (
        (archive, archive.name, archive.name + ".sha256"),
        (manifest, manifest.name, manifest.name + ".sha256"),
        (first / PACKAGE / "iroha.exe", "iroha.exe", PACKAGE + ".sha256"),
    ):
        digest = hashlib.sha256(file.read_bytes()).hexdigest()
        assert (first / sidecar).read_bytes() == f"{digest}  {listed}\n".encode()
        for path in (file, first / sidecar):
            assert path.read_bytes() == (replay / path.relative_to(first)).read_bytes()

    report = json.loads(manifest.read_bytes())
    assert report["commit"] == commit and report["target"] == TARGET
    assert report["smoke_checks"] is True
    assert report["archive_sha256"] == hashlib.sha256(archive.read_bytes()).hexdigest()
    assert report["binary_sha256"] == hashlib.sha256(expected["iroha.exe"]).hexdigest()
    assert report["ffi_header_sha256"] == hashlib.sha256(expected[HEADER]).hexdigest()
    assert report["stage_files"] == [
        {"path": name, "sha256": hashlib.sha256(expected[name]).hexdigest()} for name in sorted(expected)
    ]
    with tarfile.open(archive, "r:gz") as contents:
        members = sorted(f"{PACKAGE}/{name}" for name in (*expected, "include"))
        assert contents.getnames() == [PACKAGE, *members]
        for entry in contents:
            assert entry.mtime == EPOCH and entry.uid == entry.gid == 0
            assert entry.uname == entry.gname == ""
            if entry.name in {PACKAGE, f"{PACKAGE}/include"}:
                assert entry.isdir() and entry.mode == 0o755
            else:
                name = entry.name.removeprefix(PACKAGE + "/")
                assert entry.isfile() and entry.mode == (0o755 if name == "iroha.exe" else 0o644)
                assert contents.extractfile(entry).read() == expected[name]
