"""Check the stock bootstrap policy and disposable observer identity using local files."""

import os
from pathlib import Path
import stat
import subprocess
import sys

import pytest


HARNESS = Path(__file__).resolve().parents[2] / "tests/interop/makoto"
sys.path.insert(0, str(HARNESS))
import check_profile_bootstrap as bootstrap


# Public test bytes laid out by the Rust public_inputs writer.
REMOTE = bytes(range(48))
NEXUS = bytes(range(48, 80))
CONFIDENTIAL = bytes(range(80, 112))
RAW = bytes(range(32))
IDENTITY = b"892620" + RAW.hex().upper().encode("ascii") + b"\n"


def stock_policy(profiles=(), *, version=0x814263E5, sm=1, count=None):
    return (
        REMOTE + NEXUS + CONFIDENTIAL + version.to_bytes(4, "little")
        + bytes((sm, len(profiles) if count is None else count)) + b"".join(profiles)
    )


@pytest.mark.parametrize(("count", "sm", "version"), [(0, 0, 0), (1, 1, 0x814263E5), (8, 0, 0xFFFFFFFF)])
def test_stock_policy_layout(count, sm, version):
    # A shared prefix makes ordering depend on all 32 bytes.
    profiles = [bytes(31) + bytes([i]) for i in range(count)]
    actual = bootstrap.policy_from_stock(stock_policy(profiles, version=version, sm=sm))
    assert actual == {
        "nexus_policy": NEXUS.hex(),
        "confidential_policy": CONFIDENTIAL.hex(),
        "rules_version": version,
        "sm_enabled": bool(sm),
        "host_profiles": [profile.hex() for profile in profiles],
    }
    assert actual["sm_enabled"] is bool(sm)


@pytest.mark.parametrize("wire", [
    b"", stock_policy()[:117], stock_policy(count=1), stock_policy() + b"x",
    stock_policy([bytes(32)])[:-1], stock_policy(sm=2), stock_policy(sm=255),
    stock_policy([bytes(31) + bytes([i]) for i in range(9)]),
])
def test_policy_rejects_bad_framing(wire):
    with pytest.raises(ValueError):
        bootstrap.policy_from_stock(wire)


@pytest.mark.parametrize("profiles", [
    [bytes(31) + b"\x02", bytes(31) + b"\x02"],
    [bytes(31) + b"\x02", bytes(31) + b"\x01"],
])
def test_stock_policy_requires_canonical_host_set(profiles):
    with pytest.raises(ValueError):
        bootstrap.policy_from_stock(stock_policy(profiles))


def provision(path, content=IDENTITY, mode=0o600):
    path.write_bytes(content)
    path.chmod(mode)
    return path


@pytest.mark.parametrize("mode", [0o400, 0o600])
def test_identity_is_exact_and_private(tmp_path, mode):
    source = provision(tmp_path / "provisioned", mode=mode)
    output = tmp_path / "observer.raw"
    bootstrap.observer_identity(source, output)
    assert output.read_bytes() == RAW
    assert stat.S_IMODE(output.stat().st_mode) == 0o600
    assert source.read_bytes() == IDENTITY


@pytest.mark.parametrize("invalid", [
    b"", b"ed0120" + IDENTITY[6:], IDENTITY[:-1], IDENTITY + b"\n",
    IDENTITY[:-2] + b"\n", IDENTITY[:-1] + b"0\n", b"892620" + b"x" * 64 + b"\n",
    b"892620" + b"\xff" * 64 + b"\n", IDENTITY.replace(b"01", b"  ", 1),
    IDENTITY + bytes(4096),
])
def test_invalid_identity_publishes_no_output(tmp_path, invalid):
    source = provision(tmp_path / "provisioned", invalid)
    output = tmp_path / "observer.raw"
    with pytest.raises(ValueError):
        bootstrap.observer_identity(source, output)
    assert not output.exists()


@pytest.mark.parametrize("mode", [0o640, 0o604, 0o622])
def test_identity_refuses_shared_source(tmp_path, mode):
    source = provision(tmp_path / "provisioned", mode=mode)
    output = tmp_path / "observer.raw"
    with pytest.raises(ValueError):
        bootstrap.observer_identity(source, output)
    assert not output.exists()


def test_identity_refuses_foreign_owner(tmp_path, monkeypatch):
    source = provision(tmp_path / "provisioned")
    output = tmp_path / "observer.raw"
    monkeypatch.setattr(os, "geteuid", lambda: source.stat().st_uid + 1)
    with pytest.raises(ValueError):
        bootstrap.observer_identity(source, output)
    assert not output.exists()


@pytest.mark.parametrize("symlink", [False, True])
def test_identity_never_clobbers_destination(tmp_path, symlink):
    source = provision(tmp_path / "provisioned")
    existing = provision(tmp_path / "untouched", content=b"existing")
    output = tmp_path / "destination" if symlink else existing
    if symlink:
        output.symlink_to(existing)
    with pytest.raises(FileExistsError):
        bootstrap.observer_identity(source, output)
    assert existing.read_bytes() == b"existing"


def test_identity_refuses_replaced_path_at_open(tmp_path, monkeypatch):
    source = provision(tmp_path / "provisioned")
    other = provision(tmp_path / "other", content=IDENTITY.lower())
    output = tmp_path / "observer.raw"
    original_open = os.open
    original_path_open = Path.open
    swapped = False

    def swap(path):
        nonlocal swapped
        if not swapped and Path(path) == source:
            swapped = True
            source.unlink()
            source.symlink_to(other)

    def open_fd(path, *args, **kwargs):
        swap(path)
        return original_open(path, *args, **kwargs)

    def open_path(path, *args, **kwargs):
        swap(path)
        return original_path_open(path, *args, **kwargs)

    monkeypatch.setattr(os, "open", open_fd)
    monkeypatch.setattr(Path, "open", open_path)
    with pytest.raises((OSError, ValueError)):
        bootstrap.observer_identity(source, output)
    assert swapped and not output.exists()


def test_identity_refuses_fifo_without_waiting_for_writer(tmp_path):
    source = tmp_path / "pipe"
    os.mkfifo(source, mode=0o600)
    output = tmp_path / "observer.raw"
    # Bound a regression that performs a blocking open before checking the file type.
    command = (
        "from pathlib import Path\n"
        "import sys\n"
        "from check_profile_bootstrap import observer_identity\n"
        "try: observer_identity(Path(sys.argv[1]), Path(sys.argv[2]))\n"
        "except (OSError, ValueError): sys.exit(0)\n"
        "sys.exit(1)\n"
    )
    subprocess.run([sys.executable, "-B", "-c", command, source, output],
                   check=True, cwd=HARNESS, timeout=4)
    assert not output.exists()
