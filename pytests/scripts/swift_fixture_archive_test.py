"""Regression tests for the Swift Norito fixture archive extractor."""

import io
import sys
import tarfile
from importlib.util import module_from_spec, spec_from_file_location
from pathlib import Path

import pytest

REPO_ROOT = Path(__file__).resolve().parents[2]


def _load_module():
    script_path = REPO_ROOT / "scripts" / "swift_fixture_archive.py"
    spec = spec_from_file_location("swift_fixture_archive", script_path)
    assert spec is not None and spec.loader is not None
    module = module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


def _add_file(tar: tarfile.TarFile, name: str, body: bytes) -> None:
    info = tarfile.TarInfo(name)
    info.size = len(body)
    tar.addfile(info, io.BytesIO(body))


def test_tar_archive_extracts_fixture_payloads(tmp_path: Path) -> None:
    module = _load_module()
    archive = tmp_path / "fixtures.tar"
    with tarfile.open(archive, "w") as tar:
        _add_file(tar, "fixtures/transaction_payloads.json", b"[]\n")
        _add_file(tar, "fixtures/sample.norito", b"\x00")

    result = module.extract_archive(archive, tmp_path / "extract")

    assert result.kind == "tar"
    assert result.root == (tmp_path / "extract" / "fixtures").resolve()
    assert (result.root / "transaction_payloads.json").read_bytes() == b"[]\n"


def test_tar_archive_member_cannot_escape_extraction_directory(tmp_path: Path) -> None:
    module = _load_module()
    archive = tmp_path / "evil.tar"
    out_dir = tmp_path / "extract"
    with tarfile.open(archive, "w") as tar:
        _add_file(tar, "fixtures/transaction_payloads.json", b"[]\n")
        _add_file(tar, "../escaped.txt", b"pwned\n")

    with pytest.raises(module.ArchiveError):
        module.extract_archive(archive, out_dir)

    assert not (tmp_path / "escaped.txt").exists()


def test_tar_archive_absolute_member_is_rejected(tmp_path: Path) -> None:
    module = _load_module()
    archive = tmp_path / "absolute.tar"
    target = tmp_path / "absolute.txt"
    with tarfile.open(archive, "w") as tar:
        _add_file(tar, str(target), b"pwned\n")

    with pytest.raises(module.ArchiveError):
        module.extract_archive(archive, tmp_path / "extract")

    assert not target.exists()


def test_tar_archive_symlink_member_is_rejected(tmp_path: Path) -> None:
    module = _load_module()
    archive = tmp_path / "symlink.tar"
    out_dir = tmp_path / "extract"
    with tarfile.open(archive, "w") as tar:
        _add_file(tar, "fixtures/transaction_payloads.json", b"[]\n")
        link = tarfile.TarInfo("fixtures/outside")
        link.type = tarfile.SYMTYPE
        link.linkname = str(tmp_path)
        tar.addfile(link)

    with pytest.raises(module.ArchiveError):
        module.extract_archive(archive, out_dir)

    assert not (out_dir / "fixtures" / "outside").is_symlink()
