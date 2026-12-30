"""Native NTFS release staging, original file streaming and failure cleanup."""

from __future__ import annotations

import hashlib
import os
from pathlib import Path
import subprocess
import sys

import pytest

from scripts import release_artifact_contract as contract


pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="requires Windows NTFS custody")
PAYLOAD = b"\x00\x1a\xff\r\n\n\r"


def test_release_auth_document_discovery_checks_native_identity(tmp_path: Path) -> None:
    from scripts import check_sorafs_release_automation as automation

    nested = tmp_path / "docs" / "nested"
    nested.mkdir(parents=True)
    (nested / "policy.md").write_bytes(b"policy\n")
    assert "docs/nested/policy.md" in automation._release_auth_document_paths(tmp_path)
    alias = nested / "alias.md"
    os.link(nested / "policy.md", alias)
    with pytest.raises(ValueError, match="must not be hard linked"):
        automation._release_auth_document_paths(tmp_path)
    alias.unlink()
    outside = tmp_path / "outside"
    outside.mkdir()
    link = nested / "junction"
    subprocess.run(
        ["cmd.exe", "/d", "/c", "mklink", "/J", str(link), str(outside)],
        cwd=tmp_path, capture_output=True, check=True,
    )
    try:
        with pytest.raises(ValueError, match="must not contain symlinks"):
            automation._release_auth_document_paths(tmp_path)
    finally:
        link.rmdir()


def test_native_archive_publication_preserves_creator_and_protected_access(tmp_path: Path):
    staged = tmp_path / "temporary"
    archive = tmp_path / "署名-🚗.tar.gz"
    with contract.windows.output(archive, 0o644, staging=staged) as fd:
        assert not os.get_inheritable(fd)
        assert not archive.exists()
        assert os.write(fd, PAYLOAD) == len(PAYLOAD)
        os.lseek(fd, 0, os.SEEK_SET)
        assert os.read(fd, 128) == PAYLOAD
        original = os.fstat(fd)
    assert not staged.exists()
    assert os.path.samestat(original, archive.stat())
    info, payload = contract.stable_read_path(archive)
    assert payload == PAYLOAD and info.mode == 0o644
    with pytest.raises(FileExistsError):
        with contract.windows.output(archive, 0o644, staging=staged) as fd:
            os.write(fd, b"conflict")
    assert not staged.exists()
    assert archive.read_bytes() == PAYLOAD


def test_native_archive_requires_a_distinct_non_executable_sibling(tmp_path: Path):
    (tmp_path / "other").mkdir()
    for name, mode, temporary in (
        ("archive", 0o644, "archive"),
        ("archive", 0o644, "other/archive.tmp"),
        ("archive", 0o644, "executable.exe"),
        ("archive.exe", 0o644, "stage"),
        ("archive", 0o600, "stage"),
        ("archive.exe", 0o755, "stage"),
    ):
        with pytest.raises(OSError):
            with contract.windows.output(tmp_path / name, mode, staging=tmp_path / temporary):
                pytest.fail("unsafe staged output was created")
        assert not (tmp_path / temporary).exists()
        assert not (tmp_path / name).exists()


def test_native_release_capture_retains_binary_original_and_ancestry(tmp_path: Path):
    root = tmp_path / "version"
    root.mkdir()
    name = "receipt-試験.to"
    path = root / name
    contract.exclusive_write_bytes(path, PAYLOAD)
    info, contents = contract.stable_read_path(path, max_size=len(PAYLOAD))
    assert contents == PAYLOAD
    assert info == contract.stable_hash_relative(root, name)
    assert info.size == len(PAYLOAD) and info.mode == 0o644
    assert info.sha256 == hashlib.sha256(PAYLOAD).hexdigest()
    assert info.device and info.inode and info.link_count == 1
    assert contract.scan_inventory_paths(tmp_path) == ["version/" + name]
    assert contract.scan_inventory_paths(tmp_path, ignored=["version/" + name]) == []
    with contract.stable_open_relative(root, name, expected=info) as fd:
        assert not os.get_inheritable(fd)
        assert os.read(fd, 128) == PAYLOAD
        with pytest.raises(OSError):
            path.write_bytes(b"replacement")
        with pytest.raises(OSError):
            root.rename(tmp_path / "displaced")
    with pytest.raises(contract.ReleaseArtifactError, match="limit"):
        contract.stable_read_path(path, max_size=len(PAYLOAD) - 1)
    with pytest.raises(contract.ReleaseArtifactError):
        contract.exclusive_write_bytes(path, b"replacement")
    assert path.read_bytes() == PAYLOAD
    replacement = root / "changed"
    replacement.write_bytes(PAYLOAD)
    replacement.replace(path)
    with pytest.raises(contract.ReleaseArtifactError, match="before streaming"):
        with contract.stable_open_relative(root, name, expected=info):
            pytest.fail("admitted equal bytes from a different file")


def test_native_partial_output_removes_only_the_created_original(tmp_path: Path, monkeypatch):
    path = tmp_path / "attempt.bin"

    def refuse_sync(parent):
        raise OSError("refuse directory sync")

    monkeypatch.setattr(contract.windows, "_sync_parent", refuse_sync)
    with pytest.raises(contract.ReleaseArtifactError, match="refuse directory sync"):
        with contract.exclusive_output_fd(path) as fd:
            assert not os.get_inheritable(fd)
            os.write(fd, PAYLOAD)
            with pytest.raises(OSError):
                path.read_bytes()
            with pytest.raises(OSError):
                path.unlink()
    assert not path.exists()
    with pytest.raises(RuntimeError, match="producer failed"):
        with contract.exclusive_output_fd(path) as fd:
            os.write(fd, PAYLOAD)
            raise RuntimeError("producer failed")
    assert not path.exists()


def test_native_inputs_reject_shared_names_and_existing_writer(tmp_path: Path):
    path = tmp_path / "archive"
    path.write_bytes(PAYLOAD)
    with path.open("r+b"):
        with pytest.raises(contract.ReleaseArtifactError):
            contract.stable_read_path(path)
    (tmp_path / "alias").hardlink_to(path)
    with pytest.raises(contract.ReleaseArtifactError):
        contract.stable_read_path(path)
    with pytest.raises(contract.ReleaseArtifactError):
        contract.scan_inventory_paths(tmp_path)


def test_native_release_inventory_refuses_junction_before_descent(tmp_path: Path):
    root = tmp_path / "stage"
    root.mkdir()
    outside = tmp_path / "outside"
    outside.mkdir()
    (outside / "receipt").write_bytes(PAYLOAD)
    link = root / "alias"
    subprocess.run(["cmd.exe", "/d", "/c", "mklink", "/J", str(link), str(outside)],
                   cwd=tmp_path, capture_output=True, check=True)
    try:
        with pytest.raises(contract.ReleaseArtifactError, match="reparse"):
            contract.scan_inventory_paths(root)
        with pytest.raises(contract.ReleaseArtifactError, match="reparse"):
            contract.stable_read_relative(root, "alias/receipt", return_payload=True)
        with pytest.raises(contract.ReleaseArtifactError, match="reparse"):
            contract.exclusive_write_bytes(link / "new", PAYLOAD)
        assert not (outside / "new").exists()
    finally:
        link.rmdir()


def test_native_release_rejects_public_write_grants(tmp_path: Path):
    path = tmp_path / "original"
    contract.exclusive_write_bytes(path, PAYLOAD)
    subprocess.run(["icacls.exe", str(path), "/grant", "*S-1-1-0:(W)"],
                   cwd=tmp_path, check=True, capture_output=True)
    with pytest.raises(contract.ReleaseArtifactError, match="unsafe access"):
        contract.stable_hash_path(path)
    with pytest.raises(contract.ReleaseArtifactError, match="unsafe access"):
        contract.scan_inventory_paths(tmp_path)


def test_native_zero_length_and_alternate_names_are_explicit(tmp_path: Path):
    path = tmp_path / "empty"
    contract.exclusive_write_bytes(path, b"", mode=0o600)
    with pytest.raises(contract.ReleaseArtifactError, match="empty"):
        contract.stable_hash_path(path)
    assert contract.stable_hash_path(path, allow_empty=True).size == 0
    for name in ("empty:stream", "empty.", "empty ", "NUL.txt"):
        with pytest.raises(contract.ReleaseArtifactError):
            contract.exclusive_write_bytes(tmp_path / name, PAYLOAD)
        with pytest.raises(contract.ReleaseArtifactError):
            contract.stable_read_path(tmp_path / name)


def test_native_read_refuses_a_writable_root_and_nested_parent(tmp_path: Path):
    parent = tmp_path / "package"
    parent.mkdir()
    source = parent / "payload"
    contract.exclusive_write_bytes(source, PAYLOAD)
    subprocess.run(["icacls.exe", str(parent), "/grant", "*S-1-1-0:(W)"],
                   cwd=tmp_path, check=True, capture_output=True)
    with pytest.raises(contract.ReleaseArtifactError, match="unsafe access"):
        contract.stable_hash_relative(tmp_path, "package/payload")
    with pytest.raises(contract.ReleaseArtifactError, match="unsafe access"):
        contract.stable_read_path(source)
    with pytest.raises(contract.ReleaseArtifactError, match="unsafe access"):
        contract.exclusive_write_bytes(parent / "second", PAYLOAD)


def test_native_file_modes_and_drive_relative_paths(tmp_path: Path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    receipt = tmp_path / "receipt"
    contract.exclusive_write_bytes(receipt, PAYLOAD, mode=0o600)
    assert contract.stable_hash_path(receipt).mode == 0o600
    with pytest.raises(PermissionError):
        with contract.windows._metadata(receipt, contract.windows._FILE_EXECUTE):
            pytest.fail("a private receipt allowed execution")
    for capture in (contract.stable_hash_path, contract.stable_read_path):
        with pytest.raises(contract.ReleaseArtifactError, match="drive-relative"):
            capture(Path(tmp_path.drive + receipt.name))
    for name, mode in (("binary", 0o755), ("private.exe", 0o600), ("document.exe", 0o644)):
        with pytest.raises(contract.ReleaseArtifactError, match="0755"):
            contract.exclusive_write_bytes(tmp_path / name, PAYLOAD, mode=mode)
        assert not (tmp_path / name).exists()


@pytest.mark.parametrize("name,mode", [("receipt", 0o600), ("document", 0o644), ("tool.exe", 0o755)])
def test_output_execute_access_matches_mode(tmp_path: Path, name: str, mode: int):
    path = tmp_path / name
    contract.exclusive_write_bytes(path, PAYLOAD, mode=mode)
    info, contents = contract.stable_read_path(path, max_size=len(PAYLOAD))
    assert contents == PAYLOAD and info.mode == mode
    if mode == 0o755:
        with contract.windows._metadata(path, contract.windows._FILE_EXECUTE):
            pass
    else:
        with pytest.raises(PermissionError):
            with contract.windows._metadata(path, contract.windows._FILE_EXECUTE):
                pytest.fail(f"{name} allowed execution")


def test_native_execute_probe_requires_both_normal_open_and_file_grant(tmp_path: Path, monkeypatch):
    windows = contract.windows
    receipt = tmp_path / "receipt"
    program = tmp_path / "program.exe"
    contract.exclusive_write_bytes(receipt, PAYLOAD, mode=0o600)
    contract.exclusive_write_bytes(program, PAYLOAD, mode=0o755)
    assert contract.stable_hash_path(program).mode == 0o755
    receipt.replace(program)
    with pytest.raises(contract.ReleaseArtifactError):
        contract.stable_hash_path(program)

    # Simulate an open succeeding despite a missing execute grant. The
    # retained descriptor must independently exclude this renamed receipt.
    create = windows.native._create

    def privileged_open(path, access, share, security, disposition, flags, template):
        if access & windows._FILE_EXECUTE:
            assert not flags & windows.native.BACKUP_SEMANTICS
            access &= ~windows._FILE_EXECUTE
        return create(path, access, share, security, disposition, flags, template)

    monkeypatch.setattr(windows.native, "_create", privileged_open)
    with pytest.raises(contract.ReleaseArtifactError, match="lacks an execute grant"):
        contract.stable_hash_path(program)


def test_private_receipt_refuses_owner_execute_grant(tmp_path: Path):
    windows = contract.windows
    receipt = tmp_path / "receipt"
    contract.exclusive_write_bytes(receipt, PAYLOAD, mode=0o600)
    user = windows._current_user()
    subprocess.run(["icacls.exe", str(receipt), "/grant", f"*{user}:(X)"],
                   cwd=tmp_path, check=True, capture_output=True)
    with windows._metadata(receipt, 0) as handle:
        with pytest.raises(PermissionError, match="private release file grants execution"):
            windows._check_access(windows.native._snapshot(handle), user, private=True)


def test_native_descriptor_exhaustion_leaves_no_empty_output(tmp_path: Path, monkeypatch):
    def no_descriptors(*_):
        raise OSError("no descriptors available")

    path = tmp_path / "retry"
    with monkeypatch.context() as patch:
        patch.setattr(contract.windows.msvcrt, "open_osfhandle", no_descriptors)
        with pytest.raises(contract.ReleaseArtifactError, match="no descriptors"):
            contract.exclusive_write_bytes(path, PAYLOAD)
    contract.exclusive_write_bytes(path, PAYLOAD)
    assert path.read_bytes() == PAYLOAD


def test_native_capture_checks_original_before_publishing(tmp_path: Path, monkeypatch, capsys):
    from contextlib import contextmanager

    monkeypatch.syspath_prepend(str(Path(__file__).resolve().parents[1]))
    from scripts import capture_release_command as capture

    program = tmp_path / "fixture.exe"
    fixture = Path(os.environ["SystemRoot"]) / "System32" / "whoami.exe"
    contract.exclusive_write_bytes(program, fixture.read_bytes(), mode=0o755)
    output = tmp_path / "capture"
    original = capture.stable_open_relative

    @contextmanager
    def refuse_after_child(root, name, *, expected):
        with original(root, name, expected=expected) as fd:
            yield fd
        if name == "release-executable.exe":
            raise capture.ReleaseArtifactError("final original check refused")

    monkeypatch.setattr(capture, "stable_open_relative", refuse_after_child)
    monkeypatch.setattr(sys, "argv", ["capture", "--output", str(output),
                                     "--executable-root", str(tmp_path),
                                     "--executable-relative", program.name, "--", "/?"])
    assert capture.main() == 1
    assert "final original check refused" in capsys.readouterr().err
    assert not output.exists()
