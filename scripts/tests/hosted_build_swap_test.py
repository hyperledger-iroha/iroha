"""Exercise bounded hosted swap provisioning without privileged host mutations."""

from __future__ import annotations

import functools
import importlib.util
from pathlib import Path
import re
import stat
import subprocess
import tomllib
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("hosted_build_swap", ROOT / "ci/provision_hosted_build_swap.py")
assert SPEC and SPEC.loader
swap = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(swap)


def test_only_the_long_running_swap_lanes_get_six_hours():
    workflow = (ROOT / ".github/workflows/pr.yml").read_text(encoding="utf-8")
    job = workflow.split("\n  rust_affected_swap:\n", 1)[1].split("\n  rust_privacy:", 1)[0]
    assert job.count("timeout-minutes:") == 1
    assert (
        "timeout-minutes: ${{ (startsWith(matrix.lane, 'node') || matrix.lane == 'execution-kagemusha') "
        "&& 360 || 240 }}" in job
    )


@pytest.mark.parametrize("name,owner,action", [
    ("rust_node_tests.yml", "build", "start-archived-test-container"),
    ("pr.yml", "rust_affected_swap", "start-core-test-container"),
])
def test_pr_node_build_reclaims_only_hosted_linux_tools_before_cache_restore(name, owner, action):
    """Keep disk space for both the node archive and the standalone Deploy builds."""
    workflow = (ROOT / ".github/workflows" / name).read_text(encoding="utf-8")
    job = re.split(r"(?m)^  [a-z_]+:$", workflow.split(f"\n  {owner}:\n", 1)[1], maxsplit=1)[0]
    steps = re.split(r"(?m)^      - ", job)[1:]
    (reserve,) = (step for step in steps if "sudo rm" in step)
    if owner == "build":
        assert "matrix.lane" not in reserve
        assert workflow.count("sudo rm") == 1
    else:
        assert "if: startsWith(matrix.lane, 'node')" in reserve
        assert workflow.count('--deploy-slice "${{ matrix.deploy_slice }}"') == 1
        assert '--checks clippy,build,test,doc\n          --deploy-slice "${{ matrix.deploy_slice }}"' in job
    assert "runs-on: ubuntu-24.04" in job
    assert "RUNNER_ENVIRONMENT: ${{ runner.environment }}" in reserve
    commands = [line.strip() for line in reserve.splitlines()]
    cleanup = commands.index(
        "sudo rm -rf -- /usr/local/lib/android /usr/share/dotnet /opt/ghc /usr/local/.ghcup"
    )
    strict = commands.index("set -euo pipefail")
    assert strict < commands.index('test "$RUNNER_ENVIRONMENT" = github-hosted') < cleanup
    assert strict < commands.index('test "$RUNNER_OS" = Linux') < cleanup
    assert job.index(reserve) < job.index("Swatinem/rust-cache@") < job.index(action)


@pytest.mark.parametrize("name,owner,action", [
    ("rust_node_tests.yml", "tests", "start-archived-test-container"),
    ("pr.yml", "rust_affected_swap", "start-core-test-container"),
])
def test_node_fixture_root_is_private_and_belongs_to_the_container_user(name, owner, action):
    """Keep the entire fixture path private without changing the runner's shared /tmp."""
    workflow = (ROOT / ".github/workflows" / name).read_text(encoding="utf-8")
    job = re.split(r"(?m)^  [a-z_]+:$", workflow.split(f"\n  {owner}:\n", 1)[1], maxsplit=1)[0]
    steps = re.split(r"(?m)^      - ", job)[1:]
    (setup,) = (step for step in steps if "install -d" in step)
    assert "docker exec --user 0 --workdir / iroha-core-tests" in setup
    assert 'install -d -m 0700 -o "$(id -u)" -g "$(id -g)" /iroha-tmp' in setup
    assert "docker exec iroha-core-tests test -w /iroha-tmp" in setup
    if owner == "tests":
        assert "if:" not in setup
        assert "--env RUST_MIN_STACK=33554432" in job
        tmpdir = job.index("--env TMPDIR=/iroha-tmp")
        run = job.index('iroha-core-tests python3 -I -S ci/node_test_archives.py --run "$GROUP"', tmpdir)
    else:
        assert "if: startsWith(matrix.lane, 'node')" in setup
        tmpdir = job.index('--env TMPDIR="${{ startsWith(matrix.lane, \'node\') && \'/iroha-tmp\' || \'/tmp\' }}"')
        run = job.index("iroha-core-tests\n          python3 scripts/rust_ci.py run", tmpdir)
    assert job.index(action) < job.index(setup) < tmpdir < run


def test_cli_native_packaging_has_time_for_cold_release_builds():
    """Keep the longer timeout local to native packaging, including archive replay."""
    workflow = (ROOT / ".github/workflows/sorafs-cli-release.yml").read_text(encoding="utf-8")
    package = workflow.split("\n  package:\n", 1)[1].split("\n  prepare-release-manifest:", 1)[0]
    assert re.findall(r"(?m)^    timeout-minutes: (\d+)$", package) == ["360"]
    assert package.count("timeout-minutes:") == 1
    assert "fail-fast: false" in package
    assert "macos-15-intel" in package and "aarch64-apple-darwin" in package
    build = package.index("Build CLI release binaries")
    replay = package.index("Rebuild deterministic platform archive and run clean-consumer smoke")
    assert build < replay


@pytest.mark.parametrize(
    "target",
    [
        "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin", "aarch64-apple-darwin", "x86_64-pc-windows-msvc",
    ],
)
def test_cli_release_limits_only_large_linux_builds(target):
    """Limit the two heavy Linux builds without affecting smaller tools or other hosts."""
    workflow = (ROOT / ".github/workflows/sorafs-cli-release.yml").read_text(encoding="utf-8")
    step = workflow.split("      - name: Build CLI release binaries\n", 1)[1].split("\n      - ", 1)[0]
    start = step.index("\n", step.index("cargo build --locked --release -p sorafs_car"))
    end = step.index('if [[ "$target" == aarch64-apple-darwin ]]', start)
    assert 'if [[ "$host_target" != "$target" ]]' in step[:start]
    assert 'cargo build --locked --release -p iroha_cli --bin iroha --target "$target"' in step[end:]
    assert "cargo build --locked --release -p irohad" in step[end:]
    assert step.count("CARGO_BUILD_JOBS") == 1
    result = subprocess.run(
        [
            "bash", "-euo", "pipefail", "-c",
            'free() { echo "free $*"; }\ndf() { echo "df $*"; }\n'
            + step[start:end]
            + "\nprintenv CARGO_BUILD_JOBS || echo unset",
        ],
        text=True,
        capture_output=True,
        env={"target": target},
        check=True,
    )
    expected = ["free -h", "df -h .", "1"] if target.endswith("-unknown-linux-gnu") else ["unset"]
    assert result.stdout.splitlines() == expected


@pytest.mark.parametrize(
    ("target", "sections", "status", "mode"),
    [
        ("aarch64-apple-darwin", "at-limit", 1, "rustc"),
        ("aarch64-apple-darwin", "below-limit", 0, "rustc"),
        ("aarch64-apple-darwin", "small", 0, "rustc"),
        ("aarch64-apple-darwin", "no-dwarf", 1, "rustc"),
        ("aarch64-apple-darwin", "no-compact", 1, "rustc"),
        ("aarch64-apple-darwin", "invalid", 1, "rustc"),
        ("aarch64-apple-darwin", "link-error", 42, "rustc"),
        ("aarch64-apple-darwin", "size-error", 42, "rustc"),
        ("x86_64-apple-darwin", "unused", 0, "rustc"),
        ("x86_64-unknown-linux-gnu", "unused", 0, "rustc"),
        ("aarch64-unknown-linux-gnu", "unused", 0, "rustc"),
        ("aarch64-unknown-linux-gnu", "link-error", 42, "rustc"),
        ("x86_64-pc-windows-msvc", "unused", 0, "build"),
    ],
)
def test_cli_release_scopes_linux_stripping_and_keeps_apple_unwind_tables(
    target, sections, status, mode
):
    """Exercise the actual binary build branch without invoking Cargo or an Apple toolchain."""
    workflow = (ROOT / ".github/workflows/sorafs-cli-release.yml").read_text(encoding="utf-8")
    step = workflow.split("      - name: Build CLI release binaries\n", 1)[1].split("\n      - ", 1)[0]
    start = step.index('if [[ "$target" == aarch64-apple-darwin ]]')
    block = step[start:step.index("mkdir -p artifacts/sorafs-cli", start)]
    stubs = r"""
        cargo() {
            [[ "$CARGO_BUILD_WARNINGS" == deny && -z "${RUSTFLAGS+x}" ]] || exit 90
            if [[ "$target" == *-unknown-linux-gnu || "$target" == *-apple-darwin ]]; then
                [[ "${CARGO_PROFILE_RELEASE_OPT_LEVEL-}" == z ]] || exit 96
            else
                [[ -z "${CARGO_PROFILE_RELEASE_OPT_LEVEL+x}" ]] || exit 97
            fi
            [[ -z "${CARGO_PROFILE_RELEASE_LTO+x}" ]] || exit 100
            echo "cargo $*"
            if [[ "$sections" == link-error ]]; then return 42; fi
        }
        stat() {
            if [[ "$target" == *-apple-darwin ]]; then
                [[ "$*" == "-f Apple CLI bytes %z target/$target/release/iroha" ]] || exit 94
                echo "Apple CLI bytes 12345"
            else
                [[ "$target" == *-unknown-linux-gnu ]] || exit 95
                [[ "$*" == "-c Linux CLI bytes %s -- target/$target/release/iroha" ]] || exit 95
                echo "Linux CLI bytes 12345"
            fi
        }
        xcrun() {
            [[ "$target" == aarch64-apple-darwin ]] || exit 91
            [[ "$*" == "size -m target/$target/release/iroha" ]] || exit 92
            if [[ "$sections" != no-compact ]]; then echo "Section __unwind_info: 128"; fi
            case "$sections" in
                at-limit) echo "Section __eh_frame: 16777216" ;;
                below-limit) echo "Section __eh_frame: 16777215" ;;
                small|no-compact) echo "Section __eh_frame: 512" ;;
                invalid) echo "Section __eh_frame: invalid" ;;
                size-error) echo "Section __eh_frame: 512"; return 42 ;;
                no-dwarf) ;;
                *) exit 93 ;;
            esac
        }
    """
    result = subprocess.run(
        [
            "bash", "-euo", "pipefail", "-c",
            stubs + block
            + '\n[[ -z "${CARGO_PROFILE_RELEASE_OPT_LEVEL+x}" ]] || exit 98'
            + '\n[[ -z "${CARGO_PROFILE_RELEASE_LTO+x}" ]] || exit 101',
        ],
        text=True,
        capture_output=True,
        env={
            "target": target,
            "sections": sections,
            "CARGO_BUILD_WARNINGS": "deny",
        },
        check=False,
    )
    assert result.returncode == status, result.stderr
    command = f"cargo {mode} --locked --release -p iroha_cli --bin iroha --target {target}"
    linux = target.endswith("-unknown-linux-gnu")
    assert ("Linux CLI bytes 12345" in result.stdout) == (linux and status == 0)
    apple = target.endswith("-apple-darwin")
    assert ("Apple CLI bytes 12345" in result.stdout) == (apple and sections != "link-error")
    if target == "aarch64-apple-darwin":
        command += ' --config target.aarch64-apple-darwin.rustflags=["-Cllvm-args=--emit-compact-unwind-non-canonical"]'
    if linux or apple:
        command += " -- -C strip=symbols"
    assert [row for row in result.stdout.splitlines() if row.startswith("cargo ")] == [command]
    if sections == "at-limit":
        assert "exceeds the 24-bit offset range" in result.stderr
    elif status == 1:
        assert "Missing CLI unwind data" in result.stderr


@pytest.mark.parametrize(
    "target",
    ["x86_64-apple-darwin", "aarch64-apple-darwin", "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"],
)
def test_cli_release_bounds_only_intel_signer_core_optimization(target):
    """Preserve the separate signer feature graph and target on every Unix runner."""
    workflow = (ROOT / ".github/workflows/sorafs-cli-release.yml").read_text(encoding="utf-8")
    step = workflow.split("      - name: Build CLI release binaries\n", 1)[1].split("\n      - ", 1)[0]
    start = step.index("else\n", step.index("WINDOWS-UNSUPPORTED.md")) + len("else\n")
    block = step[start:step.index("install -m 0555", start)]
    result = subprocess.run(
        ["bash", "-euo", "pipefail", "-c", 'cargo() { printf "%s\\n" "$@"; }\n' + block],
        text=True,
        capture_output=True,
        env={"target": target},
        check=True,
    )
    expected = [
        "build", "--locked", "--release", "-p", "irohad",
        "--features", "external-software-signer-bin",
        "--bin", "sorafs_external_software_signer", "--target", target,
    ]
    if target == "x86_64-apple-darwin":
        expected.extend(["--config", "profile.release.package.iroha_core.opt-level=1"])
    assert result.stdout.splitlines() == expected


def test_formal_lean_provisions_both_core_builds_before_cache_restore():
    """The MIR and conformance jobs each need capacity on their own hosted VM."""
    workflow = (ROOT / ".github/workflows/formal_lean.yml").read_text(encoding="utf-8")
    settings, jobs = workflow.split("\njobs:\n")
    assert '"ci/provision_hosted_build_swap.py"' in settings
    assert 'CARGO_BUILD_JOBS: "2"' in settings
    lean, conformance = jobs.split("\n  conformance:\n")
    for job, step in ((lean, "&reserve_core_capacity"), (conformance, "*reserve_core_capacity")):
        assert job.index("actions/checkout@") < job.index(step) < job.index("Swatinem/rust-cache@")
    reserve = lean.split("&reserve_core_capacity", 1)[1].split("\n      - ", 1)[0]
    assert "RUNNER_ENVIRONMENT: ${{ runner.environment }}" in reserve
    cleanup = reserve.index("sudo rm -rf --")
    assert reserve.index('test "$RUNNER_ENVIRONMENT" = github-hosted') < cleanup
    assert reserve.index('test "$RUNNER_OS" = Linux') < cleanup
    assert cleanup < reserve.index("python3 -I -S ci/provision_hosted_build_swap.py")


@pytest.mark.parametrize("workflow,job,core_steps", [
    ("sccp.yml", "rust-reference", 3), ("numeric_v1_sdk.yml", "rust-fixture-source", 1)])
def test_core_test_jobs_reserve_capacity_and_limit_core_builds(workflow, job, core_steps):
    """Without this, the hosted VM is lost while it compiles the Core tests."""
    source = (ROOT / ".github/workflows" / workflow).read_text(encoding="utf-8")
    body = re.split(r"(?m)^  [a-z-]+:$", source.split(f"\n  {job}:\n", 1)[1], maxsplit=1)[0]
    steps = re.split(r"(?m)^      - ", body)[1:]
    reserve = [i for i, step in enumerate(steps) if "ci/provision_hosted_build_swap.py" in step]
    assert len(reserve) == 1 and "actions/checkout@" in steps[0]
    assert reserve[0] < next(i for i, step in enumerate(steps) if "Swatinem/rust-cache@" in step)
    guard = steps[reserve[0]]
    assert guard.index('test "$RUNNER_ENVIRONMENT" = github-hosted') < guard.index("sudo rm -rf --")
    core = [step for step in steps if re.search(r"cargo test .*-p (iroha_core|irohad_lib)\b", " ".join(step.split()))]
    assert len(core) == core_steps
    assert all('CARGO_BUILD_JOBS: "2"' in step for step in core)


RUST_ITEM = re.compile(
    r'(?m)^( *)(?:#\[path = "(?P<path>[^"]+)"\]|(?P<test>#\[(?:\w+::)*test\b)'
    r'|include!\("(?P<include>[^"]+\.rs)"\)'
    r"|(?:pub(?:\([^)]*\))? )?mod (?P<mod>\w+)(?P<body>;| \{)"
    r"|(?:pub(?:\([^)]*\))? )?(?:const |async |unsafe )*fn (?P<fn>\w+))")


@functools.cache
def library_tests(crate: Path) -> frozenset[str]:
    """Return the paths Cargo gives the tests of a formatted library.

    Tests that a macro generates are not found.
    """
    manifest = tomllib.loads((crate / "Cargo.toml").read_text(encoding="utf-8"))
    root = crate / manifest.get("lib", {}).get("path", "src/lib.rs")
    tests = set()
    pending = [(root, (), root.parent)]
    while pending:
        file, outer, folder = pending.pop()
        inline: list[tuple[int, str]] = []
        location, is_test = None, False
        for item in RUST_ITEM.finditer(file.read_text(encoding="utf-8")):
            while inline and inline[-1][0] >= len(item[1]):
                inline.pop()
            names = [name for _, name in inline]
            if item["path"]:
                location = item["path"]
                continue
            if item["test"]:
                is_test = True
                continue
            if item["include"]:
                pending.append((file.parent / item["include"], (*outer, *names), folder))
            elif item["fn"] and is_test:
                tests.add("::".join((*outer, *names, item["fn"])))
            elif item["mod"] and item["body"] != ";":
                inline.append((len(item[1]), item["mod"]))
            elif item["mod"]:
                name, base = item["mod"], folder.joinpath(*names)
                if location:
                    child = (base if names else file.parent) / location
                    children = child.parent
                else:
                    child, children = base / f"{name}.rs", base / name
                    if not child.is_file():
                        child = children / "mod.rs"
                if child.is_file():
                    pending.append((child, (*outer, *names, name), children))
            location, is_test = None, False
    return frozenset(tests)


def unmatched_library_filters(workflow: str) -> list[str]:
    """List the filters of `cargo test --lib` commands that select no test."""
    folders = {"irohad_lib": "irohad", "iroha_cli_lib": "iroha_cli"}
    unmatched, checked = [], 0
    for line in workflow.splitlines():
        command = re.match(r"\s*cargo test --locked (?P<packages>(?:-p \S+ )+)--lib (?P<filters>.*?) 2>&1", line)
        if command is None or command["filters"].startswith("--test"):
            continue
        for package in command["packages"].replace("-p", "").split():
            tests = library_tests(ROOT / "crates" / folders.get(package, package))
            for name in command["filters"].split():
                if name.startswith("--"):
                    continue
                checked += 1
                # Cargo selects each test whose full path contains the filter.
                if not any(name in test for test in tests):
                    unmatched.append(f"{package}: {name}")
    assert checked
    return unmatched


def test_every_sccp_library_filter_selects_a_test():
    """Cargo reports success for a filter that selects nothing, so a rename loses tests."""
    workflow = (ROOT / ".github/workflows/sccp.yml").read_text(encoding="utf-8")
    assert unmatched_library_filters(workflow) == []
    # `asset_uid` exists, but not in a module named `world`.
    moved = workflow.replace(" state::asset_uid ", " world::asset_uid ")
    assert unmatched_library_filters(moved) == ["iroha_core: world::asset_uid"]


def test_library_test_paths_follow_module_files(tmp_path):
    for name, text in {
        "Cargo.toml": '[lib]\npath = "src/root.rs"\n',
        "src/root.rs": "mod state;\npub(crate) mod plain;\n",
        "src/state.rs": '#[path = "state/asset_uid.rs"]\n#[cfg(test)]\nmod renamed;\nmod inner {\n    mod leaf;\n}\n',
        "src/state/asset_uid.rs": "fn helper() {}\nmod tests {\n    #[test]\n    fn one() {}\n}\n#[tokio::test]\nasync fn two() {}\n",
        "src/state/inner/leaf.rs": '#[test]\nfn three() {}\ninclude!("more.rs");\n',
        "src/state/inner/more.rs": "#[test]\nfn four() {}\n",
        "src/plain/mod.rs": "#[cfg(test)]\nfn not_a_test() {}\n",
        "src/asset_uid.rs": "#[test]\nfn no_module_declares_this_file() {}\n",
    }.items():
        (tmp_path / name).parent.mkdir(parents=True, exist_ok=True)
        (tmp_path / name).write_text(text, encoding="utf-8")
    assert library_tests(tmp_path) == {
        "state::renamed::tests::one", "state::renamed::two",
        "state::inner::leaf::three", "state::inner::leaf::four"}


@pytest.fixture
def hosted(monkeypatch, tmp_path):
    monkeypatch.setattr(swap.sys, "platform", "linux")
    for key, value in {"GITHUB_ACTIONS": "true", "RUNNER_ENVIRONMENT": "github-hosted",
                       "RUNNER_OS": "Linux", "RUNNER_TEMP": str(tmp_path)}.items():
        monkeypatch.setenv(key, value)
    monkeypatch.setattr(swap.shutil, "disk_usage", lambda path: SimpleNamespace(
        free=swap.SWAP_BYTES + swap.BUILD_HEADROOM_BYTES))
    calls = []

    def run(arguments, *, check, stdout=None):
        assert check is True
        calls.append(arguments)
        if arguments[0] == "dd":
            assert stdout is not None
            # A sparse fixture verifies extent accounting; no host swap is enabled.
            stdout.truncate(swap.SWAP_BYTES)
        else:
            assert stdout is None
        return subprocess.CompletedProcess(arguments, 0)

    monkeypatch.setattr(swap.subprocess, "run", run)
    return tmp_path, calls, run


def test_adds_one_bounded_file_and_preserves_existing_swap(hosted):
    root, calls, _ = hosted
    existing = root / "existing-swap"
    existing.write_bytes(b"existing")
    path = swap.provision()
    assert swap.SWAP_BYTES == 16 * 1024**3
    assert swap.BUILD_HEADROOM_BYTES == 24 * 1024**3
    assert path == root / "iroha-ci-build-swap/swapfile"
    assert stat.S_IMODE(path.stat().st_mode) == 0o600
    assert stat.S_IMODE(path.parent.stat().st_mode) == 0o700
    assert path.stat().st_size == swap.SWAP_BYTES
    assert existing.read_bytes() == b"existing"
    assert calls == [
        ["dd", "if=/dev/zero", "bs=1M", "count=16384", "conv=fsync", "status=none"],
        ["sudo", "-n", "chown", "0:0", "--", str(path)],
        ["sudo", "-n", "mkswap", "--", str(path)],
        ["sudo", "-n", "swapon", "--", str(path)],
        ["swapon", "--show", "--bytes"],
    ]
    with pytest.raises(FileExistsError):
        swap.provision()
    assert len(calls) == 5


@pytest.mark.parametrize("key,value", [("GITHUB_ACTIONS", "false"),
    ("RUNNER_ENVIRONMENT", "self-hosted"), ("RUNNER_OS", "Windows")])
def test_refuses_other_runner_environments(hosted, monkeypatch, key, value):
    root, calls, _ = hosted
    monkeypatch.setenv(key, value)
    with pytest.raises(RuntimeError, match="GitHub-hosted Linux"):
        swap.provision()
    assert not calls and not list(root.iterdir())


def test_refuses_non_linux_host(hosted, monkeypatch):
    root, calls, _ = hosted
    monkeypatch.setattr(swap.sys, "platform", "darwin")
    with pytest.raises(RuntimeError, match="GitHub-hosted Linux"):
        swap.provision()
    assert not calls and not list(root.iterdir())


@pytest.mark.parametrize("value", ["", "relative", "/definitely-missing-iroha-swap-parent"])
def test_refuses_invalid_temporary_directory(hosted, monkeypatch, value):
    _, calls, _ = hosted
    monkeypatch.setenv("RUNNER_TEMP", value)
    with pytest.raises(RuntimeError, match="temporary directory"):
        swap.provision()
    assert not calls


def test_refuses_insufficient_disk_before_allocation(hosted, monkeypatch):
    root, calls, _ = hosted
    monkeypatch.setattr(swap.shutil, "disk_usage", lambda path: SimpleNamespace(
        free=swap.SWAP_BYTES + swap.BUILD_HEADROOM_BYTES - 1))
    with pytest.raises(RuntimeError, match="build headroom"):
        swap.provision()
    assert not calls and not list(root.iterdir())


def test_rechecks_headroom_before_formatting_and_activation(hosted, monkeypatch):
    _, calls, _ = hosted
    free = iter([swap.SWAP_BYTES + swap.BUILD_HEADROOM_BYTES,
                 swap.BUILD_HEADROOM_BYTES - 1])
    monkeypatch.setattr(swap.shutil, "disk_usage", lambda path: SimpleNamespace(free=next(free)))
    with pytest.raises(RuntimeError, match="left insufficient build headroom"):
        swap.provision()
    assert len(calls) == 1 and calls[0][0] == "dd"


@pytest.mark.parametrize("entry", ["file", "directory", "symlink"])
def test_refuses_existing_output_without_touching_it(hosted, entry):
    root, calls, _ = hosted
    output = root / "iroha-ci-build-swap"
    sentinel = root / "sentinel"
    sentinel.write_bytes(b"retained")
    if entry == "file":
        output.write_bytes(b"retained")
    elif entry == "directory":
        output.mkdir()
    else:
        output.symlink_to(sentinel)
    with pytest.raises(FileExistsError):
        swap.provision()
    assert not calls and sentinel.read_bytes() == b"retained"


@pytest.mark.parametrize("failed", ["dd", "chown", "mkswap", "swapon"])
def test_provisioning_failure_stops_before_later_effects(hosted, monkeypatch, failed):
    _, calls, run = hosted

    def fail(arguments, **kwargs):
        if arguments[0] == failed or (arguments[0] == "sudo" and arguments[2] == failed):
            raise subprocess.CalledProcessError(23, arguments)
        return run(arguments, **kwargs)

    monkeypatch.setattr(swap.subprocess, "run", fail)
    with pytest.raises(subprocess.CalledProcessError) as error:
        swap.provision()
    assert error.value.returncode == 23
    assert len(calls) == ["dd", "chown", "mkswap", "swapon"].index(failed)


def test_short_write_never_formats_or_activates(hosted, monkeypatch):
    _, calls, _ = hosted

    def short(arguments, *, stdout, check):
        calls.append(arguments)
        stdout.truncate(swap.SWAP_BYTES - 1)

    monkeypatch.setattr(swap.subprocess, "run", short)
    with pytest.raises(RuntimeError, match="unexpected extent"):
        swap.provision()
    assert len(calls) == 1 and calls[0][0] == "dd"


def test_core_test_step_forwards_script_and_exit_status(tmp_path, monkeypatch):
    """Every Cargo command in a multi-command Actions step must succeed."""
    import os

    docker = tmp_path / "docker"
    docker.write_text(
        "#!/bin/sh\n"
        'test "$1 $2 $3" = "exec --interactive iroha-core-tests" || exit 101\n'
        'shift 3\nexec "$@"\n'
    )
    docker.chmod(0o700)
    monkeypatch.setenv("PATH", str(tmp_path) + os.pathsep + os.environ["PATH"])
    script = tmp_path / "step with spaces.sh"
    script.write_text("echo first\nfalse | true\necho last\n")
    result = subprocess.run(
        ["bash", str(ROOT / "ci/run_core_test_step.sh"), str(script)],
        capture_output=True, text=True,
    )
    assert result.returncode == 1
    assert result.stdout == "first\n"
