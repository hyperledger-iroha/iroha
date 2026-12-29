"""Tests for reviewed lock/offline-cache materialization."""

from __future__ import annotations

import hashlib
import importlib.util
import io
import json
import stat
import sys
import zipfile
from pathlib import Path

import pytest


SCRIPT = Path(__file__).resolve().parents[1] / "prepare_authenticated_cargo_inputs.py"
SPEC = importlib.util.spec_from_file_location("prepare_authenticated_cargo_inputs", SCRIPT)
assert SPEC is not None and SPEC.loader is not None
MODULE = importlib.util.module_from_spec(SPEC)
sys.path.insert(0, str(SCRIPT.parent))
try:
    SPEC.loader.exec_module(MODULE)
finally:
    sys.path.pop(0)


LOCK = b'version = 4\n\n[[package]]\nname = "fixture"\nversion = "0.1.0"\n'


def zip_bytes(entries: dict[str, bytes]) -> bytes:
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for name, payload in entries.items():
            archive.writestr(name, payload)
    return output.getvalue()


def fixture(tmp_path: Path) -> tuple[Path, bytes]:
    cache = tmp_path / "cache"
    (cache / "git" / "db").mkdir(parents=True)
    (cache / "registry" / "cache").mkdir(parents=True)
    (cache / "git" / "db" / "pack").write_bytes(b"git pack\n")
    (cache / "registry" / "cache" / "crate").write_bytes(b"crate bytes\n")
    fingerprint = MODULE.corridor.cargo_cache_tree_fingerprint(cache)
    inner = zip_bytes(
        {
            "Cargo.lock": LOCK,
            "cargo-home/git/db/pack": b"git pack\n",
            "cargo-home/registry/cache/crate": b"crate bytes\n",
        }
    )
    outer = zip_bytes({MODULE.BUNDLE_NAME: inner})
    qualification = {
        "cargo_cache": {
            "bundle": {
                "bytes": len(inner),
                "sha256": hashlib.sha256(inner).hexdigest(),
            },
            "tree": {
                "bytes": fingerprint.bytes,
                "files": fingerprint.files,
                "records": fingerprint.records,
                "sha256": fingerprint.sha256,
            },
        },
        "cargo_lock": {
            "bytes": len(LOCK),
            "sha256": hashlib.sha256(LOCK).hexdigest(),
        },
        "manifest_tree_sha256": "a" * 64,
        "qualification": "qualified",
        "required_rust_release": "1.93.1",
        "review": {"artifact_id": "123", "reviewed_by": "reviewer"},
        "schema_version": 1,
    }
    path = tmp_path / "qualification.json"
    path.write_text(json.dumps(qualification), encoding="utf-8")
    return path, outer


def test_materializes_exact_lock_and_private_cache(tmp_path: Path) -> None:
    qualification_path, outer = fixture(tmp_path)
    qualification = MODULE.corridor.load_qualification(qualification_path)
    output = MODULE.prepare(qualification, tmp_path / "prepared", outer)
    assert (output / "Cargo.lock").read_bytes() == LOCK
    MODULE.verify_materialized(output, qualification.value)
    assert {entry.name for entry in output.iterdir()} == {"Cargo.lock", "cargo-home"}


def test_existing_valid_materialization_is_reused(tmp_path: Path) -> None:
    qualification_path, outer = fixture(tmp_path)
    qualification = MODULE.corridor.load_qualification(qualification_path)
    output = MODULE.prepare(qualification, tmp_path / "prepared", outer)
    assert MODULE.prepare(qualification, output, b"not consulted") == output


def test_bundle_digest_extra_outer_entry_and_traversal_fail(tmp_path: Path) -> None:
    qualification_path, outer = fixture(tmp_path)
    qualification = MODULE.corridor.load_qualification(qualification_path)
    reviewed_inner = MODULE.inner_bundle(outer, qualification.value)
    corrupted = zip_bytes({MODULE.BUNDLE_NAME: reviewed_inner + b"unexpected"})
    with pytest.raises(ValueError):
        MODULE.prepare(qualification, tmp_path / "corrupt", corrupted)

    extra = zip_bytes({MODULE.BUNDLE_NAME: reviewed_inner, "extra": b"unexpected"})
    with pytest.raises(ValueError, match="exactly one"):
        MODULE.prepare(qualification, tmp_path / "extra", extra)

    unsafe_inner = zip_bytes(
        {
            "Cargo.lock": LOCK,
            "cargo-home/git/db/pack": b"git pack\n",
            "cargo-home/registry/cache/crate": b"crate bytes\n",
            "cargo-home/git/../../escape": b"escape",
        }
    )
    unsafe_outer = zip_bytes({MODULE.BUNDLE_NAME: unsafe_inner})
    document = json.loads(qualification_path.read_text(encoding="utf-8"))
    document["cargo_cache"]["bundle"] = {
        "bytes": len(unsafe_inner),
        "sha256": hashlib.sha256(unsafe_inner).hexdigest(),
    }
    qualification_path.write_text(json.dumps(document), encoding="utf-8")
    unsafe_qualification = MODULE.corridor.load_qualification(qualification_path)
    with pytest.raises(ValueError, match="unsafe path"):
        MODULE.prepare(unsafe_qualification, tmp_path / "unsafe", unsafe_outer)


def test_inner_entry_bound_includes_lock_plus_every_cache_record(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    assert MODULE.MAX_ENTRIES == MODULE.corridor.MAX_CACHE_RECORDS + 1
    monkeypatch.setattr(MODULE, "MAX_ENTRIES", 3)
    boundary = zip_bytes(
        {
            "Cargo.lock": LOCK,
            "cargo-home/git/": b"",
            "cargo-home/registry/": b"",
        }
    )
    destination = tmp_path / "boundary"
    destination.mkdir()
    MODULE.extract_bundle(boundary, destination)

    oversized = zip_bytes(
        {
            "Cargo.lock": LOCK,
            "cargo-home/git/": b"",
            "cargo-home/registry/": b"",
            "cargo-home/registry/cache/": b"",
        }
    )
    rejected = tmp_path / "rejected"
    rejected.mkdir()
    with pytest.raises(ValueError, match="entry count"):
        MODULE.extract_bundle(oversized, rejected)


def test_executable_inner_member_is_rejected_before_extraction(tmp_path: Path) -> None:
    output = io.BytesIO()
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_STORED) as archive:
        archive.writestr("Cargo.lock", LOCK)
        archive.writestr("cargo-home/git/", b"")
        archive.writestr("cargo-home/registry/", b"")
        executable = zipfile.ZipInfo("cargo-home/registry/cache/crate")
        executable.create_system = 3
        executable.external_attr = (stat.S_IFREG | 0o700) << 16
        archive.writestr(executable, b"crate")
    destination = tmp_path / "executable"
    destination.mkdir()
    with pytest.raises(ValueError, match="executable"):
        MODULE.extract_bundle(output.getvalue(), destination)
    assert list(destination.iterdir()) == []


def test_unicode_normalization_collision_is_rejected_before_extraction(
    tmp_path: Path,
) -> None:
    composed = "cargo-home/registry/cache/caf\N{LATIN SMALL LETTER E WITH ACUTE}"
    decomposed = "cargo-home/registry/cache/cafe\N{COMBINING ACUTE ACCENT}"
    collision = zip_bytes(
        {
            "Cargo.lock": LOCK,
            "cargo-home/git/db/pack": b"git pack\n",
            composed: b"first",
            decomposed: b"second",
        }
    )
    destination = tmp_path / "unicode-collision"
    destination.mkdir()
    with pytest.raises(ValueError, match="Windows path collision"):
        MODULE.extract_bundle(collision, destination)
    assert list(destination.iterdir()) == []


def test_pending_fails_before_network_or_output(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    pending = {
        "cargo_cache": {
            "bundle": {"bytes": None, "sha256": None},
            "tree": {"bytes": None, "files": None, "records": None, "sha256": None},
        },
        "cargo_lock": {"bytes": None, "sha256": None},
        "manifest_tree_sha256": None,
        "qualification": "pending",
        "required_rust_release": "1.93.1",
        "review": {"artifact_id": None, "reviewed_by": None},
        "schema_version": 1,
    }
    qualification = tmp_path / "pending.json"
    qualification.write_text(json.dumps(pending), encoding="utf-8")
    monkeypatch.setattr(
        MODULE,
        "download_artifact",
        lambda *_args, **_kwargs: (_ for _ in ()).throw(
            AssertionError("pending state reached network")
        ),
    )
    output = tmp_path / "prepared"
    assert (
        MODULE.main(
            [
                "--qualification",
                str(qualification),
                "--output-root",
                str(output),
                "--repository",
                "owner/repository",
            ]
        )
        == 2
    )
    assert not output.exists()
