"""The Stock release must fail closed on source, application or SDK drift."""

from pathlib import Path
import shutil
import subprocess
import sys

from scripts import check_stock_replay_profile as profile


def test_current_profile_and_registry_agree():
    subprocess.run([sys.executable, "-B", profile.__file__], check=True)
    assert profile.identifier(b"sora-cars/iroha/stock/v1") == (
        "faeeab588130c3f6175e85d6b82db1704664ed7656a107a475c2de575bd7c695"
    )


def test_repin_is_explicit_and_includes_every_source(tmp_path: Path):
    checker = tmp_path / "scripts/check_stock_replay_profile.py"
    registry = tmp_path / profile.REGISTRY.relative_to(profile.ROOT)
    descriptor = tmp_path / profile.DESCRIPTOR.relative_to(profile.ROOT)
    for dst in (checker, registry, descriptor):
        dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(profile.ROOT / dst.relative_to(tmp_path), dst)
    for name in profile.SOURCES:
        (tmp_path / name).parent.mkdir(parents=True, exist_ok=True)
        (tmp_path / name).write_bytes((profile.ROOT / name).read_bytes())
    original = descriptor.read_bytes()
    assert profile.descriptor(tmp_path) == original
    for name in profile.SOURCES:
        path = tmp_path / name
        clean = path.read_bytes()
        path.write_bytes(clean + b" ")
        assert profile.identifier(profile.descriptor(tmp_path)) != profile.identifier(original), name
        path.write_bytes(clean)

    def run(*args):
        return subprocess.run(
            [sys.executable, "-B", checker, *args], capture_output=True, text=True
        )

    (tmp_path / profile.SOURCES[0]).write_bytes(b"new candidate")
    assert run().returncode != 0
    assert descriptor.read_bytes() == original
    assert run("--write").returncode == 0
    assert run().returncode == 0
    updated = descriptor.read_bytes()
    assert profile.identifier(updated) in registry.read_text(encoding="utf-8")
    assert run("--write").returncode == 0
    assert descriptor.read_bytes() == updated
    registry.write_text("invalid registry", encoding="utf-8")
    assert run("--write").returncode != 0
    assert descriptor.read_bytes() == updated
