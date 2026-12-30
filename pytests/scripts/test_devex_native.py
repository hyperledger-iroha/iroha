"""Exercise the installed release gate with disposable, non-executable payloads."""

import hashlib
import json
from pathlib import Path
import subprocess
import tarfile
import tomllib

import pytest

from scripts import devex_native as gate


COMMIT = "a" * 40
HOST = "macos-aarch64"


def test_mochi_gui_enables_system_clipboard_without_default_features():
    """Without a native backend egui only keeps copied text inside Mochi."""
    root = Path(__file__).resolve().parents[2]
    manifest = root / "mochi/mochi-ui-egui/Cargo.toml"
    with manifest.open("rb") as source:
        ui = tomllib.load(source)
    assert "dep:eframe" in ui["features"]["gui"]
    assert "clipboard" in ui["dependencies"]["eframe"]["features"]


def _package(host=HOST, *, desktop=True):
    source = gate.PROFILES
    source.parent.mkdir(exist_ok=True, parents=True)
    source.write_bytes(b"fixture release network")
    name = ("mochi-" if desktop else "kagami-") + host + "-release"
    package = (gate.NATIVE if desktop else Path("target/devex-kagami-native")) / name
    app = host.startswith("macos-") and desktop
    runtime = "Mochi.app/Contents/MacOS" if app else "bin"
    resources = "Mochi.app/Contents/Resources" if app else "bin"
    profiles = resources + "/network-profiles.nrt"
    programs = ["iroha3d", "kagami", "mochi" if desktop else "iroha"]
    suffix = ".exe" if host == "windows-x86_64" else ""
    files = [f"{runtime}/{program}{suffix}" for program in programs] + [profiles]
    if desktop:
        files += ["LICENSE", "docs/README.md"]
    if app:
        files += ["Mochi.app/Contents/Resources/Mochi.icns", "Mochi.app/Contents/Info.plist"]
    rows = []
    for name in sorted(files):
        data = source.read_bytes() if name == profiles else name.encode()
        path = package / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        path.chmod(0o700)
        rows.append({"path": name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()})
    provenance = {
        "kind": "committed_release_source", "source_commit": COMMIT,
        "source_path": source.as_posix(), "bytes": source.stat().st_size,
        "sha256": hashlib.sha256(source.read_bytes()).hexdigest(), "networks": ["taira"],
    }
    report = {"target": host, "profile": "release", "files": rows}
    if not desktop:
        report.update(schema="iroha.kagami-bundle.v1", network_profiles=provenance)
    manifest = package / "manifest.json"
    manifest.write_text(json.dumps(report), encoding="utf-8")
    entry = {
        "target": host, "profile": "release", "bundle": package.name, "bundle_dir": package.name,
        "manifest": f"{package.name}/manifest.json", "smoke_passed": True,
        "manifest_sha256": gate.sha256(manifest), "network_profiles": provenance,
    }
    return package, entry, runtime


def _archive(package, entry, extra=None):
    archive = gate.NATIVE / (package.name + ".tar.gz")
    with tarfile.open(archive, "w:gz") as stream:
        stream.add(package, arcname=package.name)
        if extra:
            stream.addfile(extra)
    entry.update(archive=archive.name, archive_sha256=gate.sha256(archive))
    (gate.NATIVE / "matrix.json").write_text(json.dumps({"entries": [entry]}), encoding="utf-8")
    return archive


@pytest.mark.parametrize("host", sorted(gate.HOSTS))
def test_exact_release_inventory_and_new_install_for_each_layout(tmp_path, monkeypatch, host):
    monkeypatch.chdir(tmp_path)
    monkeypatch.setenv("BUNDLE_HOST", host)
    monkeypatch.setenv("GITHUB_SHA", COMMIT)
    _package(host, desktop=False)
    gate.main(["standalone"])
    package, entry, runtime = _package(host)
    _archive(package, entry)
    installed = tmp_path / "empty"
    installed.mkdir()
    assert gate.install(host, COMMIT, installed) == (installed / package.name / runtime).resolve()


def test_standalone_requires_cli_even_when_manifest_omits_it(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    package, _, _ = _package(desktop=False)
    manifest = package / "manifest.json"
    report = json.loads(manifest.read_bytes())
    report["files"] = [row for row in report["files"] if row["path"] != "bin/iroha"]
    manifest.write_text(json.dumps(report), encoding="utf-8")
    (package / "bin/iroha").unlink()
    with pytest.raises(ValueError, match="incomplete"):
        gate.inventory(package, HOST, COMMIT, desktop=False)


def test_install_exports_only_reverified_runtime_after_help(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    package, entry, runtime = _package()
    _archive(package, entry)
    env = tmp_path / "environment"
    monkeypatch.setenv("BUNDLE_HOST", HOST)
    monkeypatch.setenv("GITHUB_SHA", COMMIT)
    monkeypatch.setenv("GITHUB_ENV", str(env))
    monkeypatch.setenv("RUNNER_TEMP", str(tmp_path))

    def probe(command, *, check, cwd):
        assert check and command[1:] == ["--help"]
        assert Path(command[0]).parent == (cwd / package.name / runtime).resolve()
        assert not env.exists()

    monkeypatch.setattr(subprocess, "run", probe)
    gate.main(["install"])
    selected = next(tmp_path.glob("mochi-extracted-*")) / package.name / runtime
    assert env.read_text(encoding="utf-8").splitlines() == [
        f"IROHA_DEVEX_BUNDLE_BIN={selected.resolve()}",
        f"IROHA_TEST_RUNTIME_DIRECTORY={selected.resolve()}",
    ]


@pytest.mark.parametrize("mutation", [
    "source", "commit", "archive", "manifest", "target", "unsmoked",
    "unexpected", "bytes", "missing", "duplicate", "redirect", "loss_of_permission",
])
def test_install_rejects_stale_or_changed_inputs(tmp_path, monkeypatch, mutation):
    monkeypatch.chdir(tmp_path)
    package, entry, _ = _package()
    manifest = package / "manifest.json"
    if mutation == "duplicate":
        report = json.loads(manifest.read_bytes())
        report["files"].append(report["files"][-1])
        manifest.write_text(json.dumps(report), encoding="utf-8")
        entry["manifest_sha256"] = gate.sha256(manifest)
    if mutation == "target":
        entry["target"] = "linux-aarch64"
    if mutation == "unsmoked":
        entry["smoke_passed"] = False
    if mutation == "commit":
        entry["network_profiles"]["source_commit"] = "b" * 40
    archive = _archive(package, entry)
    path = package / "LICENSE"
    if mutation == "source":
        gate.PROFILES.write_bytes(b"another release")
    if mutation == "manifest":
        manifest.write_bytes(manifest.read_bytes() + b"\n")
    if mutation == "archive":
        archive.write_bytes(archive.read_bytes() + b"changed")
    if mutation == "unexpected":
        (package / "unexpected").touch()
    if mutation == "bytes":
        path.write_bytes(b"changed")
    if mutation == "missing":
        path.unlink()
    if mutation == "redirect":
        path.rename(tmp_path / "other")
        path.symlink_to(tmp_path / "other")
    if mutation == "loss_of_permission":
        if gate.os.name == "nt":
            pytest.skip("Windows has no executable mode")
        (package / "Mochi.app/Contents/MacOS/mochi").chmod(0o600)
    with pytest.raises(ValueError):
        gate.install(HOST, COMMIT, tmp_path / "empty")


@pytest.mark.parametrize("extra", ["../unrelated", "unknown", "link", "repeated"])
def test_archive_cannot_supply_uninventoried_members(tmp_path, monkeypatch, extra):
    monkeypatch.chdir(tmp_path)
    package, entry, _ = _package()
    member = tarfile.TarInfo(f"{package.name}/LICENSE" if extra == "repeated" else extra)
    if extra == "link":
        member.type = tarfile.SYMTYPE
        member.linkname = "../unrelated"
    _archive(package, entry, member)
    with pytest.raises(ValueError, match="archive member"):
        gate.install(HOST, COMMIT, tmp_path / "empty")
    assert not (tmp_path / "unrelated").exists()


def test_archive_payload_must_match_the_original_even_after_rehash(tmp_path, monkeypatch):
    monkeypatch.chdir(tmp_path)
    package, entry, _ = _package()
    path = package / "LICENSE"
    path.write_bytes(b"changed")
    _archive(package, entry)
    path.write_bytes(b"LICENSE")
    with pytest.raises(ValueError, match="installed bytes"):
        gate.install(HOST, COMMIT, tmp_path / "empty")


CASE = "gui::preview_tests::live_walkthrough_with_a_real_generation"
PASS = (
    f"running 1 test\ntest {CASE} ... private diagnostics\n"
    "MOCHI_LIVE_STOPPED phase=Stopped running_peers=0\nok\n\n"
    "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 181 filtered out; finished in 50.01s\n"
)


@pytest.mark.parametrize("transcript", [
    PASS.replace("1 test", "0 tests").replace("1 passed", "0 passed"),
    PASS.replace(CASE, CASE + "_wrong"),
    PASS.replace("Stopped", "Failed"),
    PASS.replace("running_peers=0", "running_peers=1"),
    PASS.replace("MOCHI_LIVE_STOPPED", "MOCHI_LIVE_CLEANUP_UNCONFIRMED"),
    PASS.replace("1 passed; 0 failed; 0 ignored", "0 passed; 0 failed; 1 ignored"),
    PASS + PASS,
])
def test_missing_or_dirty_walkthrough_cannot_pass(transcript):
    with pytest.raises(ValueError):
        gate.check_test(CASE, transcript)


@pytest.mark.parametrize("status", [0, 1])
def test_private_log_is_retained_only_on_failure(tmp_path, monkeypatch, capsys, status):
    monkeypatch.setenv("RUNNER_TEMP", str(tmp_path))

    def run(command, *, stdout, stderr):
        assert command[-2:] == ["--color=never", "--format=pretty"]
        assert stderr is subprocess.STDOUT
        stdout.write(PASS.encode())
        return subprocess.CompletedProcess(command, status)

    monkeypatch.setattr(subprocess, "run", run)
    command = ["test", "cargo", "test", "--locked", "--release", CASE,
               "--", "--exact", "--ignored", "--test-threads=1", "--nocapture"]
    if status:
        with pytest.raises(subprocess.CalledProcessError):
            gate.main(command)
    else:
        gate.main(command)
    assert len(list(tmp_path.iterdir())) == status
    stdout, stderr = capsys.readouterr()
    assert "private diagnostics" not in stdout + stderr
