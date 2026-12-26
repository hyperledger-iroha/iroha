"""Tests for scripts/ci/prepare_inrou_portable_guest_assets.py."""

from __future__ import annotations

import hashlib
import importlib.util
import io
import json
import lzma
import os
import subprocess
import struct
import sys
import tarfile
import urllib.error
import uuid
import zlib
from pathlib import Path

import pytest


MODULE_PATH = (
    Path(__file__).resolve().parents[1]
    / "ci"
    / "prepare_inrou_portable_guest_assets.py"
)
SPEC = importlib.util.spec_from_file_location(
    "prepare_inrou_portable_guest_assets", MODULE_PATH
)
MODULE = importlib.util.module_from_spec(SPEC)
assert SPEC and SPEC.loader  # pragma: no cover
sys.modules[SPEC.name] = MODULE
SPEC.loader.exec_module(MODULE)


def _gpt_entry(type_guid: str, first_lba: int, last_lba: int) -> bytes:
    entry = bytearray(128)
    entry[:16] = uuid.UUID(type_guid).bytes_le
    struct.pack_into("<Q", entry, 32, first_lba)
    struct.pack_into("<Q", entry, 40, last_lba)
    return bytes(entry)


def _write_gpt_disk(
    path: Path, entries: list[bytes], *, count: int = 128, stride: int = 128,
) -> None:
    sector = MODULE.SECTOR_SIZE
    table = b"".join(entry.ljust(stride, b"\0") for entry in entries).ljust(count * stride, b"\0")
    table_sectors = (len(table) + sector - 1) // sector
    reserved = max(table_sectors, 32)
    first_usable = 2 + reserved
    last_usable = first_usable + 255
    backup_lba = last_usable + reserved + 1
    header = bytearray(MODULE.SECTOR_SIZE)
    header[:8] = b"EFI PART"
    struct.pack_into("<II", header, 8, 0x00010000, 92)
    struct.pack_into("<4Q", header, 24, 1, backup_lba, first_usable, last_usable)
    header[56:72] = uuid.UUID("71362f69-5baa-4f1b-8bc9-e60ed2dd97a8").bytes_le
    struct.pack_into("<Q3I", header, 72, 2, count, stride, zlib.crc32(table))
    struct.pack_into("<I", header, 16, zlib.crc32(header[:92]))
    with path.open("wb") as disk:
        disk.seek(sector)
        disk.write(header)
        disk.write(table)
        disk.seek((backup_lba - table_sectors) * sector)
        disk.write(table)
        struct.pack_into("<2Q", header, 24, backup_lba, 1)
        struct.pack_into("<Q", header, 72, backup_lba - table_sectors)
        struct.pack_into("<I", header, 16, 0)
        struct.pack_into("<I", header, 16, zlib.crc32(header[:92]))
        disk.seek(backup_lba * sector)
        disk.write(header)


def test_default_image_base_url_uses_pinned_bookworm_build() -> None:
    assert MODULE.default_image_base_url().endswith("/bookworm/20260413-2447")
    assert "/latest" not in MODULE.default_image_base_url()


@pytest.mark.parametrize("option", ["--image-base-url", "--debian-keyring", "--print-env"])
def test_parse_args_rejects_retired_options(monkeypatch, option) -> None:
    monkeypatch.setattr(sys, "argv", ["prepare", option, "unused"])
    with pytest.raises(SystemExit):
        MODULE.parse_args()


@pytest.mark.parametrize("url", [
    "http://cloud.debian.org/images/cloud/bookworm/20260413-2447/SHA512SUMS",
    "https://example.invalid/SHA512SUMS",
    "https://cloud.debian.org/images/cloud/bookworm/latest/SHA512SUMS",
    "https://cloud.debian.org/images/cloud/bookworm/20260413-2447/SHA512SUMS?mirror=1",
])
def test_download_rejects_other_sources_even_with_cached_file(monkeypatch, tmp_path, url) -> None:
    destination = tmp_path / "SHA512SUMS"
    destination.write_bytes(b"cache")
    monkeypatch.setattr(MODULE, "open_https_download", lambda _: pytest.fail("network accessed"))
    with pytest.raises(SystemExit, match="exact repository-pinned official HTTPS"):
        MODULE.download(url, destination)
    assert destination.read_bytes() == b"cache"


def test_https_download_installs_pinned_redirect_policy_and_timeout(monkeypatch) -> None:
    class FakeOpener:
        def open(self, url, timeout):
            assert url == "https://cloud.debian.org/"
            assert timeout == 60
            return "response"

    def build(handler):
        with pytest.raises(SystemExit, match="exact official HTTPS mirror"):
            handler.redirect_request(MODULE.urllib.request.Request("https://cloud.debian.org/"), None, 302, "redirect", {}, "https://elsewhere.invalid/")
        return FakeOpener()

    monkeypatch.setattr(MODULE.urllib.request, "build_opener", build)
    assert MODULE.open_https_download("https://cloud.debian.org/") == "response"


def test_official_archive_redirect_preserves_path_and_allows_one_hop() -> None:
    initial = f"{MODULE.default_image_base_url()}/{MODULE.debian_archive_name('arm64')}"
    mirror = initial.replace("https://cloud.debian.org/", "https://laotzu.ftp.acc.umu.se/")
    handler = MODULE.PinnedDebianRedirects(initial)
    request = MODULE.urllib.request.Request(initial)
    redirected = handler.redirect_request(request, None, 302, "Found", {}, mirror)
    assert redirected.full_url == mirror
    with pytest.raises(SystemExit, match="exact official HTTPS mirror"):
        handler.redirect_request(redirected, None, 302, "Found", {}, initial)


@pytest.mark.parametrize("substitution", [
    ("https:", "http:"),
    ("laotzu.ftp.acc.umu.se", "another.ftp.acc.umu.se"),
    ("laotzu.ftp.acc.umu.se", "user@laotzu.ftp.acc.umu.se"),
    ("laotzu.ftp.acc.umu.se", "laotzu.ftp.acc.umu.se:443"),
    ("20260413-2447/", "latest/"),
    (".tar.xz", ".tar.xz?alternate=1"),
    (".tar.xz", ".tar.xz#fragment"),
])
def test_official_archive_redirect_rejects_route_changes(substitution) -> None:
    initial = f"{MODULE.default_image_base_url()}/{MODULE.debian_archive_name('arm64')}"
    mirror = initial.replace("https://cloud.debian.org/", "https://laotzu.ftp.acc.umu.se/")
    changed = mirror.replace(*substitution)
    handler = MODULE.PinnedDebianRedirects(initial)
    with pytest.raises(SystemExit, match="exact official HTTPS mirror"):
        handler.redirect_request(MODULE.urllib.request.Request(initial), None, 302, "Found", {}, changed)


@pytest.mark.parametrize("entry_style", ["plain", "binary", "relative"])
def test_checksum_manifest_agrees_with_independent_pin(monkeypatch, tmp_path, entry_style) -> None:
    name = MODULE.debian_archive_name("arm64")
    digest = "a" * 128
    monkeypatch.setattr(MODULE, "PINNED_ARCHIVE_SHA512", {name: digest})
    prefix = {"plain": " ", "binary": "*", "relative": "*./"}[entry_style]
    sums = tmp_path / "SHA512SUMS"
    sums.write_text(f"{digest} {prefix}{name}\n")
    MODULE.verify_checksum_manifest(sums, name)


@pytest.mark.parametrize("failure", ["different", "duplicate", "missing", "short", "nonhex", "extra_field"])
def test_checksum_manifest_rejects_tampering(monkeypatch, tmp_path, failure) -> None:
    name = MODULE.debian_archive_name("arm64")
    digest = "a" * 128
    monkeypatch.setattr(MODULE, "PINNED_ARCHIVE_SHA512", {name: digest})
    line = f"{digest}  {name}\n"
    content = {
        "different": line.replace(digest, "b" * 128),
        "duplicate": line + line,
        "missing": line.replace(name, "another.tar.xz"),
        "short": line.replace(digest, digest[:-1]),
        "nonhex": line.replace(digest, "z" * 128),
        "extra_field": line.rstrip() + " extra\n",
    }[failure]
    sums = tmp_path / "SHA512SUMS"
    sums.write_text(content)
    with pytest.raises(SystemExit):
        MODULE.verify_checksum_manifest(sums, name)


def _tar_record(name: str, payload: bytes) -> bytes:
    member = tarfile.TarInfo(name)
    member.size = len(payload)
    return member.tobuf() + payload + bytes(-len(payload) % tarfile.BLOCKSIZE)


def _pin_archive(monkeypatch, archive: Path, content: bytes) -> None:
    archive.write_bytes(content)
    monkeypatch.setitem(MODULE.PINNED_ARCHIVE_SHA512, archive.name, hashlib.sha512(content).hexdigest())


@pytest.mark.parametrize("failure", [None, "manifest", "archive"])
def test_main_checks_independent_pin_before_extraction(monkeypatch, tmp_path, capsys, failure) -> None:
    output = tmp_path / "assets"
    name = MODULE.debian_archive_name("arm64")
    compressed = lzma.compress(_tar_record("nested/disk.raw", b"disk") + bytes(1024))
    digest = hashlib.sha512(compressed).hexdigest()
    monkeypatch.setattr(MODULE, "PINNED_ARCHIVE_SHA512", {name: digest})
    monkeypatch.setattr(MODULE, "parse_args", lambda: MODULE.argparse.Namespace(
        output_dir=output, force=True,
    ))
    monkeypatch.setattr(MODULE, "host_asset_arch", lambda: ("arm64", "aarch64", "rootfs-aarch64"))
    monkeypatch.setattr(MODULE, "find_tool", lambda name: name)
    calls = []

    def download(url, path):
        assert url == f"{MODULE.default_image_base_url()}/{path.name}"
        assert path.name in ("SHA512SUMS", name)
        calls.append(path.name)
        if path.name == "SHA512SUMS":
            path.write_text(f"{('b' * 128) if failure == 'manifest' else digest}  {name}\n")
        else:
            path.write_bytes(b"bad archive" if failure == "archive" else compressed)

    real_decoder = lzma.LZMAFile

    def open_decoder(*args, **kwargs):
        assert failure is None
        calls.append("decode")
        return real_decoder(*args, **kwargs)

    def copy(disk, rootfs, *_args):
        assert disk.read_bytes() == b"disk"
        rootfs.write_bytes(b"root")
        calls.append("copy")

    def normalize(*_args):
        assert not (output / "disk.raw").exists()
        calls.append("normalize")

    monkeypatch.setattr(MODULE, "download", download)
    monkeypatch.setattr(MODULE.lzma, "LZMAFile", open_decoder)
    monkeypatch.setattr(MODULE, "root_partition_range", lambda _: (0, 4))
    monkeypatch.setattr(MODULE, "copy_range", copy)
    monkeypatch.setattr(MODULE, "patch_rootfs", lambda *_args: calls.append("patch"))
    monkeypatch.setattr(MODULE, "normalize_rootfs", normalize)
    monkeypatch.setattr(MODULE, "newest_boot_file", lambda _tool, _root, prefix: prefix + "cloud")

    def dump(_tool, _root, source_name, destination):
        # The marker names complete files only, so it must not exist yet.
        assert not (output / MODULE.GUEST_ASSETS_MARKER).exists()
        destination.write_bytes(source_name.encode())
        calls.append("dump")

    monkeypatch.setattr(MODULE, "dump_boot_file", dump)
    if failure:
        with pytest.raises(SystemExit, match="SHA512"):
            MODULE.main()
        assert calls == (["SHA512SUMS"] if failure == "manifest" else ["SHA512SUMS", name])
        assert not (output / MODULE.GUEST_ASSETS_MARKER).exists()
        assert capsys.readouterr().out == ""
    else:
        MODULE.main()
        assert calls == ["SHA512SUMS", name, "decode", "copy", "patch", "normalize", "dump", "dump"]
        assert (output / "guest-assets.json").read_bytes() == (
            b'{"guest_isa": "aarch64", "initrd": "initrd-aarch64.img", '
            b'"kernel": "vmlinux-aarch64", "rootfs": "rootfs-aarch64.ext4", "schema_version": 1}\n'
        )
        streams = capsys.readouterr()
        assert streams.out == f"{output.resolve()}\n"
        assert "guest-assets.json" in streams.err


def _write_ext4_geometry(path: Path, size: int) -> None:
    """Synthetic metadata for control-flow tests, not a valid filesystem."""
    with path.open("w+b") as out:
        out.truncate(size)
        out.seek(1024)
        superblock = bytearray(1024)
        struct.pack_into("<H", superblock, 56, 0xEF53)
        struct.pack_into("<I", superblock, 24, 2)
        struct.pack_into("<I", superblock, 4, size // 4096)
        out.write(superblock)


@pytest.mark.parametrize("precheck", [0, 1])
def test_normalize_rootfs_checks_then_resizes_before_truncating(
    monkeypatch, tmp_path: Path, precheck: int
) -> None:
    assert MODULE.NORMALIZED_ROOTFS_BYTES == 1536 * 1024 * 1024
    target = 1024 * 1024
    monkeypatch.setattr(MODULE, "NORMALIZED_ROOTFS_BYTES", target)
    rootfs = tmp_path / "rootfs.ext4"
    _write_ext4_geometry(rootfs, 2 * target)
    calls = []

    def fake_run(args, *, check=True):
        staged = Path(args[1] if args[0] == "resize2fs" else args[-1])
        assert staged != rootfs
        assert rootfs.stat().st_size == 2 * target
        assert staged.stat().st_mode & 0o077 == 0
        if not calls and rootfs.stat().st_blocks * 512 < target:
            assert staged.stat().st_blocks * 512 < staged.stat().st_size
        calls.append((args[:-1] if args[0] != "resize2fs" else [args[0], args[-1]], check))
        if args[0] == "resize2fs":
            assert staged.stat().st_size == 2 * target
            assert args[-1] == "1M"
            # Simulate an implementation that resizes the filesystem but leaves
            # the containing file's length alone. Truncation must follow this.
            with staged.open("r+b") as out:
                out.seek(1024 + 4)
                out.write(struct.pack("<I", target // 4096))
        elif len(calls) == 4:
            assert staged.stat().st_size == target
        return subprocess.CompletedProcess(args, precheck if len(calls) == 1 else 0, "", "")

    monkeypatch.setattr(MODULE, "run", fake_run)
    MODULE.normalize_rootfs(rootfs, "e2fsck", "resize2fs")

    assert rootfs.stat().st_size == target
    assert calls == [
        (["e2fsck", "-f", "-p"], False),
        (["e2fsck", "-f", "-n"], True),
        (["resize2fs", "1M"], True),
        (["e2fsck", "-f", "-n"], True),
    ]
    assert not list(tmp_path.glob(".*.tmp"))


@pytest.mark.parametrize("failure", ["precheck2", "precheck4", "precheck8", "clean_check", "resize", "geometry", "short_file", "final_check", "replaced"])
def test_normalize_rootfs_failure_preserves_original(
    monkeypatch, tmp_path: Path, failure: str
) -> None:
    target = 1024 * 1024
    monkeypatch.setattr(MODULE, "NORMALIZED_ROOTFS_BYTES", target)
    rootfs = tmp_path / "rootfs.ext4"
    _write_ext4_geometry(rootfs, 2 * target)
    original = rootfs.read_bytes()
    calls = []

    def fake_run(args, *, check=True):
        calls.append(args)
        staged = Path(args[1] if args[0] == "resize2fs" else args[-1])
        if len(calls) == 1 and failure.startswith("precheck"):
            return subprocess.CompletedProcess(args, int(failure[-1]), "", "fsck failed")
        if (failure, len(calls)) in [("clean_check", 2), ("resize", 3), ("final_check", 4)]:
            raise subprocess.CalledProcessError(4, args, stderr="failed")
        if args[0] == "resize2fs":
            if failure == "replaced":
                staged.unlink()
                _write_ext4_geometry(staged, target)
            elif failure != "geometry":
                with staged.open("r+b") as out:
                    out.seek(1024 + 4)
                    out.write(struct.pack("<I", target // 4096))
                    if failure == "short_file":
                        out.truncate(target // 2)
        return subprocess.CompletedProcess(args, 0, "", "")

    monkeypatch.setattr(MODULE, "run", fake_run)
    with pytest.raises((SystemExit, subprocess.CalledProcessError)):
        MODULE.normalize_rootfs(rootfs, "e2fsck", "resize2fs")
    assert rootfs.read_bytes() == original
    assert not list(tmp_path.glob(".*.tmp"))


@pytest.mark.parametrize("field,value", [(56, 0), (24, 32), (4, 0), (4, 0xFFFFFFFF)])
def test_ext4_geometry_rejects_invalid_or_unbacked_size(tmp_path: Path, field, value) -> None:
    path = tmp_path / "rootfs.ext4"
    _write_ext4_geometry(path, 8192)
    with path.open("r+b") as out:
        out.seek(1024 + field)
        out.write(struct.pack("<H" if field == 56 else "<I", value))
        out.flush()
        with pytest.raises(SystemExit):
            MODULE.ext4_filesystem_bytes(out)


def test_ext4_geometry_honors_64bit_feature_flag(tmp_path: Path) -> None:
    path = tmp_path / "rootfs.ext4"
    _write_ext4_geometry(path, 8192)
    with path.open("r+b") as out:
        out.seek(1024 + 336)
        out.write(struct.pack("<I", 1))
        out.flush()
        assert MODULE.ext4_filesystem_bytes(out) == 8192
        out.seek(1024 + 96)
        out.write(struct.pack("<I", 0x80))
        out.flush()
        with pytest.raises(SystemExit, match="exceeds"):
            MODULE.ext4_filesystem_bytes(out)


def test_normalize_rootfs_rejects_symlink_before_tools(monkeypatch, tmp_path: Path) -> None:
    target = tmp_path / "original.ext4"
    target.write_bytes(b"untouched")
    rootfs = tmp_path / "rootfs.ext4"
    rootfs.symlink_to(target)
    monkeypatch.setattr(MODULE, "run", lambda *_args, **_kwargs: pytest.fail("tool invoked"))
    with pytest.raises(SystemExit, match="non-symlinked"):
        MODULE.normalize_rootfs(rootfs, "e2fsck", "resize2fs")
    assert target.read_bytes() == b"untouched"


def test_main_normalization_failure_removes_stale_marker_and_stops_publication(
    monkeypatch, tmp_path: Path, capsys
) -> None:
    output = tmp_path / "assets"
    output.mkdir(mode=0o700)
    (output / "guest-assets.json").write_text("stale success")
    monkeypatch.setattr(MODULE, "parse_args", lambda: MODULE.argparse.Namespace(
        output_dir=output, force=False,
    ))
    monkeypatch.setattr(MODULE, "host_asset_arch", lambda: ("arm64", "aarch64", "rootfs-aarch64"))
    monkeypatch.setattr(MODULE, "find_tool", lambda name: name)
    for name in ("verify_checksum_manifest", "patch_rootfs"):
        monkeypatch.setattr(MODULE, name, lambda *_args: None)
    monkeypatch.setattr(MODULE, "download", lambda _url, path: path.write_bytes(b"download"))
    monkeypatch.setattr(MODULE, "extract_disk", lambda _archive, disk, _force: disk.write_bytes(b"disk"))
    monkeypatch.setattr(MODULE, "copy_range", lambda _disk, rootfs, *_args: rootfs.write_bytes(b"extracted root"))
    monkeypatch.setattr(MODULE, "root_partition_range", lambda _: (0, 1))

    def fail_normalization(*_args):
        assert not (output / "disk.raw").exists()
        raise SystemExit("normalization failed")

    monkeypatch.setattr(MODULE, "normalize_rootfs", fail_normalization)
    for name in ("newest_boot_file", "dump_boot_file", "write_marker"):
        monkeypatch.setattr(MODULE, name, lambda *_args: pytest.fail("published after failed resize"))
    with pytest.raises(SystemExit, match="normalization failed"):
        MODULE.main()
    assert not (output / "guest-assets.json").exists()
    assert capsys.readouterr().out == ""
    assert (output / MODULE.debian_archive_name("arm64")).read_bytes() == b"download"
    assert (output / "rootfs-aarch64.ext4").read_bytes() == b"extracted root"


def test_debian_archive_name_uses_pinned_build_suffix() -> None:
    assert (
        MODULE.debian_archive_name("arm64")
        == "debian-12-genericcloud-arm64-20260413-2447.tar.xz"
    )


def test_parse_args_uses_host_arch_and_tmpdir_for_default_output(
    monkeypatch, tmp_path: Path
) -> None:
    monkeypatch.setattr(MODULE, "host_asset_arch", lambda: ("arm64", "aarch64", "rootfs-aarch64"))
    monkeypatch.setenv("TMPDIR", str(tmp_path))
    monkeypatch.setattr(sys, "argv", ["prepare"])

    args = MODULE.parse_args()

    owner_tag = str(os.geteuid()) if hasattr(os, "geteuid") else "user"
    assert args.output_dir == tmp_path / f"iroha-inrou-portable-assets-{owner_tag}" / "aarch64"
    assert args.force is False


def test_parse_args_accepts_overrides(monkeypatch, tmp_path: Path) -> None:
    output_dir = tmp_path / "assets"
    monkeypatch.setattr(MODULE, "host_asset_arch", lambda: ("amd64", "x86_64", "rootfs-x86_64"))
    monkeypatch.setattr(
        sys,
        "argv",
        [
            "prepare",
            "--output-dir",
            str(output_dir),
            "--force",
        ],
    )

    args = MODULE.parse_args()

    assert args.output_dir == output_dir
    assert args.force is True


def test_host_asset_arch_maps_x86_64(monkeypatch) -> None:
    monkeypatch.setattr(MODULE.platform, "machine", lambda: "x86_64")

    assert MODULE.host_asset_arch() == ("amd64", "x86_64", "rootfs-x86_64")


def test_host_asset_arch_maps_arm64(monkeypatch) -> None:
    monkeypatch.setattr(MODULE.platform, "machine", lambda: "arm64")

    assert MODULE.host_asset_arch() == ("arm64", "aarch64", "rootfs-aarch64")


def test_host_asset_arch_rejects_unsupported_arch(monkeypatch) -> None:
    monkeypatch.setattr(MODULE.platform, "machine", lambda: "mips64")

    try:
        MODULE.host_asset_arch()
    except SystemExit as error:
        assert "unsupported host architecture" in str(error)
        assert "mips64" in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("unsupported host architecture was accepted")


def test_find_tool_prefers_path_resolution(monkeypatch) -> None:
    monkeypatch.setattr(MODULE.shutil, "which", lambda name: f"/usr/bin/{name}")

    assert MODULE.find_tool("debugfs") == "/usr/bin/debugfs"


def test_find_tool_falls_back_to_known_e2fsprogs_locations(monkeypatch) -> None:
    expected = "/opt/homebrew/sbin/debugfs"
    monkeypatch.setattr(MODULE.shutil, "which", lambda _name: None)
    monkeypatch.setattr(MODULE.Path, "is_file", lambda self: str(self) == expected)
    monkeypatch.setattr(MODULE.os, "access", lambda path, _mode: str(path) == expected)

    assert MODULE.find_tool("debugfs") == expected


def test_find_tool_reports_missing_tool(monkeypatch) -> None:
    monkeypatch.setattr(MODULE.shutil, "which", lambda _name: None)
    monkeypatch.setattr(MODULE.Path, "is_file", lambda _self: False)

    try:
        MODULE.find_tool("debugfs")
    except SystemExit as error:
        assert "required e2fsprogs tool `debugfs` was not found" in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("missing e2fsprogs tool was accepted")






def test_run_invokes_subprocess_with_text_capture(monkeypatch) -> None:
    calls = []

    def fake_run(
        args: list[str],
        *,
        check: bool,
        text: bool,
        capture_output: bool,
    ) -> subprocess.CompletedProcess[str]:
        calls.append((args, check, text, capture_output))
        return subprocess.CompletedProcess(args, 0, "stdout", "stderr")

    monkeypatch.setattr(MODULE.subprocess, "run", fake_run)

    result = MODULE.run(["tool", "--flag"], check=False)

    assert result.stdout == "stdout"
    assert calls == [(["tool", "--flag"], False, True, True)]










def test_download_reuses_existing_destination_without_network(monkeypatch, tmp_path: Path) -> None:
    destination = tmp_path / "asset.tar.xz"
    destination.write_bytes(b"existing")

    def fail_urlopen(_url: str):
        raise AssertionError("download should not fetch existing destination")

    monkeypatch.setattr(MODULE, "open_https_download", fail_urlopen)

    MODULE.download(f"{MODULE.default_image_base_url()}/SHA512SUMS", destination)

    assert destination.read_bytes() == b"existing"


class _DownloadResponse(io.BytesIO):
    def __init__(self, body: bytes, length: str | None = None, status: int = 200):
        super().__init__(body)
        self.status = status
        self.headers = {"Content-Length": length} if length is not None else {}


def test_download_writes_temporary_file_then_replaces_destination(
    monkeypatch, tmp_path: Path
) -> None:
    calls = []

    def fake_urlopen(url: str) -> _DownloadResponse:
        calls.append(url)
        return _DownloadResponse(b"downloaded", "10")

    monkeypatch.setattr(MODULE, "open_https_download", fake_urlopen)
    destination = tmp_path / "nested" / "asset.tar.xz"

    MODULE.download(f"{MODULE.default_image_base_url()}/SHA512SUMS", destination)

    assert calls == [f"{MODULE.default_image_base_url()}/SHA512SUMS"]
    assert destination.read_bytes() == b"downloaded"
    assert not destination.with_suffix(".xz.tmp").exists()


@pytest.mark.parametrize("length,status", [("100", 200), ("invalid", 200), ("4", 206)])
def test_download_discards_partial_response_and_can_retry(monkeypatch, tmp_path, length, status):
    destination = tmp_path / "SHA512SUMS"
    url = f"{MODULE.default_image_base_url()}/SHA512SUMS"
    replies = iter([_DownloadResponse(b"part", length, status), _DownloadResponse(b"complete")])
    monkeypatch.setattr(MODULE, "open_https_download", lambda _: next(replies))
    with pytest.raises(SystemExit, match="Debian guest download"):
        MODULE.download(url, destination)
    assert list(tmp_path.iterdir()) == []
    MODULE.download(url, destination)
    assert destination.read_bytes() == b"complete"


def test_download_rejects_symlinked_destination(monkeypatch, tmp_path: Path) -> None:
    target = tmp_path / "target"
    target.write_bytes(b"attacker-controlled")
    destination = tmp_path / "asset.tar.xz"
    destination.symlink_to(target)

    def fail_urlopen(_url: str):
        raise AssertionError("symlinked destination must fail before network access")

    monkeypatch.setattr(MODULE, "open_https_download", fail_urlopen)

    try:
        MODULE.download(f"{MODULE.default_image_base_url()}/SHA512SUMS", destination)
    except SystemExit as error:
        assert "symlinked download destination" in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("symlinked download destination was accepted")
    assert target.read_bytes() == b"attacker-controlled"


def test_download_ignores_preplanted_legacy_temporary_symlink(
    monkeypatch, tmp_path: Path
) -> None:
    target = tmp_path / "target"
    target.write_bytes(b"keep")
    destination = tmp_path / "asset.tar.xz"
    destination.with_suffix(".xz.tmp").symlink_to(target)
    response = _DownloadResponse(b"verified-download")
    monkeypatch.setattr(MODULE, "open_https_download", lambda _url: response)

    MODULE.download(f"{MODULE.default_image_base_url()}/SHA512SUMS", destination)

    assert destination.read_bytes() == b"verified-download"
    assert target.read_bytes() == b"keep"


def test_prepare_output_directory_rejects_symlink(tmp_path: Path) -> None:
    target = tmp_path / "target"
    target.mkdir()
    output = tmp_path / "assets"
    output.symlink_to(target, target_is_directory=True)

    try:
        MODULE.prepare_output_directory(output)
    except SystemExit as error:
        assert "symlinked Inrou asset output directory" in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("symlinked output directory was accepted")


def test_prepare_output_directory_rejects_other_writable_mode(tmp_path: Path) -> None:
    output = tmp_path / "assets"
    output.mkdir(mode=0o700)
    output.chmod(0o707)

    try:
        MODULE.prepare_output_directory(output)
    except SystemExit as error:
        assert "must not be group/other writable" in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("other-writable output directory was accepted")


def test_remove_cached_download_rejects_symlink(tmp_path: Path) -> None:
    target = tmp_path / "target"
    target.write_bytes(b"keep")
    cached = tmp_path / "SHA512SUMS"
    cached.symlink_to(target)

    try:
        MODULE.remove_cached_download(cached)
    except SystemExit as error:
        assert "symlinked cached download" in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("symlinked cached download was removed")
    assert target.read_bytes() == b"keep"


@pytest.mark.parametrize("replace", [False, True])
def test_verified_archive_snapshot_isolated_from_cache_changes(monkeypatch, tmp_path, replace):
    archive = tmp_path / "archive.tar.xz"
    payload = b"0123456789abcdef" * 70_000 + b"tail"
    _pin_archive(monkeypatch, archive, payload)
    with MODULE.open_verified_archive(archive) as snapshot:
        if replace:
            replacement = tmp_path / "replacement"
            replacement.write_bytes(b"replaced cache")
            replacement.replace(archive)
        else:
            archive.write_bytes(b"rewritten cache")
        assert snapshot.read() == payload
    assert list(tmp_path.iterdir()) == [archive]


@pytest.mark.parametrize("has_pin", [False, True])
def test_verified_archive_requires_exact_pinned_digest(monkeypatch, tmp_path, has_pin):
    archive = tmp_path / "archive.tar.xz"
    archive.write_bytes(b"changed archive")
    monkeypatch.setattr(MODULE, "PINNED_ARCHIVE_SHA512", {archive.name: "0" * 128} if has_pin else {})
    reason = "pinned SHA512 mismatch" if has_pin else "no pinned SHA512 digest"
    with pytest.raises(SystemExit, match=reason) as exc:
        with MODULE.open_verified_archive(archive):
            pytest.fail("unverified archive yielded")
    assert archive.name in str(exc.value)
    if not has_pin:
        assert "refusing noncanonical Debian guest assets" in str(exc.value)


@pytest.mark.parametrize("sparse", [False, True])
def test_extract_disk_preserves_logical_bytes_and_trailing_hole(monkeypatch, tmp_path, sparse):
    # A leading hole, two short extents, and a partially filled last output chunk.
    logical_size = 3 * 1024 * 1024 + 17
    first, second = 35, 1024 * 1024 + 1
    expected = bytearray(logical_size)
    expected[first:first + 2] = b"ab"
    expected[second:second + 3] = b"cde"
    member = tarfile.TarInfo("nested/disk.raw")
    if sparse:
        payload = b"abcde"
        member.pax_headers = {
            "GNU.sparse.map": f"{first},2,{second},3",
            "GNU.sparse.size": str(logical_size),
        }
    else:
        payload = expected
    member.size = len(payload)
    archive = tmp_path / "image.tar.xz"
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w:xz", format=tarfile.PAX_FORMAT) as tar:
        tar.addfile(tarfile.TarInfo("metadata"))
        tar.addfile(member, io.BytesIO(payload))
        tar.addfile(tarfile.TarInfo("manifest"))
    _pin_archive(monkeypatch, archive, stream.getvalue())
    disk = tmp_path / "disk.raw"
    MODULE.extract_disk(archive, disk, force=True)
    assert disk.stat().st_size == logical_size
    assert disk.read_bytes() == expected
    # Check allocation on filesystems that support a trailing hole of this size.
    reference = tmp_path / "sparse-reference"
    with reference.open("wb") as stream:
        stream.write(expected[:2 * 1024 * 1024])
        stream.truncate(logical_size)
    if reference.stat().st_blocks * 512 < logical_size:
        assert disk.stat().st_blocks * 512 < logical_size


@pytest.mark.parametrize("case", [
    "absent", "not_regular", "duplicate", "bad_header", "short_header",
    "no_terminator", "one_zero_block", "trailing_payload", "truncated_xz",
])
def test_extract_disk_failure_preserves_output_and_removes_staging(monkeypatch, tmp_path, case):
    archive = tmp_path / "image.tar.xz"
    disk = tmp_path / "disk.raw"
    disk.write_bytes(b"previous disk")
    record = _tar_record("disk.raw", b"content") + _tar_record("metadata", b"late")
    end = bytes(2 * tarfile.BLOCKSIZE)
    link = tarfile.TarInfo("disk.raw")
    link.type, link.linkname = tarfile.SYMTYPE, "elsewhere.raw"
    cases = {
        "absent": (_tar_record("metadata", b"x") + end, SystemExit, "does not contain disk.raw"),
        "not_regular": (link.tobuf() + end, SystemExit, "exactly one regular disk.raw"),
        "duplicate": (record + _tar_record("other/disk.raw", b"duplicate") + end,
                      SystemExit, "exactly one regular disk.raw"),
        "bad_header": (record + b"x" * tarfile.BLOCKSIZE + end, tarfile.ReadError, "header"),
        "short_header": (record + b"truncated header", tarfile.ReadError, "header"),
        "no_terminator": (record, tarfile.ReadError, "header"),
        "one_zero_block": (record + bytes(tarfile.BLOCKSIZE), tarfile.ReadError, "terminator"),
        "trailing_payload": (record + end + _tar_record("hidden", b"x"), tarfile.ReadError, "nonzero"),
        "truncated_xz": (record + end, EOFError, "end-of-stream"),
    }
    raw_tar, error, message = cases[case]
    compressed = lzma.compress(raw_tar)
    _pin_archive(monkeypatch, archive, compressed[:-8] if case == "truncated_xz" else compressed)
    with pytest.raises(error, match=message) as exc:
        MODULE.extract_disk(archive, disk, force=True)
    if case == "absent":
        assert str(archive) in str(exc.value)
    assert disk.read_bytes() == b"previous disk"
    assert set(tmp_path.iterdir()) == {archive, disk}


def test_extract_disk_reuses_existing_disk_when_not_forced(tmp_path: Path) -> None:
    archive = tmp_path / "missing.tar.xz"
    disk = tmp_path / "disk.raw"
    disk.write_bytes(b"existing")

    MODULE.extract_disk(archive, disk, force=False)

    assert disk.read_bytes() == b"existing"


def test_root_partition_range_selects_largest_non_efi_partition(tmp_path: Path) -> None:
    disk = tmp_path / "disk.raw"
    linux_root_guid = "0fc63daf-8483-4772-8e79-3d69d8477de4"
    _write_gpt_disk(
        disk,
        [
            _gpt_entry(MODULE.EFI_SYSTEM_PARTITION, 127, 250),
            _gpt_entry(linux_root_guid, 34, 40),
            _gpt_entry(linux_root_guid, 50, 80),
            _gpt_entry(linux_root_guid, 90, 120),
        ],
    )

    assert MODULE.root_partition_range(disk) == (
        50 * MODULE.SECTOR_SIZE,
        31 * MODULE.SECTOR_SIZE,
    )


def test_root_partition_range_rejects_missing_gpt_header(tmp_path: Path) -> None:
    disk = tmp_path / "disk.raw"
    disk.write_bytes(b"not-gpt".ljust(MODULE.SECTOR_SIZE * 2, b"\0"))

    try:
        MODULE.root_partition_range(disk)
    except SystemExit as error:
        assert "does not contain a GPT header" in str(error)
        assert str(disk) in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("disk without GPT header was accepted")


def test_root_partition_range_rejects_disk_without_non_efi_root(tmp_path: Path) -> None:
    disk = tmp_path / "disk.raw"
    _write_gpt_disk(
        disk,
        [
            _gpt_entry("00000000-0000-0000-0000-000000000000", 0, 0),
            _gpt_entry(MODULE.EFI_SYSTEM_PARTITION, 40, 50),
        ],
    )

    try:
        MODULE.root_partition_range(disk)
    except SystemExit as error:
        assert "does not contain a non-EFI root partition" in str(error)
        assert str(disk) in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("disk without root partition was accepted")


@pytest.mark.parametrize("offset", [512 + 16, 2 * 512 + 56])
def test_root_partition_range_rejects_bad_checksums(tmp_path: Path, offset: int) -> None:
    disk = tmp_path / "disk.raw"
    _write_gpt_disk(disk, [_gpt_entry("0fc63daf-8483-4772-8e79-3d69d8477de4", 50, 80)])
    with disk.open("r+b") as stream:
        stream.seek(offset)
        value = stream.read(1)[0]
        stream.seek(offset)
        stream.write(bytes([value ^ 1]))
    with pytest.raises(SystemExit, match="CRC32 mismatch"):
        MODULE.root_partition_range(disk)


@pytest.mark.parametrize(("field", "value"), [
    (24, 0), (32, 999), (40, 16), (48, 320), (72, 1), (72, 3),
    (80, 0), (80, 0xFFFFFFFF), (84, 0), (84, 192),
])
def test_root_partition_range_rejects_invalid_header_geometry(tmp_path, field, value) -> None:
    disk = tmp_path / "disk.raw"
    _write_gpt_disk(disk, [_gpt_entry("0fc63daf-8483-4772-8e79-3d69d8477de4", 50, 80)])
    with disk.open("r+b") as stream:
        stream.seek(512)
        header = bytearray(stream.read(512))
        struct.pack_into("<Q" if field < 80 else "<I", header, field, value)
        struct.pack_into("<I", header, 16, 0)
        struct.pack_into("<I", header, 16, zlib.crc32(header[:92]))
        stream.seek(512)
        stream.write(header)
    with pytest.raises(SystemExit, match="GPT.*(geometry|dimensions)"):
        MODULE.root_partition_range(disk)


@pytest.mark.parametrize(("first", "last"), [(33, 35), (75, 74), (75, 290), (50, 60)])
def test_root_partition_range_rejects_invalid_or_overlapping_extents(tmp_path, first, last) -> None:
    disk = tmp_path / "disk.raw"
    _write_gpt_disk(disk, [
        _gpt_entry("0fc63daf-8483-4772-8e79-3d69d8477de4", 40, 50),
        _gpt_entry(MODULE.EFI_SYSTEM_PARTITION, first, last),
    ])
    with pytest.raises(SystemExit, match="GPT partition extent"):
        MODULE.root_partition_range(disk)


@pytest.mark.parametrize(("count", "stride"), [(1025, 128), (3, 131072)])
def test_root_partition_range_streams_entry_table(tmp_path, monkeypatch, count, stride) -> None:
    disk = tmp_path / "disk.raw"
    first = 2 + (count * stride + 511) // 512
    # The only used entry starts beyond the first read batch in both layouts.
    empty = bytes(128)
    entry = _gpt_entry("0fc63daf-8483-4772-8e79-3d69d8477de4", first, first)
    _write_gpt_disk(disk, [empty] * (count - 1) + [entry], count=count, stride=stride)
    requests = []

    class BoundedReader(io.BufferedReader):
        def read(self, size=-1):
            assert 0 < size <= 64 * 1024
            requests.append(size)
            return super().read(size)

    with BoundedReader(io.FileIO(disk)) as reader:
        monkeypatch.setattr(Path, "open", lambda self, mode: reader)
        assert MODULE.root_partition_range(disk) == (first * 512, 512)
    assert sum(requests) == 512 + count * stride


@pytest.mark.parametrize("extra_bytes", [1, 512])
def test_root_partition_range_requires_image_to_end_at_backup_lba(tmp_path, extra_bytes) -> None:
    disk = tmp_path / "disk.raw"
    _write_gpt_disk(disk, [_gpt_entry("0fc63daf-8483-4772-8e79-3d69d8477de4", 50, 80)])
    with disk.open("ab") as stream:
        stream.write(bytes(extra_bytes))
    with pytest.raises(SystemExit, match="sector-aligned|geometry"):
        MODULE.root_partition_range(disk)


def test_copy_range_extracts_requested_slice(tmp_path: Path) -> None:
    source = tmp_path / "disk.raw"
    destination = tmp_path / "rootfs.ext4"
    source.write_bytes(b"0123456789")

    MODULE.copy_range(source, destination, offset=2, length=4, force=True)

    assert destination.read_bytes() == b"2345"


def test_sparse_copy_detects_short_read_after_a_zero_chunk(tmp_path: Path) -> None:
    disk = tmp_path / "disk.raw"
    disk.write_bytes(b"previous disk")
    chunk = bytes(1024 * 1024)
    with pytest.raises(SystemExit, match="unexpected EOF"):
        with MODULE.atomic_output(disk) as output:
            MODULE._copy_sparse_image(io.BytesIO(chunk), output, len(chunk) + 1, disk)
    assert disk.read_bytes() == b"previous disk"
    assert list(tmp_path.iterdir()) == [disk]


def test_copy_range_reuses_existing_destination_when_not_forced(tmp_path: Path) -> None:
    source = tmp_path / "missing.raw"
    destination = tmp_path / "rootfs.ext4"
    destination.write_bytes(b"existing")

    MODULE.copy_range(source, destination, offset=0, length=4, force=False)

    assert destination.read_bytes() == b"existing"


def test_copy_range_rejects_unexpected_eof(tmp_path: Path) -> None:
    source = tmp_path / "disk.raw"
    destination = tmp_path / "rootfs.ext4"
    source.write_bytes(b"short")

    try:
        MODULE.copy_range(source, destination, offset=2, length=8, force=True)
    except SystemExit as error:
        assert "unexpected EOF" in str(error)
        assert str(source) in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("short disk image was accepted")


def test_newest_boot_file_prefers_cloud_suffix_and_highest_name(monkeypatch, tmp_path: Path) -> None:
    listing = (
        "/vmlinuz-6.1.0-1-amd64/"
        "/vmlinuz-6.1.0-2-cloud-amd64/"
        "/vmlinuz-6.1.0-1-cloud-amd64/"
    )
    monkeypatch.setattr(MODULE, "debugfs_stdout", lambda *_args: listing)

    assert MODULE.newest_boot_file("/usr/sbin/debugfs", tmp_path / "rootfs.ext4", "vmlinuz-") == (
        "vmlinuz-6.1.0-2-cloud-amd64"
    )


def test_newest_boot_file_rejects_missing_prefix(monkeypatch, tmp_path: Path) -> None:
    monkeypatch.setattr(MODULE, "debugfs_stdout", lambda *_args: "/initrd.img-6.1.0/")
    rootfs = tmp_path / "rootfs.ext4"

    try:
        MODULE.newest_boot_file("/usr/sbin/debugfs", rootfs, "vmlinuz-")
    except SystemExit as error:
        assert "unable to find /boot/vmlinuz-*" in str(error)
        assert str(rootfs) in str(error)
    else:  # pragma: no cover - defensive assertion
        raise AssertionError("missing boot file prefix was accepted")


def _marker_assets(directory: Path) -> dict[str, Path]:
    assets = {role: directory / name for role, name in (
        ("kernel", "vmlinux-x86_64"), ("rootfs", "rootfs-x86_64.ext4"), ("initrd", "initrd-x86_64.img"),
    )}
    for path in assets.values():
        path.write_bytes(b"asset")
    return assets


def test_write_marker_names_files_relative_to_the_directory(tmp_path: Path) -> None:
    MODULE.write_marker(tmp_path, "x86_64", **_marker_assets(tmp_path))

    marker = (tmp_path / "guest-assets.json").read_bytes()
    assert marker.endswith(b"}\n") and marker.isascii()
    fields = json.loads(marker)
    assert fields == {
        "schema_version": 1,
        "guest_isa": "x86_64",
        "kernel": "vmlinux-x86_64",
        "rootfs": "rootfs-x86_64.ext4",
        "initrd": "initrd-x86_64.img",
    }
    assert list(fields) == sorted(fields)


@pytest.mark.parametrize("role", ["kernel", "rootfs", "initrd"])
@pytest.mark.parametrize("case", ["missing", "empty", "symlink", "elsewhere"])
def test_write_marker_refuses_incomplete_assets(tmp_path: Path, role, case) -> None:
    directory = tmp_path / "assets"
    directory.mkdir()
    assets = _marker_assets(directory)
    asset = assets[role]
    outside = tmp_path / asset.name
    outside.write_bytes(b"asset")
    if case == "missing":
        asset.unlink()
    elif case == "empty":
        asset.write_bytes(b"")
    elif case == "symlink":
        asset.unlink()
        asset.symlink_to(outside)
    else:
        assets[role] = outside
    with pytest.raises(SystemExit, match=f"guest {role}"):
        MODULE.write_marker(directory, "x86_64", **assets)
    assert not (directory / "guest-assets.json").exists()


def test_debugfs_word_quotes_spaces_and_rejects_control_characters() -> None:
    assert MODULE.debugfs_word("/tmp/guest assets/a") == '"/tmp/guest assets/a"'
    assert MODULE.debugfs_word('a"b') == '"a""b"'
    for value in ("a\nrm /etc/passwd", "a\0b", "a\x7f"):
        with pytest.raises(SystemExit, match="control characters"):
            MODULE.debugfs_word(value)


class _FakeDebugfs:
    """Model debugfs requests, which exit 0 whether or not they succeed."""

    def __init__(self, fstab: str = "UUID=old / ext4 defaults 0 1\n", broken: str = "") -> None:
        self.fstab, self.broken, self.boot = fstab, broken, {}
        self.calls: list[list[str]] = []

    def __call__(self, args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
        self.calls.append(args)
        stdout = ""
        if args[0] == "/sbin/debugfs":
            words = MODULE.re.findall(r'"((?:[^"]|"")*)"|(\S+)', args[args.index("-R") + 1])
            request = [quoted.replace('""', '"') or bare for quoted, bare in words]
            if request[0] == "cat":
                stdout = self.fstab
            elif request[0] == "ls":
                stdout = "".join(
                    f"/{12 + index}/100644/0/0/{name}/{len(data)}/\n"
                    for index, (name, data) in enumerate(self.boot.items())
                )
            elif request[0] == self.broken:
                pass
            elif request[0] == "rm":
                self.fstab = ""
            elif request[0] == "write" and not self.fstab:
                self.fstab = Path(request[1]).read_text(encoding="utf-8")
            elif request[0] == "dump":
                data = self.boot[request[2].removeprefix("/boot/")]
                Path(request[3]).write_bytes(data[:-1] if self.broken == "short dump" else data)
        return subprocess.CompletedProcess(args, 0, stdout, "")


FSTAB = "LABEL=rootfs-aarch64 / ext4 rw,discard,errors=remount-ro,x-systemd.growfs 0 1\n"


def test_patch_rootfs_sets_label_and_replaces_fstab(monkeypatch, tmp_path: Path) -> None:
    directory = tmp_path / "guest assets"
    directory.mkdir()
    tool = _FakeDebugfs()
    monkeypatch.setattr(MODULE, "run", tool)
    rootfs = directory / "rootfs.ext4"

    MODULE.patch_rootfs(rootfs, "rootfs-aarch64", "/sbin/debugfs", "/sbin/tune2fs")

    assert tool.fstab == FSTAB
    assert tool.calls == [
        ["/sbin/tune2fs", "-L", "rootfs-aarch64", str(rootfs)],
        ["/sbin/debugfs", "-w", "-R", "rm /etc/fstab", str(rootfs)],
        ["/sbin/debugfs", "-w", "-R", f'write "{directory / "fstab"}" /etc/fstab', str(rootfs)],
        ["/sbin/debugfs", "-R", "cat /etc/fstab", str(rootfs)],
    ]


@pytest.mark.parametrize("broken", ["rm", "write"])
def test_patch_rootfs_rejects_an_edit_that_debugfs_reported_as_success(
    monkeypatch, tmp_path: Path, broken
) -> None:
    monkeypatch.setattr(MODULE, "run", _FakeDebugfs(broken=broken))
    with pytest.raises(SystemExit, match="did not install the guest /etc/fstab"):
        MODULE.patch_rootfs(tmp_path / "rootfs.ext4", "rootfs-aarch64", "/sbin/debugfs", "/sbin/tune2fs")


def test_debugfs_stdout_returns_captured_stdout(monkeypatch, tmp_path: Path) -> None:
    calls = []

    def fake_run(args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
        calls.append((args, check))
        return subprocess.CompletedProcess(args, 0, "debugfs listing", "")

    monkeypatch.setattr(MODULE, "run", fake_run)
    rootfs = tmp_path / "rootfs.ext4"

    assert MODULE.debugfs_stdout("/sbin/debugfs", "ls -p /boot", rootfs) == "debugfs listing"
    assert calls == [(["/sbin/debugfs", "-R", "ls -p /boot", str(rootfs)], True)]


def test_dump_boot_file_replaces_existing_destination(monkeypatch, tmp_path: Path) -> None:
    tool = _FakeDebugfs()
    tool.boot = {"vmlinuz-cloud": b"kernel", "vmlinuz-cloud.sig": b"other"}
    monkeypatch.setattr(MODULE, "run", tool)
    rootfs = tmp_path / "rootfs.ext4"
    destination = tmp_path / "guest vmlinux"
    destination.write_bytes(b"stale")

    MODULE.dump_boot_file("/sbin/debugfs", rootfs, "vmlinuz-cloud", destination)

    assert destination.read_bytes() == b"kernel"
    assert tool.calls[0] == [
        "/sbin/debugfs", "-R", f'dump -p "/boot/vmlinuz-cloud" "{destination}"', str(rootfs),
    ]


@pytest.mark.parametrize("broken,boot,message", [
    ("dump", {"vmlinuz-cloud": b"kernel"}, "did not copy all"),
    ("short dump", {"vmlinuz-cloud": b"kernel"}, "did not copy all"),
    ("", {"vmlinuz-cloud": b""}, "not one nonempty regular file"),
    ("dump", {}, "not one nonempty regular file"),
])
def test_dump_boot_file_rejects_missing_short_or_empty_files(
    monkeypatch, tmp_path: Path, broken, boot, message
) -> None:
    tool = _FakeDebugfs(broken=broken)
    tool.boot = boot
    monkeypatch.setattr(MODULE, "run", tool)
    destination = tmp_path / "vmlinux"
    destination.write_bytes(b"stale")
    with pytest.raises(SystemExit, match=message):
        MODULE.dump_boot_file("/sbin/debugfs", tmp_path / "rootfs.ext4", "vmlinuz-cloud", destination)


def test_debugfs_edits_and_dumps_survive_a_real_image(tmp_path: Path) -> None:
    """Exercise the installed e2fsprogs, whose quoting and exit codes the fake models."""
    try:
        debugfs, tune2fs, mke2fs = (MODULE.find_tool(name) for name in ("debugfs", "tune2fs", "mke2fs"))
    except SystemExit:
        pytest.skip("e2fsprogs is not installed")
    directory = tmp_path / 'guest "assets"'
    directory.mkdir()
    rootfs = directory / "rootfs.ext4"
    with rootfs.open("wb") as image:
        image.truncate(8 * 1024 * 1024)
    MODULE.run([mke2fs, "-q", "-F", "-t", "ext4", str(rootfs)])
    kernel = b"kernel" * 4096
    (directory / "old").write_text("UUID=old / ext4 defaults 0 1\n")
    (directory / "boot").write_bytes(kernel)
    for request in (
        "mkdir /etc", "mkdir /boot",
        f"write {MODULE.debugfs_word(directory / 'old')} /etc/fstab",
        f"write {MODULE.debugfs_word(directory / 'boot')} /boot/vmlinuz-cloud",
    ):
        MODULE.run([debugfs, "-w", "-R", request, str(rootfs)])

    MODULE.patch_rootfs(rootfs, "rootfs-aarch64", debugfs, tune2fs)
    assert MODULE.debugfs_stdout(debugfs, "cat /etc/fstab", rootfs) == FSTAB
    name = MODULE.newest_boot_file(debugfs, rootfs, "vmlinuz-")
    MODULE.dump_boot_file(debugfs, rootfs, name, directory / "vmlinux")
    assert (directory / "vmlinux").read_bytes() == kernel

    MODULE.run([debugfs, "-w", "-R", "rm /etc/fstab", str(rootfs)])
    MODULE.run([debugfs, "-w", "-R", "rmdir /etc", str(rootfs)])
    with pytest.raises(SystemExit, match="did not install"):
        MODULE.patch_rootfs(rootfs, "rootfs-aarch64", debugfs, tune2fs)
    with pytest.raises(SystemExit, match="not one nonempty regular file"):
        MODULE.dump_boot_file(debugfs, rootfs, "vmlinuz-absent", directory / "vmlinux")


def test_copy_range_preserves_sparse_partition_at_unaligned_offset(tmp_path: Path) -> None:
    source = tmp_path / "disk.raw"
    destination = tmp_path / "rootfs.ext4"
    offset, length = 137, 7 * 1024 * 1024 + 19
    expected = bytearray(length)
    with source.open("wb") as disk:
        disk.write(b"p" * offset)
        for pos, data in [(7, b"begin"), (4 * 1024 * 1024 + 33, b"interior")]:
            disk.seek(offset + pos)
            disk.write(data)
            expected[pos:pos + len(data)] = data
        disk.seek(offset + length)
        disk.write(b"outside")

    MODULE.copy_range(source, destination, offset, length, force=True)

    assert destination.read_bytes() == expected
    # The source doubles as a probe for sparse-file allocation on this filesystem.
    if getattr(source.stat(), "st_blocks", length) * 512 < length // 2:
        assert destination.stat().st_blocks * 512 < length


def test_copy_range_at_eof_can_publish_an_empty_file(tmp_path: Path) -> None:
    source = tmp_path / "disk.raw"
    destination = tmp_path / "rootfs.ext4"
    source.write_bytes(b"source")
    destination.write_bytes(b"old filesystem")

    MODULE.copy_range(source, destination, source.stat().st_size, 0, force=True)

    assert destination.read_bytes() == b""


@pytest.mark.parametrize(("offset", "length"), [(-1, 1), (1, -1), (1, 8)])
def test_copy_range_invalid_or_truncated_input_keeps_previous_output(
    tmp_path: Path, offset: int, length: int
) -> None:
    source = tmp_path / "disk.raw"
    destination = tmp_path / "rootfs.ext4"
    source.write_bytes(b"abc")
    destination.write_bytes(b"previous filesystem")

    with pytest.raises(SystemExit):
        MODULE.copy_range(source, destination, offset, length, force=True)

    assert destination.read_bytes() == b"previous filesystem"
    assert set(tmp_path.iterdir()) == {source, destination}



