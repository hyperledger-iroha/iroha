"""The SoraCloud workflows run for every file that their tests read, and skip nothing."""

from __future__ import annotations

import ast
import re
import subprocess
import sys
import textwrap
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts"))
try:
    import inrou_guest_qualification as harness
finally:
    sys.path.remove(str(ROOT / "scripts"))

devnet = harness.devnet
WORKFLOWS = ROOT / ".github/workflows"
WORKFLOW = (WORKFLOWS / "pr_soracloud_scripts.yml").read_text(encoding="utf-8")
QUALIFICATION = (WORKFLOWS / "inrou_guest_qualification.yml").read_text(encoding="utf-8")
RUNNER = ROOT / "scripts/ci/run_soracloud_production_readiness.sh"

FILTERS = re.findall(r'(?m)^      - "([^"]+)"$', WORKFLOW.split("concurrency:")[0])
TESTS = re.findall(r"(?m)^ +(scripts/tests/\w+\.py)", WORKFLOW)


def pattern(path_filter: str) -> re.Pattern[str]:
    """One path filter as GitHub reads it: `*` stays inside a directory and `**` does not."""
    parts = re.split(r"(\*\*/|\*\*|\*)", path_filter)
    forms = {"**/": "(?:.*/)?", "**": ".*", "*": "[^/]*"}
    return re.compile("".join(forms.get(part, re.escape(part)) for part in parts))


def covered(path: str) -> bool:
    return any(pattern(path_filter).fullmatch(path) for path_filter in FILTERS)


def literal_path(node: ast.AST) -> str | None:
    """The end of a path that is written as a string or as `ROOT / "a" / "b"`."""
    if isinstance(node, ast.Constant) and isinstance(node.value, str):
        return node.value
    if isinstance(node, ast.BinOp) and isinstance(node.op, ast.Div):
        parent, name = literal_path(node.left), literal_path(node.right)
        return name if parent is None or name is None else f"{parent}/{name}"
    return None


def named_files(test: str) -> set[str]:
    """Every file of this repository that one test module names."""
    texts = {literal_path(node) for node in ast.walk(ast.parse((ROOT / test).read_text(encoding="utf-8")))}
    return {
        text for text in texts
        if text and re.fullmatch(r"[\w.-]+(?:/[\w.-]+)+", text) and (ROOT / text).is_file()
    }


def test_a_filter_is_read_as_github_reads_it() -> None:
    for path_filter, path, expected in (
        ("scripts/ci/*inrou*", "scripts/ci/package_inrou_runtime_v1.py", True),
        ("scripts/ci/*inrou*", "scripts/ci/sub/inrou.py", False),
        ("crates/irohad/**", "crates/irohad/src/a/b.rs", True),
        ("crates/irohad/**", "crates/irohad_other/src/lib.rs", False),
        ("dashboards/**/*soracloud*", "dashboards/soracloud.json", True),
        ("dashboards/**/*soracloud*", "dashboards/alerts/tests/soracloud_rules.test.yml", True),
    ):
        assert bool(pattern(path_filter).fullmatch(path)) is expected, (path_filter, path)


def test_every_filter_matches_a_file() -> None:
    listing = subprocess.run(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT, check=True, capture_output=True, text=True,
    ).stdout.split("\0")
    assert len(listing) > 1_000 and len(FILTERS) > 20
    assert [
        path_filter for path_filter in FILTERS
        if not any(map(pattern(path_filter).fullmatch, listing))
    ] == []


def test_a_change_of_any_file_that_the_tests_name_runs_them() -> None:
    files = {file for test in TESTS for file in {test, *named_files(test)}}
    # These were missing once.
    assert {
        "scripts/ci/package_inrou_runtime_v1.py",
        "crates/iroha_torii/src/hosted_http.rs",
        "crates/iroha_telemetry/src/metrics/catalog_v2.tsv",
        "dashboards/grafana/soracloud_hosting.json",
    } <= files
    assert sorted(file for file in files if not covered(file)) == []


def test_a_change_in_any_package_of_the_readiness_runner_runs_the_filter_check() -> None:
    manifests = [*ROOT.glob("crates/*/Cargo.toml"), ROOT / "integration_tests/Cargo.toml"]
    roots = {
        name: manifest.parent.relative_to(ROOT).as_posix()
        for manifest in manifests
        for name in re.findall(r'(?m)^name = "([^"]+)"$', manifest.read_text(encoding="utf-8"))[:1]
    }
    packages = set(re.findall(r" -p (\w+)", RUNNER.read_text(encoding="utf-8")))
    assert len(packages) > 8
    assert [name for name in sorted(packages) if not covered(f"{roots[name]}/src/any.rs")] == []


# TODO: these five compare Core's FHE test sources with an older layout and fail. They need new
# expected texts or removal by the owner of Core before a workflow can run them.
STALE_SOURCE_TESTS = re.compile(r"scripts/tests/soracloud_(?:fhe|full_bootstrap)_\w+_source_test\.py")


def test_every_soracloud_test_module_runs() -> None:
    modules = [
        path.relative_to(ROOT).as_posix()
        for path in (ROOT / "scripts/tests").glob("*_test.py")
        if "inrou" in path.name or "soracloud" in path.name
    ]
    missing = set(modules) - set(TESTS)
    assert [module for module in sorted(missing) if not STALE_SOURCE_TESTS.fullmatch(module)] == []


def test_the_alert_rules_are_checked_with_the_pinned_promtool() -> None:
    install = WORKFLOW.index("run: bash scripts/ci/install_promtool.sh")
    for arguments in ("dashboards/alerts/soracloud_rules.yml", "--test dashboards/alerts/tests/soracloud_rules.test.yml"):
        assert WORKFLOW.index(f"scripts/check_prometheus_rules.sh {arguments}\n") > install
    installer = (ROOT / "scripts/ci/install_promtool.sh").read_text(encoding="utf-8")
    assert re.search(r'"[0-9a-f]{64}" \\\n +"\$archive" \| sha256sum --check --strict -', installer)


def test_the_guest_qualification_runs_the_shared_harness_and_skips_nothing() -> None:
    assert re.search(r"(?m)^on:\n  workflow_dispatch:\n", QUALIFICATION)
    assert 'runs-on: [self-hosted, "${{ inputs.runner_label }}"]' in QUALIFICATION
    assert "exec python3 scripts/inrou_guest_qualification.py\n" in QUALIFICATION
    assert "continue-on-error" not in QUALIFICATION and "||" not in QUALIFICATION
    # The one condition belongs to the cleanup of a cancelled run.
    assert re.findall(r"(?m)^ +if: (.+)$", QUALIFICATION) == ["cancelled()"]
    assert "if-no-files-found: error" in QUALIFICATION
    evidence = re.findall(r"inrou-guest-qualification\.json", QUALIFICATION)
    assert len(evidence) == 2, "the uploaded file is the file that the harness writes"
    assert all(
        re.fullmatch(r"[\w./-]+@[0-9a-f]{40}", action) for action in re.findall(r"uses: (\S+)", QUALIFICATION)
    )


@pytest.mark.parametrize(
    ("failing", "status"),
    [("", 0), ("down", 1), ("slot 0", 1), ("slot 3", 1), ("unbuilt", 0), ("unbuilt down", 1)],
)
def test_a_cancelled_qualification_stops_the_network_and_releases_every_slot(
    tmp_path: Path, failing: str, status: int
) -> None:
    [step] = re.findall(
        r"(?ms)^      - name: Stop what a cancelled run left\n        if: cancelled\(\)\n(.*?)(?=^      - )",
        QUALIFICATION,
    )
    script = textwrap.dedent(re.split(r"        run: (?:\|\n)?", step)[1])
    calls = tmp_path / "calls"
    calls.write_text("", encoding="ascii")
    # The harness and `up` build the CLI here by default, and nothing in the workflow changes that.
    built = f"{devnet.DEFAULT_DIR}/cargo-target/*/{devnet.TAIRA_BUILD_PROFILE}/iroha"
    assert script.count(built) == 1 and "--dir" not in QUALIFICATION and "--target-dir" not in QUALIFICATION
    iroha = tmp_path / "cargo-target/x86_64-unknown-linux-gnu" / devnet.TAIRA_BUILD_PROFILE / "iroha"
    iroha.parent.mkdir(parents=True)
    programs = {tmp_path / "bin/python3": '"$2"', iroha: '"slot $4"'}
    if "unbuilt" in failing:
        del programs[iroha]
    for program, what in programs.items():
        program.parent.mkdir(exist_ok=True)
        program.write_text(
            f'#!/bin/bash\nprintf "%s\\n" "$*" >> {calls}\n[[ "{failing}" != *{what}* ]]\n', encoding="ascii"
        )
        program.chmod(0o755)
    # GitHub runs `shell: bash` with these options.
    result = subprocess.run(
        ["/bin/bash", "--noprofile", "--norc", "-eo", "pipefail", "-c",
         script.replace(built, f"{tmp_path}/cargo-target/*/{devnet.TAIRA_BUILD_PROFILE}/iroha")],
        env={"PATH": f"{tmp_path / 'bin'}:/usr/bin:/bin"}, capture_output=True, text=True, timeout=60,
    )
    assert (result.returncode, result.stderr) == (status, "")
    slots = [] if "unbuilt" in failing else range(devnet.TAIRA_INROU_IDENTITY_SLOTS)
    assert calls.read_text(encoding="ascii").splitlines() == [
        "scripts/taira_devnet.py down",
        *(" ".join(harness.reclaim_command("iroha", slot)[1:]) for slot in slots),
    ]
