"""Focused execution tests for the Soracloud production-readiness runner."""

from __future__ import annotations

import contextlib
import os
import re
import select
import shlex
import signal
import subprocess
import sys
import time
from functools import cache
from pathlib import Path

import pytest


ROOT = Path(__file__).resolve().parents[2]
RUNNER = ROOT / "scripts/ci/run_soracloud_production_readiness.sh"
GATE = ROOT / "scripts/ci/run_soracloud_test_gate.py"
sys.path.insert(0, str(ROOT / "scripts"))
try:
    import inrou_guest_qualification as harness
finally:
    sys.path.remove(str(ROOT / "scripts"))

devnet = harness.devnet
# Ends a hung child. It is no performance limit: each run starts dozens of processes.
HANG_SECONDS = 600
NETWORK_ARGS = [
    "-p", "integration_tests", "--test", "core_api", "--",
    "iroha_cli::soracloud_status_uses_live_torii_control_plane",
]


def readiness_environment(tmp_path: Path) -> dict[str, str]:
    """Exercise the actual gate runner with local Cargo output and no network."""
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    # Keep login shell setup from replacing the fixture PATH.
    bash = fake_bin / "bash"
    bash.write_text('#!/bin/bash\nexec /bin/bash -c "$2"\n', encoding="utf-8")
    bash.chmod(0o755)
    scan = fake_bin / "rg"
    scan.write_text('#!/bin/bash\nexit "${SCAN_RESULT:-1}"\n', encoding="utf-8")
    scan.chmod(0o755)
    uname = fake_bin / "uname"
    uname.write_text('#!/bin/bash\nprintf "%s\\n" "${FIXTURE_OS:-Linux}"\n', encoding="utf-8")
    uname.chmod(0o755)
    promtool = fake_bin / "promtool"
    promtool.write_text(
        '#!/bin/bash\n[ "$1 $2" = "test rules" ] && [ -f "$3" ] && [ $# -eq 3 ]\n', encoding="utf-8"
    )
    promtool.chmod(0o755)
    cargo = fake_bin / "cargo"
    cargo.write_text(
        r'''#!/usr/bin/env python3
import json, os, sys
from pathlib import Path

args = sys.argv[1:]
assert "--locked" in args
target = Path(__file__).parent / "custom target"
if args[0] == "build":
    binary = args[args.index("--bin") + 1]
    package = {"sorafs-node": "sorafs_node", "iroha": "iroha_cli", "iroha3d": "irohad"}
    assert args[args.index("-p") + 1] == package[binary]
    assert "--message-format=json-render-diagnostics" in args
    helper = target / binary
    helper.parent.mkdir(exist_ok=True)
    helper.touch(mode=0o700)
    event = {"reason": "compiler-artifact", "target": {"kind": ["bin"], "name": binary},
             "executable": str(helper)}
    if os.environ.get("MISSING_HELPER") != binary:
        print(json.dumps(event))
    print(json.dumps({"reason": "build-finished", "success": True}))
    sys.exit()
assert args[0] == "test"
assert "RUST_TEST_NOCAPTURE" not in os.environ
if "integration_tests" in args:
    assert os.environ["IROHA_TEST_REQUIRE_NETWORK"] == "1"
    assert "--exact" in args and "--ignored" not in args
    assert args[-1].startswith("iroha_cli::soracloud_")
    if "RELEASE_CASE" in os.environ:
        assert os.environ["TEST_NETWORK_BIN_IROHAD"] == "/attested/iroha3d"
        assert os.environ["TEST_NETWORK_BIN_IROHA"] == "/attested/iroha"
        assert not target.exists()
    else:
        assert Path(os.environ["TEST_NETWORK_BIN_IROHAD"]) == target / "iroha3d"
        assert Path(os.environ["TEST_NETWORK_BIN_IROHA"]) == target / "iroha"
if "--ignored" in args and "iroha_cli_lib" in args:
    assert "--exact" in args and args[-1].startswith("soracloud::tests::")
    assert Path(os.environ["IROHA_TEST_REAL_SORAFS_NODE"]) == target / "sorafs-node"
if "CARGO_FIXTURE" in os.environ:
    print(os.environ["CARGO_FIXTURE"])
    sys.exit(int(os.environ.get("CARGO_STATUS", "0")))
names = args[args.index("never") + 1:]
names = [name for name in names if not name.startswith("-")]
for _ in range(args.count("-p") if "--lib" in args else args.count("--bin") + args.count("--test")):
    for name in names:
        print(f"test {name} ... ok")
    print(f"test result: ok. {len(names)} passed; 0 failed; 0 ignored; 0 measured; 1 filtered out")
''',
        encoding="utf-8",
    )
    cargo.chmod(0o755)
    # The runner uses the first python3 on PATH, which may be older than the scripts require.
    (fake_bin / "python3").symlink_to(sys.executable)
    return {
        **{k: v for k, v in os.environ.items()
           if not k.startswith("IROHA_RELEASE_")},
        "PATH": f"{fake_bin}{os.pathsep}{os.environ['PATH']}",
        "IROHA_TEST_REQUIRE_NETWORK": "0",
        "IROHA_TEST_REAL_SORAFS_NODE": "/unrelated/stale/binary",
        "TEST_NETWORK_BIN_IROHAD": "/unrelated/stale/iroha3d",
        "TEST_NETWORK_BIN_IROHA": "/unrelated/stale/iroha",
        "RUST_TEST_NOCAPTURE": "1",
    }


SHOW_CALL = 'printf "%s\\n" "$@"'
# A harness that needs longer than an ordinary step to stop its validators.
HANG_AND_CLEAN_UP = (
    "trap 'sleep 12; echo validators stopped; exit 130' INT TERM HUP; "
    "echo harness started; while :; do sleep 0.1; done"
)


def accept_every_gate(tmp_path: Path, harness: str = SHOW_CALL) -> None:
    """Accept each gate, so that only the runner and its supervision run, and show harness calls."""
    program = tmp_path / "bin" / "python3"
    program.unlink()
    program.write_text(
        "#!/bin/bash\n"
        'case "$1" in\n'
        f'  -) exec {sys.executable} "$@" ;;\n'
        "  *inrou_guest_qualification.py)\n"
        f"    {harness} ;;\n"
        "esac\n",
        encoding="utf-8",
    )
    program.chmod(0o755)


@pytest.mark.parametrize(
    ("output", "status", "expected"),
    [
        ("", 0, 1),
        ("test result: ok. 0 passed; 0 failed; 0 ignored;", 0, 1),
        ("test first ... ignored\ntest result: ok. 0 passed; 0 failed; 1 ignored;", 0, 1),
        ("test first ... ok\ntest result: ok. 1 passed; 0 failed;", 0, 1),
        ("test first_second ... ok\ntest result: ok. 2 passed; 0 failed;", 0, 1),
        ("test first_second ... ok\ntest result: ok. 1 passed; 0 failed;", 101, 101),
        ("test first_second ... ok\ntest result: ok. 1 passed; 0 failed;", 0, 0),
        ("test first_second - should panic ... ok\ntest result: ok. 1 passed; 0 failed;", 0, 0),
    ],
)
def test_gate_requires_execution_of_every_filter(
    tmp_path: Path, output: str, status: int, expected: int
) -> None:
    env = readiness_environment(tmp_path)
    env.update(CARGO_FIXTURE=output, CARGO_STATUS=str(status))
    result = subprocess.run(
        [sys.executable, str(GATE), "-p", "iroha_core", "--lib", "--", "first", "second"],
        env=env,
        capture_output=True,
        text=True,
        timeout=HANG_SECONDS,
    )
    assert result.returncode == expected, result.stderr
    if expected == 1:
        assert "SoraCloud test gate failed" in result.stderr


@pytest.mark.parametrize(
    "second",
    [
        "test result: ok. 0 passed; 0 failed; 1 ignored;",
        "test unrelated ... ok\ntest result: ok. 1 passed; 0 failed;",
    ],
)
def test_gate_requires_each_binary_to_execute_tests(tmp_path: Path, second: str) -> None:
    env = readiness_environment(tmp_path)
    env["CARGO_FIXTURE"] = f"test preseed ... ok\ntest result: ok. 1 passed; 0 failed;\n{second}"
    result = subprocess.run(
        [sys.executable, str(GATE), "-p", "sorafs_node", "--bin", "sorafs-node",
         "--test", "pin_workflows", "--", "preseed"],
        env=env,
        capture_output=True,
        text=True,
        timeout=HANG_SECONDS,
    )
    assert result.returncode == 1
    assert "SoraCloud test gate failed" in result.stderr


@pytest.mark.parametrize(
    ("program", "args"),
    [("sorafs-node", ["--preseed-interop"]), ("iroha3d", NETWORK_ARGS), ("iroha", NETWORK_ARGS)],
)
def test_gate_refuses_a_missing_build_artifact(tmp_path: Path, program: str, args: list[str]) -> None:
    env = readiness_environment(tmp_path)
    env["MISSING_HELPER"] = program
    result = subprocess.run(
        [sys.executable, str(GATE), *args],
        env=env,
        capture_output=True,
        text=True,
        timeout=HANG_SECONDS,
    )
    assert result.returncode == 1
    assert f"expected one {program} executable" in result.stderr


def test_network_gate_forbids_sandbox_success(tmp_path: Path) -> None:
    result = subprocess.run(
        [sys.executable, str(GATE), *NETWORK_ARGS],
        env=readiness_environment(tmp_path),
        capture_output=True,
        text=True,
        timeout=HANG_SECONDS,
    )
    assert result.returncode == 0, result.stderr


@pytest.mark.parametrize("anchor", ["SOURCE_MANIFEST", "PREBUILT_MANIFEST", "CARGO_LOCK"])
def test_network_gate_leaves_release_admission_to_the_network_resolver(
    tmp_path: Path, anchor: str
) -> None:
    env = readiness_environment(tmp_path)
    env[f"IROHA_RELEASE_{anchor}_SHA256"] = "a" * 64
    env.update(
        RELEASE_CASE="1",
        TEST_NETWORK_BIN_IROHAD="/attested/iroha3d",
        TEST_NETWORK_BIN_IROHA="/attested/iroha",
        CARGO_FIXTURE="release admission rejected the partial contract",
        CARGO_STATUS="101",
    )
    result = subprocess.run(
        [sys.executable, str(GATE), *NETWORK_ARGS],
        env=env, capture_output=True, text=True, timeout=HANG_SECONDS,
    )
    assert result.returncode == 101, result.stderr
    assert "release admission rejected" in result.stdout


def test_network_gate_rejects_a_different_test_with_a_similar_name(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    env["CARGO_FIXTURE"] = f"test {NETWORK_ARGS[-1]}_other ... ok\ntest result: ok. 1 passed; 0 failed;"
    result = subprocess.run(
        [sys.executable, str(GATE), *NETWORK_ARGS],
        env=env, capture_output=True, text=True, timeout=HANG_SECONDS,
    )
    assert result.returncode == 1
    assert "no passing test matched" in result.stderr


def test_config_fixture_gate_uses_the_consolidated_integration_target() -> None:
    source = RUNNER.read_text(encoding="utf-8")

    assert "--test iroha_config_integration -- fixtures::" in source
    assert "--test fixtures" not in source


# The systems that run this runner: `target_os` in Rust and the answer of `uname -s`.
HOSTS = {"linux": "Linux", "macos": "Darwin"}
RUST_ATTRIBUTE = r"#!?\[(?:[^\[\]]|\[[^\[\]]*\])*\]"
RUST_ITEM = re.compile(
    rf"(?m)^(?= *[#/pmiafs}}])(?P<attributes>(?: *(?:{RUST_ATTRIBUTE} *(?://.*)?|//.*)?\n)*)"
    r"^(?P<indent> *)(?:"
    r"(?:pub(?:\([a-z]+\))? )?mod (?P<module>[a-z0-9_]+)(?: (?P<inline>\{)|;)"
    r'|include!\(\s*"(?P<include>[^"]+)"\s*,?\s*\);'
    r"|(?:pub(?:\([a-z]+\))? )?(?:async )?fn (?P<function>[a-z0-9_]+)"
    r"|state_test! \{ [a-z_]+ (?P<state_test>[a-z0-9_]+)"
    r"|(?P<end>\})"
    r")"
)


def cfg_holds(predicate: str, host: str) -> bool | None:
    """Evaluate one cfg predicate for a host. None: it depends on something other than the host."""
    name, _, inner = predicate.strip().partition("(")
    if not inner:
        if system := re.fullmatch(r'target_os = "(\w+)"', name):
            return system[1] == host
        return {"unix": True, "windows": False, "test": True}.get(name)
    parts, depth, start = [], 0, 0
    inner = inner.removesuffix(")") + ","
    for index, character in enumerate(inner):
        depth += {"(": 1, ")": -1}.get(character, 0)
        if character == "," and depth == 0:
            if part := inner[start:index].strip():
                parts.append(cfg_holds(part, host))
            start = index + 1
    if name == "not":
        return None if parts[0] is None else not parts[0]
    decisive = {"any": True, "all": False}[name]
    if decisive in parts:
        return decisive
    return None if None in parts else not decisive


def cfg_hosts(attributes: str) -> frozenset[str]:
    """The hosts on which every cfg among these attributes can hold."""
    predicates = re.findall(r"#!?\[cfg\(([^\[\]]*)\)\]", attributes)
    return frozenset(
        host for host in HOSTS
        if all(cfg_holds(predicate, host) is not False for predicate in predicates)
    )


@cache
def crate_tests(package: str) -> dict[str, tuple[bool, frozenset[str]]]:
    """Path of every test in one package's sources, whether it is ignored, and its hosts.

    The sources are not compiled. A path holds the last segments of the name that libtest prints:
    the module of the file, its inline modules and the function. A cfg counts wherever it stands:
    on the test, on an enclosing module or on the declaration of the file.
    """
    manifests = [*ROOT.glob("crates/*/Cargo.toml"), ROOT / "integration_tests/Cargo.toml"]
    [root] = [
        manifest.parent for manifest in manifests
        if re.search(rf'(?m)^name = "{re.escape(package)}"$', manifest.read_text(encoding="utf-8"))
    ]
    root = root.resolve()
    names: dict[Path, str] = {}
    declared: dict[Path, list[tuple[Path, frozenset[str]]]] = {}
    found = []
    for source in sorted(root.rglob("*.rs")):
        text = source.read_text(encoding="utf-8")
        whole_file = cfg_hosts("".join(re.findall(r"(?m)^#!\[cfg\([^\[\]]*\)\]", text)))
        # Indentation, name and hosts of the inline modules around an item.
        inline: list[tuple[str, str, frozenset[str]]] = []
        for item in RUST_ITEM.finditer(text):
            if item["end"]:
                if inline and inline[-1][0] == item["indent"]:
                    inline.pop()
                continue
            attributes = re.sub(r"(?m)(?:^| )//.*$", "", item["attributes"])
            test = item["state_test"] or (
                item["function"] if re.search(r"#\[(?:tokio::)?test\b", attributes) else None
            )
            if item["function"] and not test:
                continue
            hosts = whole_file.intersection(cfg_hosts(attributes), *(outer[2] for outer in inline))
            if item["inline"]:
                inline.append((item["indent"], item["module"], hosts))
            elif test:
                within = "".join(f"::{name}" for _, name, _ in inline)
                found.append((source, f"{within}::{test}", "#[ignore" in attributes, hosts))
            else:
                path = re.search(r'#\[path = "([^"]+)"\]', attributes)
                if path:
                    names[(source.parent / path[1]).resolve()] = item["module"]
                if path or item["include"]:
                    files = [source.parent / (path[1] if path else item["include"])]
                else:
                    owner = source.stem in {"mod", "lib", "main"}
                    base = source.parent if owner else source.with_suffix("")
                    base = base.joinpath(*(name for _, name, _ in inline))
                    files = [base / f"{item['module']}.rs", base / item["module"] / "mod.rs"]
                for file in files:
                    declared.setdefault(file.resolve(), []).append((source, hosts))

    @cache
    def file_hosts(source: Path) -> frozenset[str]:
        if source not in declared:
            return frozenset(HOSTS)
        return frozenset().union(*(hosts & file_hosts(by) for by, hosts in declared[source]))

    tests = {}
    for source, name, ignored, hosts in found:
        relative = source.relative_to(root).with_suffix("").parts
        modules = "::".join(part for part in relative if part not in {"src", "mod", "lib", "main"})
        tests[names.get(source, modules) + name] = (ignored, hosts & file_hosts(source))
    return tests


@pytest.mark.parametrize(
    ("attributes", "hosts"),
    [
        ("#[test]\n", {"linux", "macos"}),
        ('#[cfg(target_os = "linux")]\n#[test]\n', {"linux"}),
        ('#[cfg(not(target_os = "linux"))]\n', {"macos"}),
        ('#[cfg(all(\n    unix,\n    any(target_os = "linux", test),\n))]\n', {"linux", "macos"}),
        ('#[cfg(any(target_os = "macos", windows))]\n', {"macos"}),
        # A feature does not tell on which host a test compiles.
        ('#[cfg(feature = "app_api")]\n#[cfg(not(feature = "x"))]\n', {"linux", "macos"}),
        ('#[cfg(all(feature = "x", target_os = "linux"))]\n', {"linux"}),
        ('#[cfg_attr(target_os = "linux", allow(dead_code))]\n', {"linux", "macos"}),
    ],
)
def test_a_cfg_is_read_as_the_compiler_reads_it(attributes: str, hosts: set[str]) -> None:
    assert cfg_hosts(attributes) == hosts


def test_the_scan_finds_the_host_of_a_test_wherever_the_cfg_stands(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    sources = {
        "Cargo.toml": '[package]\nname = "scanned"\n',
        "src/lib.rs": (
            '#[cfg(target_os = "linux")]\nmod worker;\n'
            '#[cfg(test)]\n#[path = "other/tests.rs"]\nmod tests;\n'
        ),
        "src/worker.rs": "mod inner;\n#[test]\nfn starts() {}\n",
        "src/worker/inner.rs": "#[tokio::test]\nasync fn stops() {}\n",
        "src/other/tests.rs": 'include!("part.rs");\n#[test]\n#[ignore]\nfn slow() {}\n',
        "src/other/part.rs": (
            '#[cfg(not(target_os = "linux"))]\n// Why.\n#[test]\nfn elsewhere() {}\n'
            '#[cfg(target_os = "linux")]\nmod only {\n    #[test]\n    fn there() {}\n}\n'
            '#[cfg(target_os = "linux")]\nfn helper() {}\n#[test]\nfn everywhere() {}\n'
        ),
    }
    for name, text in sources.items():
        path = tmp_path / "crates/scanned" / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")
    (tmp_path / "integration_tests").mkdir()
    (tmp_path / "integration_tests/Cargo.toml").write_text('name = "other"\n', encoding="utf-8")
    monkeypatch.setitem(globals(), "ROOT", tmp_path)
    everywhere = frozenset(HOSTS)
    assert crate_tests("scanned") == {
        "worker::starts": (False, frozenset({"linux"})),
        "worker::inner::stops": (False, frozenset({"linux"})),
        "tests::slow": (True, everywhere),
        "other::part::elsewhere": (False, frozenset({"macos"})),
        "other::part::only::there": (False, frozenset({"linux"})),
        "other::part::everywhere": (False, everywhere),
    }


def test_every_filter_keeps_a_test_on_every_host_that_runs_its_step(tmp_path: Path) -> None:
    """Cargo fails a gate without a passing test, but only on the host that runs it.

    So compare the filters of each step with the Rust sources, for each host. The runner itself
    says which steps run there.
    """
    env = readiness_environment(tmp_path)
    accept_every_gate(tmp_path)
    gates, missing = set(), []
    for host, system in HOSTS.items():
        env["FIXTURE_OS"] = system
        for _, log in full_report(tmp_path, env).values():
            gate = re.match(r"\+ python3 scripts/ci/run_soracloud_test_gate\.py (.*)", log)
            if not gate:
                continue
            gates.add(gate[1])
            arguments = shlex.split(gate[1])
            if arguments == ["--preseed-interop"]:
                continue
            split = arguments.index("--")
            packages = [name for flag, name in zip(arguments, arguments[1:split]) if flag == "-p"]
            missing += [
                f"{host}: {package}: {name}"
                for package in packages
                for name in arguments[split + 1 :]
                if not any(
                    name in test and host in hosts and not ignored
                    for test, (ignored, hosts) in crate_tests(package).items()
                )
            ]
    assert len(gates) == RUNNER.read_text(encoding="utf-8").count("run_soracloud_test_gate.py") > 15
    assert not missing
    gate = GATE.read_text(encoding="utf-8")
    interop = re.search(r'(?m)^INTEROP = "([a-z0-9_:]+)"$', gate)[1]
    assert any(
        interop.rsplit("::", 1)[1] in test and ignored and hosts == frozenset(HOSTS)
        for test, (ignored, hosts) in crate_tests("iroha_cli_lib").items()
    )


def test_retired_allow_open_blockers_flag_is_rejected() -> None:
    result = subprocess.run(
        ["/bin/bash", str(RUNNER), "--allow-open-blockers"],
        cwd=ROOT,
        check=False,
        capture_output=True,
        text=True,
        timeout=HANG_SECONDS,
    )

    assert result.returncode == 2
    assert "ERROR: unknown option: --allow-open-blockers" in result.stderr
    assert "--allow-open-blockers" not in result.stderr.removeprefix(
        "ERROR: unknown option: --allow-open-blockers\n"
    )
    assert "ALLOW_OPEN_BLOCKERS" not in RUNNER.read_text(encoding="utf-8")


def test_focused_success_reports_only_the_local_profile(tmp_path: Path) -> None:
    out_dir = tmp_path / "report"
    (out_dir / "logs").mkdir(parents=True)
    retained = out_dir / "logs" / "operator.log"
    retained.write_text("retain", encoding="utf-8")
    env = readiness_environment(tmp_path)
    result = subprocess.run(
        [
            "/bin/bash",
            str(RUNNER),
            "--profile",
            "focused",
            "--out",
            "report",
            "--isolate-cargo-target",
            "--step-timeout-seconds",
            "0",
        ],
        cwd=tmp_path,
        env=env,
        check=False,
        capture_output=True,
        text=True,
        timeout=HANG_SECONDS,
    )

    assert result.returncode == 0, result.stderr
    assert retained.read_text(encoding="utf-8") == "retain"
    assert (out_dir / "cargo-target").is_dir()
    rows = (out_dir / "soracloud_production_readiness.tsv").read_text().splitlines()
    assert len(rows) > 10
    assert all(Path(row.split("\t")[-1]).is_file() for row in rows[1:])
    report = (out_dir / "soracloud_production_readiness.md").read_text(
        encoding="utf-8"
    )
    assert (
        "## Summary\n\n"
        "Local Soracloud/Inrou readiness profile `focused` passed.\n\n"
        "Real guests on a Linux/KVM host and a public Taira cutover need their own "
        "evidence; this profile does not execute or satisfy them."
    ) in report
    assert "All required Soracloud production readiness gates passed" not in report
    assert "Skipped Steps" not in report
    for gate in (
        "service grants, quota and restoration",
        "ordered writes and exact revision ingress",
        "CLI and SoraFS preseed interoperability",
        "rolling publication and readiness",
        "worker custody, lease disks and terminal usage",
    ):
        assert gate in report


def test_the_summary_names_every_skipped_step(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    accept_every_gate(tmp_path)
    env["FIXTURE_OS"] = "Darwin"
    result = subprocess.run(
        ["/bin/bash", str(RUNNER), "--out", "report", "--step-timeout-seconds", "0"],
        cwd=tmp_path, env=env, capture_output=True, text=True, timeout=HANG_SECONDS,
    )
    assert result.returncode == 0, result.stderr
    summary = (tmp_path / "report/soracloud_production_readiness.md").read_text().split("## Summary\n")[1]
    assert "readiness profile `focused` passed" in summary
    rows = (tmp_path / "report/soracloud_production_readiness.tsv").read_text().splitlines()
    skipped = [row.split("\t")[0] for row in rows if row.split("\t")[1] == "skipped"]
    assert skipped == ["Linux worker launch and network isolation"]
    assert summary.split("### Skipped Steps\n\n")[1].split("\n\n")[0].splitlines() == [
        f"- {step}: These component tests compile only on Linux." for step in skipped
    ]


@pytest.mark.parametrize("scan_result", ["0", "2", "127"])
def test_runtime_scan_rejects_matches_and_scan_errors(tmp_path: Path, scan_result: str) -> None:
    env = readiness_environment(tmp_path)
    accept_every_gate(tmp_path)
    env["SCAN_RESULT"] = scan_result
    result = subprocess.run(
        ["/bin/bash", str(RUNNER), "--out", "report", "--step-timeout-seconds", "0"],
        cwd=tmp_path, env=env, capture_output=True, text=True, timeout=HANG_SECONDS,
    )
    assert result.returncode == 1
    rows = (tmp_path / "report/soracloud_production_readiness.tsv").read_text()
    assert "runtime implementation hard cut\tfail(" in rows


def test_blocked_gate_always_exits_nonzero(tmp_path: Path) -> None:
    out_dir = tmp_path / "report"
    env = readiness_environment(tmp_path)
    accept_every_gate(tmp_path)
    result = subprocess.run(
        [
            "/bin/bash",
            str(RUNNER),
            "--profile",
            "full",
            "--out",
            str(out_dir),
            "--step-timeout-seconds",
            "0",
            "--skip-guest-qualification",
            "--skip-integration",
        ],
        cwd=ROOT,
        env=env,
        check=False,
        capture_output=True,
        text=True,
        timeout=HANG_SECONDS,
    )

    assert result.returncode == 1
    report = (out_dir / "soracloud_production_readiness.md").read_text(
        encoding="utf-8"
    )
    assert "production readiness is blocked by missing required gates" in report
    assert "### Open Blockers" in report
    assert "Allow open blockers" not in report


def full_report(tmp_path: Path, env: dict[str, str], *options: str) -> dict[str, tuple[str, str]]:
    """Run the full profile and return each step's status and log."""
    result = subprocess.run(
        ["/bin/bash", str(RUNNER), "--profile", "full", "--out", "report",
         "--step-timeout-seconds", "0", *options],
        cwd=tmp_path, env=env, capture_output=True, text=True, timeout=HANG_SECONDS,
    )
    assert result.returncode == 1
    rows = (tmp_path / "report/soracloud_production_readiness.tsv").read_text().splitlines()[1:]
    columns = [row.split("\t") for row in rows]
    return {row[0]: (row[1], Path(row[3]).read_text()) for row in columns}


GUEST_STEP = "stock-daemon guest qualification"


def test_full_runner_starts_the_shared_guest_harness(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    steps = full_report(
        tmp_path, env, "--guest-assets-dir", "guest's images",
        "--prometheus-url", "http://127.0.0.1:1/it's", "--prometheus-job", "the job",
    )
    status, log = steps[GUEST_STEP]
    # The real harness refuses this host, so a fixture can never pass the guest step.
    assert status == "fail(1)"
    assert "Inrou guest qualification failed: Taira Inrou V1 qualification" in log
    assert not (tmp_path / "report/inrou-guest-qualification.json").exists()
    assert sum(name.startswith("multi-peer ") and row[0] == "pass" for name, row in steps.items()) == 4
    assert steps["Linux worker launch and network isolation"][0] == "pass"
    assert steps["SoraCloud alert rules"][0] == "pass"
    # The real check asks the named server, which does not exist here.
    status, log = steps["deployment is observed"]
    assert status == "fail(1)"
    assert "cannot reach Prometheus at http://127.0.0.1:1/it's" in log


def test_guest_harness_receives_prepared_or_fresh_images(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    accept_every_gate(tmp_path)
    script = "scripts/inrou_guest_qualification.py"
    evidence = ["--evidence", str(tmp_path / "report/inrou-guest-qualification.json")]
    prepared = full_report(tmp_path, env, "--guest-assets-dir", "guest's images", "--skip-integration")
    assert prepared[GUEST_STEP][1].splitlines()[-5:] == [
        script, "--guest-assets-dir", str(tmp_path / "guest's images"), *evidence,
    ]
    fresh = full_report(tmp_path, env, "--skip-integration")
    assert fresh[GUEST_STEP][1].splitlines()[-6:] == [
        script, "--prepare-guest-assets", "--guest-assets-dir",
        str(tmp_path / "report/guest-assets"), *evidence,
    ]


@pytest.mark.parametrize("stopped", [False, True])
def test_a_stopped_step_leaves_no_process_that_ignores_the_signal(tmp_path: Path, stopped: bool) -> None:
    source = RUNNER.read_text(encoding="utf-8")
    start = source.index("supervise_step() {")
    function = source[start:source.index("\nPY\n}\n", start) + len("\nPY\n}\n")]
    alive = tmp_path / "alive"
    os.mkfifo(alive)
    # The step's shell ends at SIGTERM. Its child ignores SIGTERM and holds the FIFO open.
    step = f"(trap '' TERM; exec 3>{shlex.quote(str(alive))}; echo started >&3; exec sleep 60) & wait"
    settings = {"ROOT_DIR": str(tmp_path), "STEP_CLEANUP_SECONDS": "2",
                "STEP_TIMEOUT_SECONDS": "0" if stopped else "5"}
    reader = os.open(alive, os.O_RDONLY | os.O_NONBLOCK)
    try:
        # A surviving child would keep a captured pipe open, so write the output to a file.
        with (tmp_path / "step.log").open("w+", encoding="utf-8") as log:
            supervisor = subprocess.Popen(
                ["/bin/bash", "-c", function + 'supervise_step "$1"', "step", step],
                env=os.environ | settings, stdout=log, stderr=log,
            )
            try:
                # Before the child opens the FIFO, a read reports end of file.
                deadline = time.monotonic() + HANG_SECONDS
                started = b""
                while started != b"started\n" and time.monotonic() < deadline:
                    with contextlib.suppress(BlockingIOError):
                        started += os.read(reader, 64)
                    time.sleep(0.05)
                assert started == b"started\n"
                if stopped:
                    supervisor.terminate()
                status = supervisor.wait(timeout=HANG_SECONDS)
            finally:
                supervisor.kill()
                supervisor.wait()
            log.seek(0)
            output = log.read()
        assert status == (143 if stopped else 124), output
        assert ("was stopped by SIGTERM" if stopped else "timed out after 5s") in output
        # End of file: no process of the step holds the FIFO any more.
        ready, _, _ = select.select([reader], [], [], 5)
        assert ready and os.read(reader, 1) == b"", "a process of the step still runs"
    finally:
        os.close(reader)


def test_the_guest_harness_may_stop_its_validators_after_the_time_limit(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    accept_every_gate(tmp_path, HANG_AND_CLEAN_UP)
    steps = full_report(tmp_path, env, "--skip-integration", "--step-timeout-seconds", "3")
    status, log = steps[GUEST_STEP]
    assert status == "fail(124)"
    assert "validators stopped" in log


def test_the_guest_step_waits_for_the_longest_teardown_of_the_harness() -> None:
    # The signal can arrive while a start script runs, which is not interrupted. Then the harness
    # stops four validators, lists what is left, releases four owner slots and lists again.
    longest = (
        devnet.START_TIMEOUT_SECONDS
        + devnet.PEER_COUNT * devnet.STOP_PEER_TIMEOUT_SECONDS
        + devnet.TAIRA_INROU_IDENTITY_SLOTS * harness.RECLAIM_SECONDS
        + 2 * harness.LISTING_SECONDS
    )
    source = RUNNER.read_text(encoding="utf-8")
    gate = source[source.index("run_guest_gate() {") : source.index("run_integration_load_gates() {")]
    allowed = int(re.search(r"(?m)^  STEP_CLEANUP_SECONDS=(\d+)\n  run_step ", gate)[1])
    # The rest is for reading logs and removing files.
    assert longest + 60 <= allowed


@pytest.mark.parametrize(
    ("number", "whole_group", "status"),
    [
        # Ctrl-C reaches every process of the terminal's foreground group.
        (signal.SIGINT, True, 130),
        (signal.SIGTERM, False, 143),
        (signal.SIGHUP, False, 129),
    ],
)
def test_a_stopped_runner_waits_until_the_guest_harness_has_cleaned_up(
    tmp_path: Path, number: signal.Signals, whole_group: bool, status: int
) -> None:
    env = readiness_environment(tmp_path)
    accept_every_gate(tmp_path, HANG_AND_CLEAN_UP)
    runner = subprocess.Popen(
        ["/bin/bash", str(RUNNER), "--profile", "full", "--out", "report"],
        cwd=tmp_path, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        start_new_session=True,
        # A shell cannot trap a signal that it inherits as ignored, which a background job does.
        preexec_fn=lambda: signal.signal(signal.SIGINT, signal.SIG_DFL),
    )
    log = None
    deadline = time.monotonic() + HANG_SECONDS
    try:
        while log is None or "harness started" not in log.read_text(encoding="utf-8"):
            assert time.monotonic() < deadline and runner.poll() is None
            time.sleep(0.1)
            log = next((tmp_path / "report/logs").glob("*-stock-daemon-guest-*.log"), None)
        stop = os.killpg if whole_group else os.kill
        stop(runner.pid, number)
        time.sleep(1)
        assert runner.poll() is None, "the harness is still cleaning up"
        # Further signals cut neither the cleanup nor the report short.
        while runner.poll() is None and time.monotonic() < deadline:
            with contextlib.suppress(ProcessLookupError, PermissionError):
                stop(runner.pid, number)
            time.sleep(0.05)
        assert runner.poll() == status
    finally:
        if runner.poll() is None:
            runner.kill()
            runner.wait()
    assert "validators stopped" in log.read_text(encoding="utf-8")
    rows = (tmp_path / "report/soracloud_production_readiness.tsv").read_text().splitlines()
    assert rows[-1].startswith(f"{GUEST_STEP}\tinterrupted({status})\t")
    report = (tmp_path / "report/soracloud_production_readiness.md").read_text()
    assert "was stopped before profile `full` was complete" in report


def test_full_runner_blocks_unsupported_host_before_guest_preparation(tmp_path: Path) -> None:
    env = readiness_environment(tmp_path)
    accept_every_gate(tmp_path)
    env["FIXTURE_OS"] = "Darwin"
    steps = full_report(tmp_path, env, "--skip-integration")
    assert steps["Linux worker launch and network isolation"][0] == "skipped"
    assert steps[GUEST_STEP][0] == "blocked"
    assert not (tmp_path / "report/guest-assets").exists()
    report = (tmp_path / "report/soracloud_production_readiness.md").read_text()
    assert "Real guests need a root Linux/KVM x86_64 host" in report
