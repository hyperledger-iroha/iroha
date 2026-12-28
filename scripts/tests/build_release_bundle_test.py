from __future__ import annotations

import hashlib
import io
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from collections.abc import Iterator
from pathlib import Path

import pytest

from release_builder_fixture import (
    CUDA_KEY_SHA256, SOURCE_COMMIT, acceleration_record, prepare_source_fixture,
)


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "build_release_bundle.sh"
VERSION = "2.0.0-rc.2.0"
EPOCH = 1_234_567_890


@pytest.fixture
def tmp_path() -> Iterator[Path]:
    """Own every ancestor of the authenticated packaging fixtures.

    Release custody refuses shared writable ancestors. Create only this test's
    private workspace below the checkout and remove that workspace on exit.
    Test bodies keep the ordinary 022 mask so explicit safe artifact modes and
    permission refusal controls retain their coverage. Restore the caller mask
    after setup, execution, or cleanup failure.
    """
    original_umask = os.umask(0o077)
    try:
        parent = REPO_ROOT
        for component in ("target", "unit-tests", "script-tests"):
            parent /= component
            parent.mkdir(mode=0o700, exist_ok=True)
        with tempfile.TemporaryDirectory(prefix="release-bundle-", dir=parent) as directory:
            os.umask(0o022)
            yield Path(directory).resolve()
    finally:
        os.umask(original_umask)


def _write_executable(path: Path, payload: str) -> Path:
    path.write_text(payload, encoding="utf-8")
    path.chmod(0o755)
    return path


def _write_clean_git_shim(directory: Path) -> None:
    real_git = shutil.which("git")
    assert real_git is not None
    _write_executable(
        directory / "git",
        "#!/usr/bin/env python3\n"
        "import os, sys\n"
        f"real_git = {real_git!r}\n"
        "arguments = sys.argv[1:]\n"
        "if arguments and arguments[0] == 'diff':\n"
        "    counter_path = os.environ.get('IROHA_TEST_GIT_DIFF_COUNTER')\n"
        "    count = 1\n"
        "    if counter_path:\n"
        "        try:\n"
        "            count = int(open(counter_path, encoding='ascii').read()) + 1\n"
        "        except FileNotFoundError:\n"
        "            pass\n"
        "        with open(counter_path, 'w', encoding='ascii') as counter:\n"
        "            counter.write(str(count))\n"
        "    dirty_after = int(os.environ.get('IROHA_TEST_GIT_DIRTY_AFTER', '0'))\n"
        "    if os.environ.get('IROHA_TEST_GIT_ALWAYS_DIRTY') == '1' or (\n"
        "        dirty_after and count > dirty_after\n"
        "    ):\n"
        "        raise SystemExit(1)\n"
        "    raise SystemExit(0)\n"
        "if arguments == ['ls-files', '--cached', '-z']:\n"
        "    arguments = ['ls-files', '--cached', '--others', '-z']\n"
        "os.execv(real_git, [real_git, *arguments])\n",
    )


def _git_fixture_probe(tmp_path: Path, monkeypatch) -> tuple[Path, Path]:
    """Expose underlying Git calls without touching or qualifying a repository."""

    called = tmp_path / "underlying-git-called"
    real_git = _write_executable(
        tmp_path / "underlying-git",
        "#!/usr/bin/env python3\n"
        "import json, pathlib, sys\n"
        f"pathlib.Path({str(called)!r}).write_text('called', encoding='ascii')\n"
        "print(json.dumps(sys.argv[1:]))\n"
        "raise SystemExit(17)\n",
    )
    monkeypatch.setattr(shutil, "which", lambda name: str(real_git) if name == "git" else None)
    _write_clean_git_shim(tmp_path)
    return tmp_path / "git", called


def _git_fixture_environment(**overrides: str) -> dict[str, str]:
    """Make the test-only fault controls explicit rather than inheriting other tests."""

    environment = os.environ.copy()
    for name in (
        "IROHA_TEST_GIT_ALWAYS_DIRTY",
        "IROHA_TEST_GIT_DIFF_COUNTER",
        "IROHA_TEST_GIT_DIRTY_AFTER",
    ):
        environment.pop(name, None)
    environment.update(overrides)
    return environment


@pytest.mark.parametrize("always_dirty, expected", (("0", 0), ("1", 1)))
def test_bundle_git_fixture_clean_and_dirty_diff_never_delegate(
    tmp_path: Path, monkeypatch, always_dirty: str, expected: int
) -> None:
    shim, called = _git_fixture_probe(tmp_path, monkeypatch)
    result = subprocess.run(
        [str(shim), "diff", "--quiet", "--no-ext-diff", "a" * 40, "--"],
        cwd=tmp_path,
        env=_git_fixture_environment(IROHA_TEST_GIT_ALWAYS_DIRTY=always_dirty),
        capture_output=True,
        check=False,
    )
    assert result.returncode == expected, result.stderr
    assert not called.exists(), "controlled diff must not inspect the unrelated worktree"


def test_bundle_git_fixture_late_dirty_fence_counts_every_diff(
    tmp_path: Path, monkeypatch
) -> None:
    shim, called = _git_fixture_probe(tmp_path, monkeypatch)
    counter = tmp_path / "diff-count"
    environment = _git_fixture_environment(
        IROHA_TEST_GIT_DIFF_COUNTER=str(counter), IROHA_TEST_GIT_DIRTY_AFTER="1"
    )
    outcomes = [
        subprocess.run(
            [str(shim), "diff", "--quiet", "--no-ext-diff", "b" * 40, "--"],
            cwd=tmp_path,
            env=environment,
            capture_output=True,
            check=False,
        ).returncode
        for _ in range(3)
    ]
    assert outcomes == [0, 1, 1]
    assert counter.read_text(encoding="ascii") == "3"
    assert not called.exists()


def test_bundle_git_fixture_unhandled_command_keeps_real_status(
    tmp_path: Path, monkeypatch
) -> None:
    shim, called = _git_fixture_probe(tmp_path, monkeypatch)
    result = subprocess.run(
        [str(shim), "status", "--porcelain"],
        cwd=tmp_path,
        env=_git_fixture_environment(),
        capture_output=True,
        text=True,
        check=False,
    )
    assert result.returncode == 17
    assert json.loads(result.stdout) == ["status", "--porcelain"]
    assert called.read_text(encoding="ascii") == "called"


def _fixture(tmp_path: Path) -> tuple[Path, Path, str]:
    binaries = tmp_path / "binaries"
    binaries.mkdir()
    for name in (
        "iroha3d",
        "sorafs_governance_dag",
        "iroha",
        "kagami",
        "koto",
        "attachment_sanitizer",
        "sorafs_external_software_signer",
    ):
        _write_executable(
            binaries / name,
            f"#!/bin/sh\nprintf '%s\\n' {name}\n",
        )
        if name != "sorafs_external_software_signer":
            _write_executable(
                binaries / f"{name}.exe",
                f"#!/bin/sh\nprintf '%s\\n' {name}.exe\n",
            )
    zstd = _write_executable(
        tmp_path / "zstd",
        "#!/usr/bin/env python3\n"
        "import shutil, sys\n"
        "shutil.copyfileobj(sys.stdin.buffer, sys.stdout.buffer)\n",
    )
    digest = hashlib.sha256(zstd.read_bytes()).hexdigest()
    _write_clean_git_shim(tmp_path)
    return binaries, zstd, digest


def _authenticated_prebuilt(
    binaries: Path, *, destination: Path, target: str, commit: str, source_root: Path
) -> tuple[Path, str]:
    package_by_binary = {
        "iroha3d": "irohad",
        "sorafs_governance_dag": "irohad",
        "iroha": "iroha_cli",
        "kagami": "iroha_kagami",
        "koto": "kotodama_toolchain",
        "attachment_sanitizer": "iroha_torii",
        "sorafs_external_software_signer": "irohad",
    }
    destination.mkdir()
    names = [
        "iroha3d",
        "sorafs_governance_dag",
        "iroha",
        "kagami",
        "koto",
        "attachment_sanitizer",
    ]
    if "-windows-" in target:
        names = [f"{name}.exe" for name in names]
    else:
        names.append("sorafs_external_software_signer")
    rows = []
    for name in sorted(names):
        source = binaries / name
        binary = destination / name
        payload = source.read_bytes()
        binary.write_bytes(payload)
        binary.chmod(0o755)
        if source.stat().st_nlink != 1:
            os.link(binary, destination.with_name(f"{destination.name}-{name}.link"))
        package_name = name.removesuffix(".exe")
        rows.append(
            {
                "name": name,
                "package": package_by_binary[package_name],
                "sha256": hashlib.sha256(payload).hexdigest(),
                "size": len(payload),
            }
        )
    selected_features = (
        []
        if "-windows-" in target
        else ["irohad/external-software-signer-bin"]
    )
    manifest = {
        "schema": "iroha.release_prebuilt_provenance",
        "schema_version": 1,
        "source_commit": commit,
        "cargo_lock_sha256": hashlib.sha256(
            (source_root / "Cargo.lock").read_bytes()
        ).hexdigest(),
        "target": target,
        "cargo_profile": "deploy",
        "default_features": True,
        "selected_features": selected_features,
        "acceleration": acceleration_record(target),
        "binaries": rows,
    }
    payload = (
        json.dumps(
            manifest,
            indent=2,
            sort_keys=True,
            ensure_ascii=True,
            allow_nan=False,
        )
        + "\n"
    ).encode()
    path = destination / "release-prebuilt-provenance.json"
    path.write_bytes(payload)
    path.chmod(0o644)
    return destination, hashlib.sha256(payload).hexdigest()


def _run(
    output: Path,
    binaries: Path,
    zstd: Path,
    digest: str,
    *,
    env: dict[str, str] | None = None,
    omit_options: set[str] | None = None,
    target: str = "x86_64-unknown-linux-gnu",
    cuda_approval: bool = True,
    zstd_dylib_digest: str | None = None,
) -> subprocess.CompletedProcess[str]:
    environment = os.environ.copy()
    environment["PATH"] = f"{zstd.parent}{os.pathsep}{environment['PATH']}"
    environment["SOURCE_DATE_EPOCH"] = str(EPOCH)
    environment.update(env or {})
    source_root = prepare_source_fixture(REPO_ROOT, output.with_name(f".{output.name}-source"), environment, cuda_approval=cuda_approval)
    commit = SOURCE_COMMIT
    authenticated_binaries, provenance_digest = _authenticated_prebuilt(
        binaries,
        destination=output.with_name(
            f".{output.name}-prebuilt-{target.replace('/', '_')}"
        ),
        target=target,
        commit=commit,
        source_root=source_root,
    )
    option_pairs = [
        ("--target", target),
        ("--source-commit", commit),
        ("--source-date-epoch", environment["SOURCE_DATE_EPOCH"]),
        ("--prebuilt-bin-dir", str(authenticated_binaries)),
        ("--trusted-prebuilt-provenance-sha256", provenance_digest),
        ("--artifacts-dir", str(output)),
        ("--zstd", str(zstd)),
        ("--trusted-zstd-sha256", digest),
    ]
    if zstd_dylib_digest is not None:
        option_pairs.append(("--trusted-zstd-dylib-sha256", zstd_dylib_digest))
    omitted = omit_options or set()
    command = [str(source_root / "scripts/build_release_bundle.sh")]
    for option, value in option_pairs:
        if option not in omitted:
            command.extend([option, value])
    return subprocess.run(
        command,
        cwd=source_root,
        env=environment,
        text=True,
        capture_output=True,
        check=False,
    )


@pytest.mark.parametrize(
    "missing_option",
    ("--target", "--source-commit", "--source-date-epoch"),
)
def test_bundle_requires_reviewed_release_identity_before_outputs(
    tmp_path: Path,
    missing_option: str,
) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    output = tmp_path / "out"
    result = _run(
        output,
        binaries,
        zstd,
        digest,
        omit_options={missing_option},
    )
    assert result.returncode != 0
    assert "Usage:" in result.stderr
    assert not output.exists()


def test_bundle_requires_authenticated_prebuilt_corridor_before_outputs(
    tmp_path: Path,
) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    output = tmp_path / "out"
    result = _run(
        output,
        binaries,
        zstd,
        digest,
        omit_options={
            "--prebuilt-bin-dir",
            "--trusted-prebuilt-provenance-sha256",
        },
    )
    assert result.returncode != 0
    assert (
        "--prebuilt-bin-dir is required for deterministic release bundles"
        in result.stderr
    )
    assert not output.exists()


def test_bundle_does_not_ship_an_unmaterialized_genesis_manifest() -> None:
    source = SCRIPT.read_text(encoding="utf-8")

    assert "for name in client.toml config.toml; do" in source
    assert "for name in genesis.json client.toml config.toml; do" not in source


def _outputs(
    root: Path, *, os_tag: str = "linux", arch: str = "x86_64"
) -> dict[str, Path]:
    stem = f"iroha3-{VERSION}-{os_tag}-{arch}.tar.zst"
    return {
        "archive": root / stem,
        "checksum": root / f"{stem}.sha256",
        "manifest": root / f"iroha3-{VERSION}-{os_tag}-{arch}-manifest.json",
    }


def _target_fixture(target: str, native: bool) -> bytes:
    """Supply a real CLI for native probes and non-runnable headers for foreign targets."""
    if native:
        return Path(sys.executable).read_bytes()
    arm = target.startswith("aarch64-")
    header = bytearray(256)
    if target.endswith("-linux-gnu"):
        header[:7] = b"\x7fELF\x02\x01\x01"
        header[16:20] = bytes([2, 0, 183 if arm else 62, 0])
    elif target.endswith("-apple-darwin"):
        header[:4] = b"\xcf\xfa\xed\xfe"
        header[4:8] = bytes([12 if arm else 7, 0, 0, 1])
        header[12] = 2
    else:
        header[:2] = b"MZ"
        header[60] = 128
        header[128:134] = b"PE\0\0\x64\x86"
        header[150:154] = b"\x02\x00\x0b\x02"
    return bytes(header)


def _koto_version_lines() -> list[str]:
    identity = (REPO_ROOT / "crates/iroha_core/src/release_identity.rs").read_text()
    abi = re.search(r'const ABI: &str = "([0-9a-f]{64})";', identity)
    assert abi
    return [
        f"koto {VERSION}",
        f"compiler: kotodama_lang/{VERSION}",
        "target: IVM 1.1 bytecode (.to), ABI v1",
        f"abi_hash: {abi[1]}",
    ]


def _check_koto_output(payload: str, version: str | None = None) -> subprocess.CompletedProcess:
    """Load the checker in the isolated interpreter required by native Windows."""
    return subprocess.run(
        [sys.executable, "-I", "-B", "-S", "-c", """
import json, runpy, sys
from pathlib import Path
if sys.platform != "win32":
    sys.path.insert(0, str(Path("scripts").resolve()))
checker = runpy.run_path("ci/release_bundle.py")
if sys.argv[1]:
    checker["check_koto_probe"](sys.stdin.read().splitlines(), sys.argv[1])
else:
    print(json.dumps(checker["check_koto_arguments"](sys.stdin.buffer.read())))
""", version or ""],
        cwd=REPO_ROOT, input=payload, text=True, capture_output=True, timeout=30,
    )


def test_native_koto_probe_checks_the_full_compiler_identity() -> None:
    lines = _koto_version_lines()
    _check_koto_output("\n".join(lines), VERSION).check_returncode()
    for malformed in [
        ["Python 3.12"], lines[:-1], lines + ["extra"], ["koto 1", *lines[1:]],
        [lines[0], "compiler: kotodama_lang/1", *lines[2:]],
        [*lines[:2], "target: other", lines[3]], [*lines[:3], "abi_hash: " + "00" * 32],
    ]:
        result = _check_koto_output("\n".join(malformed), VERSION)
        assert result.returncode and "koto --version" in result.stderr
    result = _check_koto_output("\n".join(lines), "1.0.0")
    assert result.returncode and "koto --version" in result.stderr


def _koto_argument_report() -> dict:
    return {
        "seiyaku": "Chain", "target": "chain.ko", "passed": 1, "failed": 0,
        "tests": [{
            "name": "independent_arguments", "file": "chain.test.ko", "passed": True,
            "failure": None, "gas": 7615,
            "calls": [{"kotoage": "zero", "gas": 3685}, {"kotoage": "any", "gas": 3930}],
        }],
    }


def test_compare_native_requires_all_five_matching_release_inventories(tmp_path: Path) -> None:
    """Synthetic reports exercise reconciliation only. No native binary runs here."""
    targets = {
        "aarch64-apple-darwin": ("mac", "aarch64"),
        "x86_64-apple-darwin": ("mac", "x86_64"),
        "aarch64-unknown-linux-gnu": ("linux", "aarch64"),
        "x86_64-unknown-linux-gnu": ("linux", "x86_64"),
        "x86_64-pc-windows-msvc": ("win", "x86_64"),
    }
    artifacts = tmp_path / "artifacts"
    native = tmp_path / "native"
    artifacts.mkdir()
    native.mkdir()
    rows = []
    common = {"version": VERSION, "commit": SOURCE_COMMIT, "built_at": "2009-02-13T23:31:30Z"}
    gas = {"zero": 3685, "any": 3930}
    for target, (system, arch) in targets.items():
        stem = f"iroha3-{VERSION}-{system}-{arch}"
        inventory = f"release_bundle_inventory-{system}-{arch}.json"
        suffix = ".exe" if system == "win" else ""
        names = ["iroha3d", "iroha", "kagami", "koto", "sorafs_governance_dag", "attachment_sanitizer"]
        paths = [f"bin/{name}{suffix}" for name in names]
        if not suffix:
            paths.extend(["bin/sorafs_external_software_signer", "libexec/iroha-runtime-provider-broker-v1"])
        binaries = [{"name": Path(path).name, "path": path, "size": 10,
                     "sha256": hashlib.sha256(target.encode()).hexdigest()} for path in paths]
        entry = {**common, "profile": "iroha3", "config": "nexus", "features": "",
                 "target": target, "os": system, "arch": arch, "profile_dir": stem,
                 "bundle": f"/builder/{stem}.tar.zst", "bundle_size": 100,
                 "bundle_sha256": hashlib.sha256(stem.encode()).hexdigest(),
                 "executables": binaries, "native_probes": "not_run_foreign_target"}
        report = {"entries": [entry]}
        payload = json.dumps(report).encode()
        (artifacts / inventory).write_bytes(payload)
        rows.extend([
            {"profile": "iroha3", "target": target, "kind": "bundle", "format": "tar.zst",
             "path": f"{stem}.tar.zst", "sha256": entry["bundle_sha256"], "size": 100},
            {"profile": "shared", "target": target, "kind": "bundle-inventory", "format": "json",
             "path": inventory, "sha256": hashlib.sha256(payload).hexdigest(), "size": len(payload)},
        ])
        entry.update(native_probes="passed", bundle=f"/runner/{stem}.tar.zst")
        for row, flag in zip(binaries, ["--version", "--help", "--help", "--version"]):
            row.update(command=f"{row['name']} {flag}", command_output=["ok"])
        binaries[3].update(argument_probe_gas=gas, command_output=_koto_version_lines())
        (native / inventory).write_text(json.dumps(report))

    manifest = {**common, "schema": "iroha.release_manifest", "schema_version": 1,
                "source_date_epoch": EPOCH, "os": "multi", "arch": "multi",
                "artifacts": sorted(rows, key=lambda item: item["path"])}
    manifest_path = tmp_path / "release_manifest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2, sort_keys=True) + "\n")
    pin = hashlib.sha256(manifest_path.read_bytes()).hexdigest()

    def run(digest=pin):
        return subprocess.run(
            [sys.executable, "-I", "-B", "-S", "scripts/run_isolated_release_tool.py", "--stdin",
             "compare-native", "--manifest", manifest_path, "--verified-manifest-sha256", digest,
             "--native-dir", native], cwd=REPO_ROOT, text=True, capture_output=True,
            input=(REPO_ROOT / "ci/release_bundle.py").read_text(), timeout=30,
        )

    valid = run()
    assert valid.returncode == 0, valid.stderr
    result = json.loads(valid.stdout)
    assert set(result["targets"]) == set(targets)
    assert result["argument_probe_gas"] == gas and result["manifest_sha256"] == pin
    for target, (system, arch) in targets.items():
        receipt = result["targets"][target]
        name = "bin/koto.exe" if system == "win" else "bin/koto"
        assert receipt["executables"][name] == hashlib.sha256(target.encode()).hexdigest()
        path = native / f"release_bundle_inventory-{system}-{arch}.json"
        assert receipt["inventory_sha256"] == hashlib.sha256(path.read_bytes()).hexdigest()
    assert run("0" * 64).returncode
    path = native / "release_bundle_inventory-win-x86_64.json"
    original = path.read_text()
    path.unlink()
    assert run().returncode
    for change in (
        lambda item: item.update(target="aarch64-apple-darwin"),
        lambda item: item.update(native_probes="not_run_foreign_target"),
        lambda item: item.update(commit="1" * 40),
        lambda item: item.update(bundle_sha256="0" * 64),
        lambda item: item["executables"][3].update(sha256="2" * 64),
        lambda item: item["executables"][3].update(command_output=["koto 1"]),
        lambda item: item["executables"][3].update(argument_probe_gas={"zero": 3686, "any": 3929}),
        lambda item: item["executables"][3].update(argument_probe_gas={"zero": True, "any": 3930}),
        lambda item: item["executables"][0].pop("command"),
        lambda item: item["executables"][1].update(command_output=["  "]),
        lambda item: item["executables"].append(item["executables"][3]),
    ):
        document = json.loads(original)
        change(document["entries"][0])
        path.write_text(json.dumps(document))
        assert run().returncode
    path.write_text(original)
    (artifacts / path.name).write_text(original)
    assert run().returncode


def test_native_koto_probe_requires_executed_calls() -> None:
    raw = json.dumps(_koto_argument_report())
    valid = _check_koto_output(raw)
    valid.check_returncode()
    assert json.loads(valid.stdout) == {"zero": 3685, "any": 3930}
    for invalid in ('{"failed":1,' + raw[1:], '{"duration_ns":NaN,' + raw[1:]):
        result = _check_koto_output(invalid)
        assert result.returncode and "koto test" in result.stderr
    for change in ({"passed": 0}, {"failed": 1}, {"passed": True}, {"failed": False},
                   {"tests": []}, {"target": "other.ko"}):
        report = {**_koto_argument_report(), **change}
        result = _check_koto_output(json.dumps(report))
        assert result.returncode and "koto test" in result.stderr
    for change in ({"passed": False}, {"failure": {}}, {"name": "other"}, {"gas": 0}, {"gas": 7616},
                   {"gas": 2**64, "calls": [{"kotoage": "zero", "gas": 1},
                                            {"kotoage": "any", "gas": 2**64 - 1}]},
                   {"calls": []}, {"calls": [{"kotoage": "zero", "gas": 3685}] * 2}):
        report = _koto_argument_report()
        report["tests"][0].update(change)
        result = _check_koto_output(json.dumps(report))
        assert result.returncode and "koto test" in result.stderr


@pytest.mark.parametrize(
    "target,os_tag,arch",
    [
        ("x86_64-unknown-linux-gnu", "linux", "x86_64"),
        ("aarch64-unknown-linux-gnu", "linux", "aarch64"),
        ("x86_64-apple-darwin", "mac", "x86_64"),
        ("aarch64-apple-darwin", "mac", "aarch64"),
        ("x86_64-pc-windows-msvc", "win", "x86_64"),
    ],
)
def test_bundle_ci_consumes_real_archive_across_targets(
    tmp_path: Path, target: str, os_tag: str, arch: str
) -> None:
    binaries, _, _ = _fixture(tmp_path)
    host_os = {"linux": "linux", "darwin": "mac", "win32": "win"}.get(sys.platform)
    machine = platform.machine().lower()
    host_arch = {"arm64": "aarch64", "amd64": "x86_64"}.get(machine, machine)
    native = (os_tag, arch) == (host_os, host_arch)
    body = _target_fixture(target, native)
    for path in binaries.iterdir():
        path.write_bytes(body)
    if native:
        # Exercise both commands through the archive's native executable.
        version = json.dumps("\n".join(_koto_version_lines()))
        report = json.dumps(json.dumps(_koto_argument_report()))
        compiler = binaries / ("koto.exe" if os_tag == "win" else "koto")
        subprocess.run(
            ["rustc", "--crate-name", "koto_probe", "-o", compiler, "-"],
            input=('fn main() { let args = std::env::args().skip(1).collect::<Vec<_>>(); '
                   'if args == ["--version"] { '
                   f'println!("{{}}", {version}); }} else {{ '
                   'assert_eq!(args, ["test", "chain.test.ko", "--format", "json"]); '
                   'assert!(std::path::Path::new("chain.ko").is_file()); '
                   f'println!("{{}}", {report}); }} }}'),
            text=True, check=True, cwd=REPO_ROOT,
        )
    compressor = shutil.which("zstd")
    assert compressor, "release bundle CI requires zstd"
    zstd = Path(compressor).resolve()
    dylib = zstd.parent.parent / "lib/libzstd.1.dylib"
    dylib_digest = None
    if sys.platform == "darwin" and dylib.is_file():
        dylib_digest = hashlib.sha256(dylib.read_bytes()).hexdigest()
    output = tmp_path / "out"
    result = _run(
        output, binaries, zstd, hashlib.sha256(zstd.read_bytes()).hexdigest(),
        target=target, zstd_dylib_digest=dylib_digest,
    )
    assert result.returncode == 0, result.stderr
    bundle = _outputs(output, os_tag=os_tag, arch=arch)["archive"]
    report = tmp_path / "inventory.json"
    inventory = REPO_ROOT / "ci/release_bundle_inventory.sh"
    smoke = REPO_ROOT / "ci/release_bundle_smoke.sh"
    result = subprocess.run(
        [inventory, "--output", report, "--expect-version", VERSION, "--zstd", zstd, bundle],
        cwd=tmp_path, capture_output=True, text=True,
        env={**os.environ, "PATH": f"{tmp_path}{os.pathsep}{os.environ['PATH']}"},
    )
    assert result.returncode == 0, result.stderr
    entry, = json.loads(report.read_text())["entries"]
    assert entry["target"] == target
    assert entry["required_config_files"] == ["config/client.toml", "config/config.toml"]
    assert entry["bundle_sha256"] == hashlib.sha256(bundle.read_bytes()).hexdigest()
    executables = entry["executables"]
    assert len(executables) == (6 if os_tag == "win" else 8)
    assert all(row["name"].endswith(".exe") == (os_tag == "win") for row in executables)
    for row in executables:
        source = binaries / row["name"]
        payload = source.read_bytes() if source.is_file() else body
        assert row["sha256"] == hashlib.sha256(payload).hexdigest()
    check = subprocess.run([smoke, bundle], cwd=tmp_path, capture_output=True, text=True)
    if native:
        assert entry["native_probes"] == "passed"
        koto, = (row for row in executables if Path(row["name"]).stem == "koto")
        assert koto["command_output"] == _koto_version_lines()
        assert koto["argument_probe_gas"] == {"zero": 3685, "any": 3930}
        assert {row["command"] for row in executables if "command" in row} == {
            f"{program}{'.exe' if os_tag == 'win' else ''} {option}"
            for program, option in (("iroha3d", "--version"), ("iroha", "--help"), ("kagami", "--help"), ("koto", "--version"))
        }
        assert check.returncode == 0, check.stderr
    else:
        assert entry["native_probes"] == "not_run_foreign_target"
        assert all("command" not in row for row in executables)
        assert check.returncode != 0
        assert "matching host" in check.stderr


@pytest.mark.parametrize(
    "fault,diagnostic",
    [
        ("genesis", "expected only config/client.toml"),
        ("missing-client", "expected only config/client.toml"),
        ("wrong-arch", "not an executable for"),
        ("missing-execute", "not an executable for"),
        ("wrong-name", "unexpected binary inventory"),
        ("missing-koto", "unexpected binary inventory"),
        ("bad-config", "expected iroha3 profile"),
        ("wrong-profile", "expected iroha3 profile"),
        ("wrong-target", "profile and archive name must match"),
        ("version", "expected version"),
    ],
)
def test_bundle_inventory_rejects_invalid_layout_before_probing(
    tmp_path: Path, fault: str, diagnostic: str
) -> None:
    stem = f"iroha3-{VERSION}-win-x86_64"
    target = "x86_64-pc-windows-msvc"
    profile = {
        "profile": "invalid" if fault == "wrong-profile" else "iroha3",
        "config": "invalid" if fault == "bad-config" else "nexus",
        "version": VERSION,
        "target": "x86_64-apple-darwin" if fault == "wrong-target" else target,
        "os": "win",
        "arch": "x86_64",
        "external_software_signer": "absent",
        "commit": SOURCE_COMMIT,
        "features": "",
        "built_at": "2009-02-13T23:31:30Z",
    }
    files = {
        "PROFILE.toml": "".join(f'{key} = "{value}"\n' for key, value in profile.items()).encode(),
        "config/config.toml": b"[nexus]\n",
        "config/client.toml": b"[account]\n",
    }
    for name in ("iroha3d", "iroha", "kagami", "koto", "sorafs_governance_dag", "attachment_sanitizer"):
        files[f"bin/{name}.exe"] = _target_fixture(target, native=False)
    if fault == "genesis":
        files["config/genesis.json"] = b"{}"
    if fault == "missing-client":
        del files["config/client.toml"]
    if fault == "wrong-arch":
        files["bin/iroha.exe"] = _target_fixture("aarch64-unknown-linux-gnu", native=False)
    if fault == "missing-koto":
        del files["bin/koto.exe"]
    if fault == "wrong-name":
        files["bin/kagami"] = files.pop("bin/kagami.exe")
    payload = io.BytesIO()
    with tarfile.open(fileobj=payload, mode="w") as archive:
        for name in ("bin", "config"):
            directory = tarfile.TarInfo(f"{stem}/{name}")
            directory.type = tarfile.DIRTYPE
            archive.addfile(directory)
        for name, body in files.items():
            item = tarfile.TarInfo(f"{stem}/{name}")
            item.size = len(body)
            if name.startswith("bin/") and fault != "missing-execute":
                item.mode = 0o755
            archive.addfile(item, io.BytesIO(body))
    bundle = tmp_path / f"{stem}.tar.zst"
    bundle.write_bytes(subprocess.check_output(["zstd", "-cq"], input=payload.getvalue()))
    report = tmp_path / "inventory.json"
    expected_version = "wrong" if fault == "version" else VERSION
    result = subprocess.run(
        [REPO_ROOT / "ci/release_bundle_inventory.sh", "--output", report,
         "--expect-version", expected_version, bundle],
        cwd=tmp_path, text=True, capture_output=True,
    )
    assert result.returncode != 0
    assert diagnostic in result.stderr
    assert not report.exists()


def test_bundle_replay_is_byte_identical_and_metadata_normalized(
    tmp_path: Path,
) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    first_root = tmp_path / "first"
    second_root = tmp_path / "second"
    first = _run(first_root, binaries, zstd, digest)
    second = _run(second_root, binaries, zstd, digest)
    assert first.returncode == second.returncode == 0, first.stderr + second.stderr
    for key, first_path in _outputs(first_root).items():
        assert first_path.read_bytes() == _outputs(second_root)[key].read_bytes()

    outputs = _outputs(first_root)
    with tarfile.open(outputs["archive"], "r:") as archive:
        members = archive.getmembers()
        assert [member.name for member in members] == sorted(
            member.name for member in members
        )
        assert all(member.mtime == EPOCH for member in members)
        assert all(member.uid == member.gid == 0 for member in members)
        assert all(member.uname == member.gname == "" for member in members)
        assert all(member.mode in {0o644, 0o755} for member in members)
        bundle_root = f"iroha3-{VERSION}-linux-x86_64"
        expected_binaries = {
            f"{bundle_root}/bin/{name}"
            for name in (
                "iroha3d",
                "sorafs_governance_dag",
                "iroha",
                "kagami",
                "koto",
                "attachment_sanitizer",
                "sorafs_external_software_signer",
            )
        }
        actual_binaries = {
            member.name
            for member in members
            if member.name.startswith(f"{bundle_root}/bin/")
        }
        assert actual_binaries == expected_binaries
        signer = archive.extractfile(
            f"{bundle_root}/bin/sorafs_external_software_signer"
        )
        alias = archive.extractfile(
            f"{bundle_root}/libexec/iroha-runtime-provider-broker-v1"
        )
        assert signer is not None and alias is not None
        assert signer.read() == alias.read()
        names = {member.name for member in members}
        assert f"{bundle_root}/config/client.toml" in names
        assert f"{bundle_root}/config/config.toml" in names
        assert f"{bundle_root}/config/genesis.json" not in names
        assert (
            f"{bundle_root}/share/iroha/sorafs/external_software_signer/"
            "sorafs-external-software-signer@.service"
        ) in names
    manifest = json.loads(outputs["manifest"].read_text(encoding="utf-8"))
    assert manifest["profile"] == "iroha3"
    assert manifest["config"] == "nexus"
    assert manifest["commit"] and len(manifest["commit"]) == 40
    assert manifest["source_date_epoch"] == EPOCH
    assert manifest["built_at"] == "2009-02-13T23:31:30Z"
    assert manifest["target"] == "x86_64-unknown-linux-gnu"
    assert manifest["compressor"]["sha256"] == digest
    assert manifest["artifacts"][0]["file"] == outputs["archive"].name
    assert manifest["external_software_signer"] == {
        "packaged": True,
        "binary": "bin/sorafs_external_software_signer",
        "broker_alias": "libexec/iroha-runtime-provider-broker-v1",
        "windows_supported": False,
    }


def test_bundle_macos_closes_launchd_inventory(tmp_path: Path) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    output = tmp_path / "out"
    result = _run(
        output,
        binaries,
        zstd,
        digest,
        target="aarch64-apple-darwin",
    )
    assert result.returncode == 0, result.stderr
    archive_path = _outputs(output, os_tag="mac", arch="aarch64")["archive"]
    with tarfile.open(archive_path, "r:") as archive:
        names = {member.name for member in archive.getmembers()}
    root = f"iroha3-{VERSION}-mac-aarch64"
    for role in (
        "proof-outcome",
        "repair",
        "reserve",
        "orderbook",
        "governance-dag",
        "potr-gateway",
        "potr-provider",
        "billing",
        "evidence-viewer",
        "pop-credentials",
    ):
        assert (
            f"{root}/share/iroha/sorafs/external_software_signer/launchd/"
            f"org.hyperledger.iroha.sorafs-signer-{role}.plist"
        ) in names

    assert not any("sorafs-signer-stream-token" in name for name in names)
    with tarfile.open(archive_path, "r:") as archive:
        launcher = archive.extractfile(
            f"{root}/share/iroha/sorafs/external_software_signer/launchd/"
            "sorafs-external-software-signer-launchd-v1"
        )
        assert launcher is not None
        assert b"|stream-token|" not in launcher.read()


def test_bundle_windows_excludes_signer_and_never_smokes_it(tmp_path: Path) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    output = tmp_path / "out"
    result = _run(
        output,
        binaries,
        zstd,
        digest,
        target="x86_64-pc-windows-msvc",
    )
    assert result.returncode == 0, result.stderr
    outputs = _outputs(output, os_tag="win")
    with tarfile.open(outputs["archive"], "r:") as archive:
        names = {member.name for member in archive.getmembers()}
    root = f"iroha3-{VERSION}-win-x86_64"
    assert f"{root}/bin/koto.exe" in names
    assert f"{root}/WINDOWS-UNSUPPORTED-EXTERNAL-SOFTWARE-SIGNER.md" in names
    assert not any("sorafs_external_software_signer" in name for name in names)
    assert not any("runtime-provider-broker-v1" in name for name in names)
    manifest = json.loads(outputs["manifest"].read_text(encoding="utf-8"))
    assert manifest["external_software_signer"]["packaged"] is False
    assert manifest["external_software_signer"]["binary"] is None


def test_bundle_refuses_stale_output_without_replacement(tmp_path: Path) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    output = tmp_path / "out"
    output.mkdir()
    archive = _outputs(output)["archive"]
    archive.write_bytes(b"preserve")
    result = _run(output, binaries, zstd, digest)
    assert result.returncode != 0
    assert "refusing stale reuse" in result.stderr
    assert archive.read_bytes() == b"preserve"


def test_bundle_rejects_dirty_reviewed_source_before_outputs(tmp_path: Path) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    output = tmp_path / "out"
    result = _run(
        output,
        binaries,
        zstd,
        digest,
        env={"IROHA_TEST_GIT_ALWAYS_DIRTY": "1"},
    )
    assert result.returncode != 0
    assert "tracked working-tree drift" in result.stderr
    assert not output.exists()


def test_bundle_rechecks_reviewed_source_after_manifest(tmp_path: Path) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    output = tmp_path / "out"
    result = _run(
        output,
        binaries,
        zstd,
        digest,
        env={
            "IROHA_TEST_GIT_DIFF_COUNTER": str(tmp_path / "git-diff-count"),
            "IROHA_TEST_GIT_DIRTY_AFTER": "1",
        },
    )
    assert result.returncode != 0
    assert "tracked working-tree drift" in result.stderr
    assert _outputs(output)["manifest"].is_file()


def test_bundle_rejects_untrusted_compressor_and_scrubs_archive(
    tmp_path: Path,
) -> None:
    binaries, zstd, _ = _fixture(tmp_path)
    output = tmp_path / "out"
    result = _run(output, binaries, zstd, "0" * 64)
    assert result.returncode != 0
    assert "zstd executable SHA256 is not trusted" in result.stderr
    assert not _outputs(output)["archive"].exists()


def test_bundle_rejects_compressor_path_replacement_during_launch(
    tmp_path: Path,
) -> None:
    binaries, zstd, _ = _fixture(tmp_path)
    zstd.write_text(
        "#!/usr/bin/env python3\n"
        "import os, pathlib, shutil, sys\n"
        "source = pathlib.Path(os.environ['MUTATE_ZSTD_SOURCE'])\n"
        "saved = source.with_name(source.name + '.saved')\n"
        "source.rename(saved)\n"
        "source.write_text('#!/bin/sh\\nexit 99\\n', encoding='utf-8')\n"
        "source.chmod(0o755)\n"
        "source.unlink()\n"
        "saved.rename(source)\n"
        "shutil.copyfileobj(sys.stdin.buffer, sys.stdout.buffer)\n",
        encoding="utf-8",
    )
    zstd.chmod(0o755)
    digest = hashlib.sha256(zstd.read_bytes()).hexdigest()
    output = tmp_path / "out"
    result = _run(
        output,
        binaries,
        zstd,
        digest,
        env={"MUTATE_ZSTD_SOURCE": str(zstd)},
    )
    assert result.returncode != 0
    assert "zstd executable changed during archive creation" in result.stderr
    assert not _outputs(output)["archive"].exists()


def test_bundle_rejects_hardlinked_prebuilt_binary(tmp_path: Path) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    os.link(binaries / "iroha", tmp_path / "binary-hardlink")
    result = _run(tmp_path / "out", binaries, zstd, digest)
    assert result.returncode != 0
    assert "exactly one hard link" in result.stderr
    assert not _outputs(tmp_path / "out")["archive"].exists()


@pytest.mark.parametrize("epoch", ("", "-1", "+1", "01", "4294967296"))
def test_bundle_rejects_invalid_epoch(tmp_path: Path, epoch: str) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    result = _run(
        tmp_path / "out",
        binaries,
        zstd,
        digest,
        env={"SOURCE_DATE_EPOCH": epoch},
    )
    assert result.returncode != 0
    assert (
        "SOURCE_DATE_EPOCH" in result.stderr
        or "--source-date-epoch" in result.stderr
    )
    assert not (tmp_path / "out").exists()


def test_bundle_source_has_no_stale_or_nondeterministic_packaging_paths() -> None:
    source = SCRIPT.read_text(encoding="utf-8")
    for marker in (
        "git rev-parse --short",
        "date -u",
        "cp -a",
        'rm -rf "$bundle_dir"',
        "tar -C",
        "sha256sum",
        "shasum",
    ):
        assert marker not in source
    assert "build_release_tar_zst.py" in source
    assert "write_release_checksum.py" in source
    assert "--trusted-zstd-sha256" in source
    assert 'command -v zstd' not in source
    assert "resolve_release_epoch.py" not in source


def test_bundle_requires_independent_cuda_review_input(tmp_path: Path) -> None:
    binaries, zstd, digest = _fixture(tmp_path)
    output = tmp_path / "out"
    result = _run(output, binaries, zstd, digest, cuda_approval=False)
    assert result.returncode != 0
    assert "shipping CUDA requires source-approved REVIEWED_CUDA_BUNDLE_PINS" in result.stderr
    assert not _outputs(output)["archive"].exists()


@pytest.mark.parametrize("relative", ("defaults/nexus/config.toml", "scripts/untracked_guard_input.py"))
def test_synthetic_packaging_fixture_keeps_actual_source_drift_guard(tmp_path: Path, relative: str) -> None:
    environment = _git_fixture_environment()
    source = prepare_source_fixture(REPO_ROOT, tmp_path / "fixture", environment)
    command = ["python3", "-I", "-S", str(source / "scripts/check_release_feature_graph.py"), "--validate-source-commit", SOURCE_COMMIT]
    initial = subprocess.run(command, cwd=source, env=environment, text=True, capture_output=True)
    assert initial.returncode == 0, initial.stderr
    changed = source / relative
    changed.write_text((changed.read_text() if changed.exists() else "") + "\n# changed after fixture seal\n")
    result = subprocess.run(command, cwd=source, env=environment, text=True, capture_output=True)
    assert result.returncode != 0
    assert "trusted release source surface drifted" in result.stderr
