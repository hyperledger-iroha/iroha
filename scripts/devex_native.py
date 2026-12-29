#!/usr/bin/env python3
"""Check native developer bundle inputs and installed tests in the release job."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile

if __package__:
    from .windows_native_consumers import Suite, verify_result
else:
    from windows_native_consumers import Suite, verify_result


PROFILES = Path("defaults/developer/network-profiles.nrt")
NATIVE = Path("target/devex-native")
HOSTS = {"macos-aarch64", "macos-x86_64", "linux-aarch64", "linux-x86_64", "windows-x86_64"}


def sha256(path: Path) -> str:
    """Hash one direct file without buffering binaries or following links."""
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_nlink != 1:
        raise ValueError("expected a direct regular file")
    with path.open("rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


def layout(host: str, desktop: bool) -> tuple[str, str, set[str]]:
    """Names allowed in the release manifest, independent of its own claims."""
    if host not in HOSTS:
        raise ValueError("unknown native release host")
    app = desktop and host.startswith("macos-")
    runtime = "Mochi.app/Contents/MacOS" if app else "bin"
    resources = "Mochi.app/Contents/Resources" if app else "bin"
    profiles = f"{resources}/network-profiles.nrt"
    suffix = ".exe" if host.startswith("windows-") else ""
    files = {profiles, f"{runtime}/kagami{suffix}", f"{runtime}/iroha3d{suffix}"}
    if desktop:
        files.update({"LICENSE", "docs/README.md", f"{runtime}/mochi{suffix}"})
    else:
        files.add(f"{runtime}/iroha{suffix}")
    if app:
        files.update({"Mochi.app/Contents/Info.plist", f"{resources}/Mochi.icns"})
    return runtime, profiles, files


def inventory(package: Path, host: str, commit: str, *, desktop: bool, entry=None) -> dict:
    """Check the exact inventory and bind the installed preset to this checkout."""
    runtime, profiles, required = layout(host, desktop)
    manifest = package / "manifest.json"
    digest = sha256(manifest)
    report = json.loads(manifest.read_bytes())
    if report["profile"] != "release" or report["target"] != host:
        raise ValueError("wrong native target or build profile")
    if desktop:
        if entry["manifest_sha256"] != digest:
            raise ValueError("manifest differs from release matrix")
        provenance = entry["network_profiles"]
    else:
        if report["schema"] != "iroha.kagami-bundle.v1":
            raise ValueError("unknown Kagami bundle format")
        provenance = report["network_profiles"]
    if [row["path"] for row in report["files"]] != sorted(required):
        raise ValueError("incomplete, duplicate or unexpected inventory")
    actual = set()
    for path in package.rglob("*"):
        if path.is_symlink():
            raise ValueError("indirect package entry")
        if not path.is_dir():
            actual.add(path.relative_to(package).as_posix())
    if actual != required | {"manifest.json"}:
        raise ValueError("installed file census differs from release inventory")
    for row in report["files"]:
        path = package / row["path"]
        if sha256(path) != row["sha256"] or path.stat().st_size != row["size"]:
            raise ValueError(f"installed bytes differ for {row['path']}")
        if os.name != "nt" and path.parent == package / runtime and path != package / profiles:
            if not os.access(path, os.X_OK):
                raise ValueError("installed executable lost its permission")
    expected = {
        "kind": "committed_release_source",
        "source_path": PROFILES.as_posix(),
        "source_commit": commit,
        "sha256": sha256(PROFILES),
        "bytes": PROFILES.stat().st_size,
    }
    if (any(provenance[key] != value for key, value in expected.items())
            or "taira" not in provenance["networks"]
            or sha256(package / profiles) != expected["sha256"]):
        raise ValueError("installed network profiles differ from release source")
    return report


def unpack(archive: Path, package: Path, installed: Path, report: dict) -> None:
    """Only extract exact regular files, with lengths from the checked original."""
    sizes = {f"{package.name}/{row['path']}": row["size"] for row in report["files"]}
    sizes[f"{package.name}/manifest.json"] = (package / "manifest.json").stat().st_size
    directories = {str(parent.as_posix()) for name in sizes for parent in Path(name).parents}
    with tarfile.open(archive, "r|gz") as stream:
        for member in stream:
            if member.isdir() and member.name in directories:
                continue
            if (not member.isfile() or member.name not in sizes
                    or member.size != sizes.pop(member.name)):
                raise ValueError("unexpected, repeated or changed archive member")
            destination = installed / member.name
            destination.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
            with stream.extractfile(member) as source, destination.open("xb") as output:
                shutil.copyfileobj(source, output, length=1024 * 1024)
            if os.name != "nt":
                destination.chmod(member.mode & 0o700)
    if sizes:
        raise ValueError("archive omitted an inventoried file")


def install(host: str, commit: str, installed: Path) -> Path:
    """Validate the job's single native release before executing extracted code."""
    runtime, _, _ = layout(host, True)
    name = f"mochi-{host}-release"
    package = NATIVE / name
    archive = NATIVE / (name + ".tar.gz")
    entry, = json.loads((NATIVE / "matrix.json").read_bytes())["entries"]
    if (entry["target"] != host or entry["profile"] != "release"
            or entry["bundle"] != name or entry["bundle_dir"] != name
            or entry["manifest"] != f"{name}/manifest.json"
            or entry["archive"] != archive.name or entry["archive_sha256"] != sha256(archive)
            or entry["smoke_passed"] is not True):
        raise ValueError("missing native smoke or archive differs from release matrix")
    report = inventory(package, host, commit, desktop=True, entry=entry)
    unpack(archive, package, installed, report)
    inventory(installed / name, host, commit, desktop=True, entry=entry)
    return (installed / name / runtime).resolve(strict=True)


def check_test(selector: str, transcript: str) -> None:
    """Cargo also exits successfully for stale exact selectors that run zero tests."""
    suite = Suite("installed", filters=(selector,))
    if (verify_result(suite, transcript) != 1
            or re.findall(r"^test (\S+) \.\.\. ", transcript, re.M) != [selector]):
        raise ValueError("expected exactly the installed test requested")
    if selector.startswith("gui::preview_tests::"):
        stops = re.findall(r"MOCHI_LIVE_STOPPED phase=(\w+) running_peers=(\d+)", transcript)
        if stops != [("Stopped", "0")]:
            raise ValueError("desktop walkthrough failed to confirm clean shutdown")


def installed_test(command: list[str]) -> None:
    """Keep private fixture logs on the runner and publish only the exact pass."""
    if command[:2] != ["cargo", "test"] or command[-5:] != [
        "--", "--exact", "--ignored", "--test-threads=1", "--nocapture"
    ]:
        raise ValueError("expected one serial installed Cargo test")
    selector = command[-6]
    print(f"Running {selector}", flush=True)
    with tempfile.NamedTemporaryFile(dir=os.environ["RUNNER_TEMP"], delete=False) as log:
        path = Path(log.name)
        result = subprocess.run([*command, "--color=never", "--format=pretty"],
                                stdout=log, stderr=subprocess.STDOUT)
    try:
        result.check_returncode()
        check_test(selector, path.read_text(encoding="utf-8", errors="replace"))
    except (ValueError, subprocess.CalledProcessError):
        print(f"Private log retained in RUNNER_TEMP as {path.name}", file=sys.stderr)
        raise
    path.unlink()
    print(f"Passed {selector}")


def main(args: list[str]) -> None:
    if args[:1] == ["test"]:
        installed_test(args[1:])
        return
    host = os.environ["BUNDLE_HOST"]
    commit = os.environ["GITHUB_SHA"]
    if args == ["standalone"]:
        package = Path("target/devex-kagami-native") / f"kagami-{host}-release"
        inventory(package, host, commit, desktop=False)
    elif args == ["install"]:
        installed = Path(tempfile.mkdtemp(prefix="mochi-extracted-", dir=os.environ["RUNNER_TEMP"]))
        runtime = install(host, commit, installed)
        mochi = runtime / ("mochi.exe" if os.name == "nt" else "mochi")
        subprocess.run([str(mochi), "--help"], check=True, cwd=installed)
        with open(os.environ["GITHUB_ENV"], "a", encoding="utf-8") as env:
            env.write(f"IROHA_DEVEX_BUNDLE_BIN={runtime}\nIROHA_TEST_RUNTIME_DIRECTORY={runtime}\n")
    else:
        raise SystemExit("use standalone, install or test")


if __name__ == "__main__":
    main(sys.argv[1:])
