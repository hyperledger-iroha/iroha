#!/usr/bin/env python3
"""Prepare repository-pinned Debian guest assets for Inrou guest qualification.

Requires Python 3.11+, e2fsprogs, and access to Debian's pinned HTTPS image.
The default output is a per-user cache under TMPDIR. Derived assets are rebuilt
on each run. Pass --force to replace the cached Debian inputs.

A complete directory contains `guest-assets.json`, which names the kernel, root
filesystem and initrd. It is removed before a rebuild and published last. The
directory path is the only standard output:

    cargo xtask inrou-guest-qualification --guest-assets-dir DIR
"""

from __future__ import annotations

import argparse
import hashlib
import json
import lzma
import os
import platform
import re
import shutil
import stat
import struct
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import uuid
import zlib
from contextlib import contextmanager
from pathlib import Path
from typing import BinaryIO, Iterator


DEBIAN_CODENAME = "bookworm"
DEBIAN_RELEASE = "12"
DEBIAN_IMAGE_BUILD = "20260413-2447"
DEBIAN_VARIANT = "genericcloud"
# The success marker of a complete asset directory.
GUEST_ASSETS_MARKER = "guest-assets.json"
GUEST_ASSETS_SCHEMA_VERSION = 1
EFI_SYSTEM_PARTITION = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b"
SECTOR_SIZE = 512
ZERO_IMAGE_CHUNK = bytes(1024 * 1024)
# The shipping Taira root lease is fixed to this size. Always derive a fresh
# filesystem from the repository-pinned archive; never truncate an unresized image.
NORMALIZED_ROOTFS_BYTES = 1536 * 1024 * 1024
PINNED_ARCHIVE_SHA512 = {
    f"debian-{DEBIAN_RELEASE}-{DEBIAN_VARIANT}-amd64-{DEBIAN_IMAGE_BUILD}.tar.xz": (
        "1995b19708ba5a7eec0ffb98ddd58dfa0dab09afee96e57bf243b2540688c5b6"
        "f3d7ec7a3fa7b233beb61e9c2ef4afd1f2164a2b8e19f480e2c7d512d2b1450c"
    ),
    f"debian-{DEBIAN_RELEASE}-{DEBIAN_VARIANT}-arm64-{DEBIAN_IMAGE_BUILD}.tar.xz": (
        "25dc6eb7173b92e6d8243745488405c223d656c974fa4b458cf1b65250b08e"
        "1ec66a4ba92864ca84ed6e06d96d3592008ef49d3e438c4b63b70f86f5681c09c7"
    ),
}


def default_image_base_url() -> str:
    return (
        f"https://cloud.debian.org/images/cloud/"
        f"{DEBIAN_CODENAME}/{DEBIAN_IMAGE_BUILD}"
    )


def debian_archive_name(deb_arch: str) -> str:
    return f"debian-{DEBIAN_RELEASE}-{DEBIAN_VARIANT}-{deb_arch}-{DEBIAN_IMAGE_BUILD}.tar.xz"


def parse_args() -> argparse.Namespace:
    owner_tag = str(os.geteuid()) if hasattr(os, "geteuid") else "user"
    default_output = (
        Path(os.environ.get("TMPDIR", "/tmp"))
        / f"iroha-inrou-portable-assets-{owner_tag}"
        / host_asset_arch()[1]
    )
    parser = argparse.ArgumentParser(
        description=(
            "Download and prepare verified Debian genericcloud assets for "
            "cargo xtask inrou-guest-qualification --guest-assets-dir DIR. "
            "Prints the prepared directory."
        )
    )
    parser.add_argument(
        "--output-dir",
        type=Path,
        default=default_output,
        help=f"directory where prepared assets and {GUEST_ASSETS_MARKER} are written",
    )
    parser.add_argument(
        "--force",
        action="store_true",
        help=(
            "redownload upstream inputs before rebuilding; derived guest assets "
            "are always rebuilt from the verified archive"
        ),
    )
    return parser.parse_args()


def host_asset_arch() -> tuple[str, str, str]:
    machine = platform.machine().lower()
    if machine in {"x86_64", "amd64"}:
        return ("amd64", "x86_64", "rootfs-x86_64")
    if machine in {"arm64", "aarch64"}:
        return ("arm64", "aarch64", "rootfs-aarch64")
    raise SystemExit(f"unsupported host architecture for PortableVm assets: {machine}")


def find_tool(name: str) -> str:
    if resolved := shutil.which(name):
        return resolved
    for directory in (
        "/opt/homebrew/opt/e2fsprogs/sbin",
        "/opt/homebrew/sbin",
        "/usr/local/opt/e2fsprogs/sbin",
        "/usr/local/sbin",
        "/usr/sbin",
        "/sbin",
    ):
        candidate = Path(directory) / name
        if candidate.is_file() and os.access(candidate, os.X_OK):
            return str(candidate)
    raise SystemExit(
        f"required e2fsprogs tool `{name}` was not found; install e2fsprogs "
        "or add its sbin directory to PATH"
    )




def run(args: list[str], *, check: bool = True) -> subprocess.CompletedProcess[str]:
    return subprocess.run(args, check=check, text=True, capture_output=True)


@contextmanager
def atomic_output(destination: Path) -> Iterator[BinaryIO]:
    """Publish one file atomically from an exclusive owner-only staging file."""
    destination.parent.mkdir(parents=True, exist_ok=True)
    handle = tempfile.NamedTemporaryFile(
        mode="w+b",
        prefix=f".{destination.name}.",
        suffix=".tmp",
        dir=destination.parent,
        delete=False,
    )
    temporary = Path(handle.name)
    try:
        yield handle
        handle.flush()
        os.fsync(handle.fileno())
        handle.close()
        temporary.replace(destination)
    finally:
        handle.close()
        try:
            temporary.unlink()
        except FileNotFoundError:
            pass


class PinnedDebianRedirects(urllib.request.HTTPRedirectHandler):
    """Allow only the observed official TLS mirror for the exact pinned path."""

    def __init__(self, initial_url: str):
        super().__init__()
        self.initial_url = initial_url
        self.mirror_url = initial_url.replace(
            "https://cloud.debian.org/", "https://laotzu.ftp.acc.umu.se/", 1
        )
        self.redirected = False

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        if self.redirected or req.full_url != self.initial_url or newurl != self.mirror_url:
            raise SystemExit("Debian guest download redirect differs from the exact official HTTPS mirror route")
        # One exact hop only: no wildcard mirrors, downgrade, credentials, port,
        # query, fragment, path substitution or redirect loop can match this URL.
        self.redirected = True
        return super().redirect_request(req, fp, code, msg, headers, newurl)


def open_https_download(url: str):
    return urllib.request.build_opener(PinnedDebianRedirects(url)).open(url, timeout=60)


def download(url: str, destination: Path) -> None:
    allowed = {f"{default_image_base_url()}/{name}" for name in ("SHA512SUMS", *PINNED_ARCHIVE_SHA512)}
    if url not in allowed:
        raise SystemExit("Debian guest downloads require an exact repository-pinned official HTTPS URL")
    if destination.is_symlink():
        raise SystemExit(f"refusing symlinked download destination: {destination}")
    if destination.is_file():
        return
    if destination.exists():
        raise SystemExit(f"download destination is not a regular file: {destination}")
    with open_https_download(url) as response, atomic_output(destination) as out:
        if response.status != 200:
            raise SystemExit(f"expected a complete Debian guest download, got HTTP {response.status}")
        expected_bytes = response.headers.get("Content-Length")
        shutil.copyfileobj(response, out, length=1024 * 1024)
        # HTTPResponse.read(size) may return EOF silently on a short transfer.
        if expected_bytes is not None and (
            not re.fullmatch(r"[0-9]+", expected_bytes) or out.tell() != int(expected_bytes)
        ):
            raise SystemExit(f"Debian guest download length disagrees with Content-Length: {url}")


def prepare_output_directory(requested: Path) -> Path:
    """Create and validate an owner-only, non-symlinked asset directory."""
    expanded = requested.expanduser()
    if expanded.is_symlink():
        raise SystemExit(f"refusing symlinked Inrou asset output directory: {expanded}")
    expanded.mkdir(mode=0o700, parents=True, exist_ok=True)
    output_dir = expanded.resolve()
    if not output_dir.is_dir():
        raise SystemExit(f"Inrou asset output path is not a directory: {output_dir}")
    if os.name != "posix" or not hasattr(os, "geteuid"):
        return output_dir

    owner = os.geteuid()
    output_stat = output_dir.stat()
    if output_stat.st_uid != owner:
        raise SystemExit(
            f"Inrou asset output directory must be owned by uid {owner}: {output_dir}"
        )
    if stat.S_IMODE(output_stat.st_mode) & (stat.S_IWGRP | stat.S_IWOTH):
        raise SystemExit(
            f"Inrou asset output directory must not be group/other writable: {output_dir}"
        )

    child = output_dir
    for parent in output_dir.parents:
        parent_stat = parent.stat()
        mode = stat.S_IMODE(parent_stat.st_mode)
        if mode & stat.S_ISVTX and parent_stat.st_uid in {0, owner}:
            # A sticky directory such as /tmp protects the directly owned child
            # from replacement by other unprivileged users.
            break
        if parent_stat.st_uid == owner:
            if mode & (stat.S_IWGRP | stat.S_IWOTH):
                raise SystemExit(
                    f"Inrou asset parent directory is writable by other users: {parent}"
                )
            child = parent
            continue
        if parent_stat.st_uid == 0 and not mode & (stat.S_IWGRP | stat.S_IWOTH):
            break
        raise SystemExit(
            "Inrou asset directory has an untrusted parent "
            f"{parent} above owned child {child}"
        )
    return output_dir


def remove_cached_download(path: Path) -> None:
    """Remove one cached upstream input without following links."""
    if path.is_symlink():
        raise SystemExit(f"refusing symlinked cached download: {path}")
    if not path.exists():
        return
    if not path.is_file():
        raise SystemExit(f"cached download is not a regular file: {path}")
    path.unlink()


def verify_checksum_manifest(sums_path: Path, archive_name: str) -> None:
    """The HTTPS manifest must agree with the independently reviewed repo pin."""
    pinned = PINNED_ARCHIVE_SHA512.get(archive_name)
    if pinned is None:
        raise SystemExit(f"{archive_name} has no repository SHA512 pin")
    matches = []
    for line in sums_path.read_text(encoding="utf-8").splitlines():
        if not line:
            continue
        match = re.fullmatch(r"([0-9a-f]{128}) [ *](\S+)", line)
        if match is None:
            raise SystemExit("Debian SHA512SUMS contains a malformed checksum entry")
        digest, filename = match.groups()
        if filename.removeprefix("./") == archive_name:
            matches.append(digest)
    if len(matches) != 1:
        raise SystemExit(f"Debian SHA512SUMS must list {archive_name} exactly once")
    if matches[0] != pinned:
        raise SystemExit("Debian SHA512SUMS differs from the repository SHA512 pin")


@contextmanager
def open_verified_archive(archive: Path) -> Iterator[BinaryIO]:
    """Yield a private, seekable copy of exactly the bytes authenticated by the pin."""
    expected = PINNED_ARCHIVE_SHA512.get(archive.name)
    if expected is None:
        raise SystemExit(
            f"{archive.name} has no pinned SHA512 digest; refusing noncanonical "
            "Debian guest assets"
        )
    # The XZ parser must consume the authenticated bytes even if the named cache
    # is replaced or changed after verification. TemporaryFile has no public name.
    with tempfile.TemporaryFile(dir=archive.parent) as snapshot:
        flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
        with os.fdopen(os.open(archive, flags), "rb") as source:
            metadata = os.fstat(source.fileno())
            if not stat.S_ISREG(metadata.st_mode):
                raise SystemExit(f"Debian guest archive must be a regular file: {archive}")
            digest = hashlib.sha512()
            remaining = metadata.st_size
            while remaining:
                chunk = source.read(min(1024 * 1024, remaining))
                if not chunk:
                    raise SystemExit(f"Debian guest archive shrank during verification: {archive}")
                digest.update(chunk)
                snapshot.write(chunk)
                remaining -= len(chunk)
            if source.read(1):
                raise SystemExit(f"Debian guest archive grew during verification: {archive}")
        actual = digest.hexdigest()
        if actual != expected:
            raise SystemExit(
                f"pinned SHA512 mismatch for {archive}: expected {expected}, got {actual}"
            )
        snapshot.seek(0)
        yield snapshot


class _DiskTarInfo(tarfile.TarInfo):
    """Require a zero-block terminator even after the first valid member."""

    @classmethod
    def fromtarfile(cls, tar: tarfile.TarFile) -> tarfile.TarInfo:
        try:
            return super().fromtarfile(tar)
        except (
            tarfile.InvalidHeaderError,
            tarfile.EmptyHeaderError,
            tarfile.TruncatedHeaderError,
        ) as err:
            # TarFile.next normally treats these as end of archive after a member.
            raise tarfile.ReadError("invalid or missing Debian guest tar header") from err


def _copy_sparse_image(source: BinaryIO, out: BinaryIO, length: int, source_path: Path) -> None:
    """Copy exactly length logical bytes into a new empty file, preserving zero runs."""
    if length < 0:
        raise SystemExit(f"negative image length in {source_path}")
    remaining = length
    while remaining:
        chunk = source.read(min(remaining, len(ZERO_IMAGE_CHUNK)))
        if not chunk:
            raise SystemExit(f"unexpected EOF while copying image data from {source_path}")
        if ZERO_IMAGE_CHUNK.startswith(chunk):
            out.seek(len(chunk), os.SEEK_CUR)
        else:
            out.write(chunk)
        remaining -= len(chunk)
    # A seek past the last write leaves the file size unchanged until truncate.
    out.truncate(length)


def extract_disk(archive: Path, disk: Path, force: bool) -> None:
    if disk.is_file() and not force:
        return
    with (
        open_verified_archive(archive) as snapshot,
        lzma.LZMAFile(snapshot, format=lzma.FORMAT_XZ) as decoded,
        tarfile.open(fileobj=decoded, mode="r|", tarinfo=_DiskTarInfo) as tar,
        atomic_output(disk) as out,
    ):
        found_disk = False
        for member in tar:
            # Python 3.11 and 3.12 also cache TarInfo objects in stream mode.
            tar.members.clear()
            if Path(member.name).name != "disk.raw":
                continue
            if found_disk or not member.isfile():
                raise SystemExit(f"{archive} must contain exactly one regular disk.raw")
            source = tar.extractfile(member)
            if source is None:
                raise SystemExit(f"unable to extract disk.raw from {archive}")
            with source:
                _copy_sparse_image(source, out, member.size, archive)
            found_disk = True
        if not found_disk:
            raise SystemExit(f"{archive} does not contain disk.raw")
        # TarFile consumed the first zero block. Read through its buffering to
        # check the second block, record padding and XZ footer before publication.
        if tar.fileobj.read(tarfile.BLOCKSIZE) != bytes(tarfile.BLOCKSIZE):
            raise tarfile.ReadError("incomplete Debian guest tar terminator")
        while padding := tar.fileobj.read(len(ZERO_IMAGE_CHUNK)):
            if not ZERO_IMAGE_CHUNK.startswith(padding):
                raise tarfile.ReadError("nonzero data after Debian guest tar terminator")


def root_partition_range(disk: Path) -> tuple[int, int]:
    """Validate the primary GPT and return the first largest non-EFI partition."""
    with disk.open("rb") as stream:
        disk_bytes = os.fstat(stream.fileno()).st_size
        stream.seek(SECTOR_SIZE)
        header = bytearray(stream.read(SECTOR_SIZE))
        if header[:8] != b"EFI PART":
            raise SystemExit(f"{disk} does not contain a GPT header")
        if len(header) != SECTOR_SIZE or disk_bytes % SECTOR_SIZE:
            raise SystemExit(f"{disk} is not a complete sector-aligned GPT disk")
        revision, header_size, header_crc, reserved = struct.unpack_from("<4I", header, 8)
        if revision != 0x00010000 or not 92 <= header_size <= SECTOR_SIZE or reserved:
            raise SystemExit(f"{disk} has an invalid primary GPT header")
        struct.pack_into("<I", header, 16, 0)
        if zlib.crc32(header[:header_size]) != header_crc:
            raise SystemExit(f"{disk} primary GPT header CRC32 mismatch")

        primary_lba, backup_lba, first_usable, last_usable = struct.unpack_from("<4Q", header, 24)
        table_lba, count, stride, expected_crc = struct.unpack_from("<Q3I", header, 72)
        if not count or stride < 128 or stride & (stride - 1):
            raise SystemExit(f"{disk} has invalid GPT partition entry dimensions")
        table_bytes = count * stride
        table_sectors = (table_bytes + SECTOR_SIZE - 1) // SECTOR_SIZE
        # UEFI reserves at least 16 KiB on each side of the usable region.
        reserved_sectors = max(16 * 1024 // SECTOR_SIZE, table_sectors)
        if (
            primary_lba != 1
            or backup_lba != disk_bytes // SECTOR_SIZE - 1
            or table_lba <= primary_lba
            or table_lba + table_sectors > first_usable
            or first_usable < 2 + reserved_sectors
            or last_usable >= backup_lba - reserved_sectors
            or last_usable < first_usable
        ):
            raise SystemExit(f"{disk} has invalid primary GPT geometry")

        stream.seek(table_lba * SECTOR_SIZE)
        unused_type = bytes(16)
        efi_type = uuid.UUID(EFI_SYSTEM_PARTITION).bytes_le
        extents: list[tuple[int, int]] = []
        root_start = root_sectors = checksum = 0
        # Entry strides and batch size are powers of two. A fixed 48-byte
        # entry prefix therefore always fits wholly inside its starting batch.
        batch_bytes = 64 * 1024
        for position in range(0, table_bytes, batch_bytes):
            expected = min(batch_bytes, table_bytes - position)
            batch = stream.read(expected)
            if len(batch) != expected:
                raise SystemExit(f"{disk} has a truncated GPT partition entry array")
            checksum = zlib.crc32(batch, checksum)
            for offset in range(-position % stride, len(batch), stride):
                type_guid = batch[offset : offset + 16]
                if type_guid == unused_type:
                    continue
                first, last = struct.unpack_from("<2Q", batch, offset + 32)
                if not first_usable <= first <= last <= last_usable:
                    raise SystemExit(f"{disk} contains an invalid GPT partition extent")
                extents.append((first, last))
                sectors = last - first + 1
                if type_guid != efi_type and sectors > root_sectors:
                    root_start, root_sectors = first, sectors
        if checksum != expected_crc:
            raise SystemExit(f"{disk} GPT partition entry array CRC32 mismatch")
    extents.sort()
    for index in range(1, len(extents)):
        if extents[index][0] <= extents[index - 1][1]:
            raise SystemExit(f"{disk} contains overlapping GPT partition extents")
    if not root_sectors:
        raise SystemExit(f"{disk} does not contain a non-EFI root partition")
    return root_start * SECTOR_SIZE, root_sectors * SECTOR_SIZE


def copy_range(source: Path, destination: Path, offset: int, length: int, force: bool) -> None:
    if destination.is_file() and not force:
        return
    if offset < 0:
        raise SystemExit(f"negative root partition offset in {source}")
    with source.open("rb") as src, atomic_output(destination) as out:
        if offset + length > os.fstat(src.fileno()).st_size:
            raise SystemExit(f"unexpected EOF while extracting root partition from {source}")
        src.seek(offset)
        _copy_sparse_image(src, out, length, source)


def debugfs_word(value: object) -> str:
    """Quote one argument for debugfs, whose request parser splits on spaces."""
    text = str(value)
    if any(ord(character) < 0x20 or ord(character) == 0x7F for character in text):
        raise SystemExit(f"debugfs cannot address a path with control characters: {text!r}")
    return '"' + text.replace('"', '""') + '"'


def patch_rootfs(rootfs: Path, root_label: str, debugfs: str, tune2fs: str) -> None:
    run([tune2fs, "-L", root_label, str(rootfs)])
    fstab = rootfs.parent / "fstab"
    contents = f"LABEL={root_label} / ext4 rw,discard,errors=remount-ro,x-systemd.growfs 0 1\n"
    fstab.write_text(contents, encoding="utf-8")
    run([debugfs, "-w", "-R", "rm /etc/fstab", str(rootfs)])
    run([debugfs, "-w", "-R", f"write {debugfs_word(fstab)} /etc/fstab", str(rootfs)])
    # debugfs exits 0 when a request fails, so only the image itself can show
    # whether the old file was removed and the new one written.
    if debugfs_stdout(debugfs, "cat /etc/fstab", rootfs) != contents:
        raise SystemExit(f"debugfs did not install the guest /etc/fstab in {rootfs}")


def ext4_filesystem_bytes(stream: BinaryIO) -> int:
    """Read actual ext4 geometry; e2fsck remains the filesystem validator."""
    metadata = os.fstat(stream.fileno())
    if not stat.S_ISREG(metadata.st_mode):
        raise SystemExit("guest root filesystem must be a regular file")
    superblock = os.pread(stream.fileno(), 1024, 1024)
    if len(superblock) != 1024 or struct.unpack_from("<H", superblock, 56)[0] != 0xEF53:
        raise SystemExit("guest root filesystem has no valid ext4 superblock")
    log_block_size = struct.unpack_from("<I", superblock, 24)[0]
    if log_block_size > 6:
        raise SystemExit("guest root filesystem has an invalid ext4 block size")
    blocks = struct.unpack_from("<I", superblock, 4)[0]
    incompat = struct.unpack_from("<I", superblock, 96)[0]
    if incompat & 0x80:  # EXT4_FEATURE_INCOMPAT_64BIT
        blocks |= struct.unpack_from("<I", superblock, 336)[0] << 32
    size = blocks * (1024 << log_block_size)
    if not size or size > metadata.st_size:
        raise SystemExit("guest root filesystem geometry exceeds its backing file")
    return size


def normalize_rootfs(rootfs: Path, e2fsck: str, resize2fs: str) -> None:
    """Shrink an unmounted private copy, then publish only a clean exact image."""
    original = rootfs.lstat()
    if not stat.S_ISREG(original.st_mode):
        raise SystemExit("guest root filesystem must be a regular, non-symlinked file")
    with rootfs.open("rb") as source, atomic_output(rootfs) as out:
        opened = os.fstat(source.fileno())
        if (opened.st_dev, opened.st_ino) != (original.st_dev, original.st_ino):
            raise SystemExit("guest root filesystem changed before normalization")
        _copy_sparse_image(source, out, opened.st_size, rootfs)
        out.flush()
        os.fsync(out.fileno())
        temporary = Path(out.name)
        staged = os.fstat(out.fileno())

        def require_staged_file() -> None:
            current = temporary.lstat()
            if not stat.S_ISREG(current.st_mode) or (
                current.st_dev, current.st_ino
            ) != (staged.st_dev, staged.st_ino):
                raise SystemExit("guest root filesystem staging file was replaced")

        # -p repairs only problems e2fsck considers safe to fix automatically.
        # 0 is clean; 1 means corrected. Reboot-required and every error fail.
        checked = run([e2fsck, "-f", "-p", str(temporary)], check=False)
        if checked.returncode not in (0, 1):
            detail = (checked.stderr or checked.stdout).strip()
            raise SystemExit(f"guest root filesystem precheck failed ({checked.returncode}): {detail}")
        run([e2fsck, "-f", "-n", str(temporary)])
        require_staged_file()
        ext4_filesystem_bytes(out)
        # No force flag or minimum-size estimate: the real resize must succeed.
        run([resize2fs, str(temporary), f"{NORMALIZED_ROOTFS_BYTES // (1024 * 1024)}M"])
        require_staged_file()
        if ext4_filesystem_bytes(out) != NORMALIZED_ROOTFS_BYTES:
            raise SystemExit("guest root filesystem resize did not produce the canonical size")
        # Shrink the backing file only after the filesystem's own block count
        # proves that it fits. resize2fs may already have shortened a regular file.
        out.truncate(NORMALIZED_ROOTFS_BYTES)
        out.flush()
        os.fsync(out.fileno())
        run([e2fsck, "-f", "-n", str(temporary)])
        require_staged_file()
        if ext4_filesystem_bytes(out) != NORMALIZED_ROOTFS_BYTES or (
            os.fstat(out.fileno()).st_size != NORMALIZED_ROOTFS_BYTES
        ):
            raise SystemExit("guest root filesystem changed after its final check")


def debugfs_stdout(debugfs: str, command: str, rootfs: Path) -> str:
    return run([debugfs, "-R", command, str(rootfs)]).stdout


def newest_boot_file(debugfs: str, rootfs: Path, prefix: str) -> str:
    listing = debugfs_stdout(debugfs, "ls -p /boot", rootfs)
    names = re.findall(rf"/([^/]*{re.escape(prefix)}[^/]*)/", listing)
    names = [name for name in names if name.startswith(prefix)]
    if not names:
        raise SystemExit(f"unable to find /boot/{prefix}* in {rootfs}")
    names.sort(key=lambda name: ("cloud" in name, name))
    return names[-1]


def dump_boot_file(debugfs: str, rootfs: Path, source_name: str, destination: Path) -> None:
    """Copy one boot file out of the image and check it against its inode size."""
    if destination.exists():
        destination.unlink()
    source = debugfs_word(f"/boot/{source_name}")
    run([debugfs, "-R", f"dump -p {source} {debugfs_word(destination)}", str(rootfs)])
    # debugfs exits 0 after a failed or short dump. `ls -p` prints
    # /inode/mode/uid/gid/name/size/ for each entry.
    listing = debugfs_stdout(debugfs, "ls -p /boot", rootfs)
    entry = rf"^/\d+/100[0-7]{{3}}/\d+/\d+/{re.escape(source_name)}/(\d+)/$"
    sizes = [int(size) for size in re.findall(entry, listing, re.MULTILINE)]
    if len(sizes) != 1 or not sizes[0]:
        raise SystemExit(f"/boot/{source_name} is not one nonempty regular file in {rootfs}")
    if not destination.is_file() or destination.stat().st_size != sizes[0]:
        raise SystemExit(f"debugfs did not copy all of /boot/{source_name} to {destination}")


def write_marker(output_dir: Path, guest_isa: str, kernel: Path, rootfs: Path, initrd: Path) -> None:
    """Publish the success marker last, naming only complete files beside it."""
    assets = {"kernel": kernel, "rootfs": rootfs, "initrd": initrd}
    for role, path in assets.items():
        if path.parent != output_dir or path.is_symlink() or not path.is_file():
            raise SystemExit(f"guest {role} is not a regular file in {output_dir}: {path}")
        if not path.stat().st_size:
            raise SystemExit(f"guest {role} is empty: {path}")
    marker = {
        "schema_version": GUEST_ASSETS_SCHEMA_VERSION,
        "guest_isa": guest_isa,
        **{role: path.name for role, path in assets.items()},
    }
    with atomic_output(output_dir / GUEST_ASSETS_MARKER) as out:
        out.write((json.dumps(marker, sort_keys=True) + "\n").encode("ascii"))


def main() -> None:
    args = parse_args()
    deb_arch, guest_arch, root_label = host_asset_arch()
    output_dir = prepare_output_directory(args.output_dir)
    # A failed rebuild must not leave a success marker for partial assets.
    marker = output_dir / GUEST_ASSETS_MARKER
    remove_cached_download(marker)

    base_url = default_image_base_url()
    archive_name = debian_archive_name(deb_arch)
    archive = output_dir / archive_name
    sums = output_dir / "SHA512SUMS"
    disk = output_dir / "disk.raw"
    rootfs = output_dir / f"rootfs-{guest_arch}.ext4"
    kernel = output_dir / f"vmlinux-{guest_arch}"
    initrd = output_dir / f"initrd-{guest_arch}.img"

    debugfs = find_tool("debugfs")
    tune2fs = find_tool("tune2fs")
    e2fsck = find_tool("e2fsck")
    resize2fs = find_tool("resize2fs")

    if args.force:
        for cached_download in (archive, sums):
            remove_cached_download(cached_download)

    download(f"{base_url}/SHA512SUMS", sums)
    verify_checksum_manifest(sums, archive_name)
    download(f"{base_url}/{archive_name}", archive)
    # Rebuild derived cache entries from the independently pinned archive.
    extract_disk(archive, disk, True)
    offset, length = root_partition_range(disk)
    copy_range(disk, rootfs, offset, length, True)
    # The verified archive can reconstruct this private intermediate. Release it
    # before copying the rootfs for normalization so preparation has a bounded peak.
    remove_cached_download(disk)
    patch_rootfs(rootfs, root_label, debugfs, tune2fs)
    normalize_rootfs(rootfs, e2fsck, resize2fs)

    kernel_name = newest_boot_file(debugfs, rootfs, "vmlinuz-")
    initrd_name = newest_boot_file(debugfs, rootfs, "initrd.img-")
    dump_boot_file(debugfs, rootfs, kernel_name, kernel)
    dump_boot_file(debugfs, rootfs, initrd_name, initrd)
    write_marker(output_dir, guest_arch, kernel, rootfs, initrd)
    print(f"Wrote {marker}", file=sys.stderr)
    print(output_dir)


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        sys.stderr.write(error.stderr or "")
        raise SystemExit(error.returncode) from error
