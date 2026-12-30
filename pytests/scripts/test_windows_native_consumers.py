"""Windows consumer selection, native host checks and serial libtest accounting."""

from pathlib import Path
import re
import subprocess
import sys
import tomllib
from types import SimpleNamespace

import pytest

from scripts import windows_native_consumers as runner


def test_native_job_budget_is_scoped_to_intel_macos():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    native = workflow.split("\n  native:", 1)[1].split("\n  workflow-storage:", 1)[0]
    assert "timeout-minutes: ${{ matrix.target == 'x86_64-apple-darwin' && 240 || 120 }}" in native
    assert "Exercise retained Python source delivery" in native


def test_windows_packaging_checks_real_release_inputs():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    step = workflow.split("name: Exercise native CLI packaging", 1)[1].split("      - name:", 1)[0]
    assert "if: runner.os == 'Windows'" in step
    for check in ("check_sorafs_release_automation", "check_sorafs_release_version_map"):
        assert f"python scripts/{check}.py\n" in step
    for suite in ("check_sorafs_release_version_map", "sorafs_evidence_json", "release_artifact_windows"):
        assert f"scripts/tests/{suite}_test.py" in step


def test_manual_workflow_runs_every_consumer_group():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    checkout = workflow.split("env: &native-checkout", 1)[1].split("with:", 1)[0]
    assert 'GIT_CONFIG_COUNT: "3"' in checkout
    for index, key in enumerate(("core.symlinks", "core.longpaths"), start=1):
        assert f"GIT_CONFIG_KEY_{index}: {key}" in checkout
        assert f'GIT_CONFIG_VALUE_{index}: "true"' in checkout
    job = workflow.split("\n  windows-consumer-runtime:", 1)[1]
    assert "env: *native-checkout" in job
    groups = re.findall(r"^ +group: \[([^\n]+)\]$", job, re.M)
    assert len(groups) == 1
    assert [name.strip() for name in groups[0].split(",")] == list(runner.GROUPS)
    assert "python scripts/windows_native_consumers.py --group ${{ matrix.group }}" in job
    assert "matrix.group == 'network'" in job and "run: *prepare-local-data" in job


def test_windows_packaging_tracks_the_candidate_and_its_imports():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    paths = workflow.split("\n  pull_request:\n    paths:\n", 1)[1].split("\n  workflow_dispatch:", 1)[0]
    for module in (
        "package_sorafs_cli_candidate",
        "check_sorafs_release_version_map",
        "sorafs_path_identity",
        "sorafs_evidence_sensitivity",
        "workspace_source_keeper_windows",
        "tests/package_sorafs_cli_candidate_test",
    ):
        assert paths.splitlines().count(f'      - "scripts/{module}.py"') == 1
    native = workflow.split("\n  native:", 1)[1].split("\n  workflow-storage:", 1)[0]
    assert "scripts/tests/package_sorafs_cli_candidate_test.py" in native


def test_every_native_job_checks_link_creation_and_the_git_entry_before_building():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    assert f'- "{runner.SWIFT_LINK}"' in workflow.split("  workflow_dispatch:", 1)[0]
    assert "check_link_creation()" in workflow
    assert "check_checkout_link(Path.cwd())" in workflow
    for name in ("native", "workflow-storage", "windows-consumer-check", "windows-consumer-runtime"):
        job = workflow.split(f"\n  {name}:\n", 1)[1]
        job = re.split(r"^  \S+:$", job, flags=re.M)[0]
        host = "run: &native-host-check" if name == "native" else "run: *native-host-check"
        assert job.index("actions/checkout@") < job.index("HOST_LOG_DIR:") < job.index(host)
        assert job.index(host) < job.index("cargo " if name != "windows-consumer-runtime"
                                           else "python scripts/windows_native_consumers.py")


def test_check_host_uses_actual_native_links_and_never_starts_cargo_tests(tmp_path, monkeypatch, capsys):
    monkeypatch.setattr(runner, "sys", SimpleNamespace(platform="win32", stderr=sys.stderr))
    monkeypatch.setattr(runner, "ROOT", tmp_path)
    monkeypatch.delenv("CARGO_BUILD_TARGET", raising=False)
    monkeypatch.setattr(runner.tempfile, "tempdir", str(tmp_path))
    observed = []
    monkeypatch.setattr(runner, "check_checkout_link", observed.append)

    def version(command, **kwargs):
        assert command in (["rustc", "-vV"], ["cargo", "-vV"])
        return f"host: {runner.HOST}\n"

    monkeypatch.setattr(runner.subprocess, "check_output", version)
    monkeypatch.setattr(runner.subprocess, "run", lambda *args, **kwargs: pytest.fail("unexpected build"))
    assert runner.main(["--check-host", "--log-dir", str(tmp_path)]) == 0
    assert observed == [tmp_path]
    assert "tracked Swift link verified" in capsys.readouterr().out
    assert not list(tmp_path.glob("iroha-link-check-*"))


@pytest.mark.parametrize("directory", [False, True])
def test_missing_privilege_identifies_the_denied_kind_before_any_build(tmp_path, monkeypatch, directory):
    original = Path.symlink_to

    def deny(link, target, target_is_directory=False):
        if target_is_directory == directory:
            error = OSError("test privilege refusal")
            error.winerror = 1314
            raise error
        original(link, target, target_is_directory=target_is_directory)

    monkeypatch.setattr(Path, "symlink_to", deny)
    monkeypatch.setattr(runner.tempfile, "tempdir", str(tmp_path))
    kind = "directory" if directory else "file"
    with pytest.raises(ValueError, match=rf"{kind} symlink.*1314.*Developer Mode"):
        runner.check_link_creation()
    assert not list(tmp_path.iterdir())


def test_link_probe_does_not_relabel_other_io_failures(monkeypatch):
    def deny(*args, **kwargs):
        raise OSError("read-only volume")

    monkeypatch.setattr(Path, "symlink_to", deny)
    with pytest.raises(OSError, match="read-only volume"):
        runner.check_link_creation()


@pytest.mark.parametrize("object_format", ["sha1", "sha256"])
def test_checkout_requires_the_exact_tracked_link_and_target_blob(tmp_path, object_format, monkeypatch):
    def git(*args, content=None):
        return subprocess.check_output(
            ["git", "-c", "core.symlinks=true", *args], cwd=tmp_path, input=content
        )

    git("init", "--quiet", f"--object-format={object_format}")
    link = tmp_path / runner.SWIFT_LINK
    target = runner.SWIFT_TARGET.encode("ascii")
    oid = git("hash-object", "-w", "--stdin", content=target).strip().decode("ascii")
    git("update-index", "--add", "--cacheinfo", "120000", oid, runner.SWIFT_LINK)
    git("checkout-index", "--", runner.SWIFT_LINK)
    assert link.is_symlink() and not link.exists()
    check_output = subprocess.check_output

    def index_only(command, **kwargs):
        assert "ls-files" in command
        return check_output(command, **kwargs)

    with monkeypatch.context() as patch:
        patch.setattr(runner.subprocess, "check_output", index_only)
        runner.check_checkout_link(tmp_path)
    git("update-index", "--force-remove", "--", runner.SWIFT_LINK)
    with pytest.raises(ValueError, match="stage-zero"):
        runner.check_checkout_link(tmp_path)
    git("update-index", "--add", "--cacheinfo", "100644", oid, runner.SWIFT_LINK)
    with pytest.raises(ValueError, match="stage-zero"):
        runner.check_checkout_link(tmp_path)
    other = git("hash-object", "-w", "--stdin", content=target + b"\n").strip().decode("ascii")
    git("update-index", "--cacheinfo", "120000", other, runner.SWIFT_LINK)
    with pytest.raises(ValueError, match="Git target"):
        runner.check_checkout_link(tmp_path)
    git("update-index", "--cacheinfo", "120000", oid, runner.SWIFT_LINK)
    link.unlink()
    link.write_bytes(target)
    with pytest.raises(ValueError, match="native link"):
        runner.check_checkout_link(tmp_path)
    link.unlink()
    link.symlink_to("other")
    with pytest.raises(ValueError, match="native link"):
        runner.check_checkout_link(tmp_path)


def test_checkout_rejects_an_untracked_link_despite_inherited_git_index(tmp_path, monkeypatch):
    def git(*args, content=None):
        return subprocess.check_output(["git", *args], cwd=tmp_path, input=content)

    git("init", "--quiet")
    link = tmp_path / runner.SWIFT_LINK
    link.parent.mkdir()
    link.symlink_to(Path(runner.SWIFT_TARGET), target_is_directory=True)
    oid = git("hash-object", "-w", "--stdin", content=runner.SWIFT_TARGET.encode("ascii")).strip()
    monkeypatch.setenv("GIT_INDEX_FILE", str(tmp_path / "alternate.index"))
    git("update-index", "--add", "--cacheinfo", "120000", oid.decode("ascii"), runner.SWIFT_LINK)
    assert git("ls-files", "--stage", "-z").startswith(b"120000 " + oid + b" 0\t")
    with pytest.raises(ValueError, match="stage-zero"):
        runner.check_checkout_link(tmp_path)


@pytest.mark.parametrize("options", [[], ["--check-host"]])
def test_preflight_refuses_indirect_swift_parent_before_git_or_build(tmp_path, monkeypatch, capsys, options):
    checkout = tmp_path / "checkout"
    checkout.mkdir()
    parent = (checkout / runner.SWIFT_LINK).parent
    other = tmp_path / "other"
    other.mkdir()
    (other / Path(runner.SWIFT_LINK).name).symlink_to(Path(runner.SWIFT_TARGET), target_is_directory=True)
    parent.symlink_to(other, target_is_directory=True)
    assert (checkout / runner.SWIFT_LINK).is_symlink()
    monkeypatch.setattr(runner, "sys", SimpleNamespace(platform="win32", stderr=sys.stderr))
    monkeypatch.setattr(runner, "ROOT", checkout)
    monkeypatch.delenv("CARGO_BUILD_TARGET", raising=False)

    def version(command, **kwargs):
        assert command in (["rustc", "-vV"], ["cargo", "-vV"])
        return f"host: {runner.HOST}\n"

    monkeypatch.setattr(runner.subprocess, "check_output", version)
    monkeypatch.setattr(runner.subprocess, "run", lambda *args, **kwargs: pytest.fail("unexpected build"))
    with pytest.raises(SystemExit) as failure:
        runner.main([*options, "--log-dir", str(tmp_path / "logs")])
    assert failure.value.code == 2
    assert "direct checkout directory" in capsys.readouterr().err


@pytest.mark.skipif(sys.platform != "win32", reason="native NTFS junction")
def test_checkout_refuses_a_junction_to_an_otherwise_valid_swift_directory(tmp_path):
    parent = (tmp_path / runner.SWIFT_LINK).parent
    other = tmp_path / "other"
    other.mkdir()
    (other / Path(runner.SWIFT_LINK).name).symlink_to(Path(runner.SWIFT_TARGET), target_is_directory=True)
    subprocess.run(["cmd.exe", "/D", "/C", "mklink", "/J", parent.name, other.name], cwd=tmp_path, check=True)
    assert parent.is_dir() and not parent.is_symlink()
    assert (tmp_path / runner.SWIFT_LINK).is_symlink()
    with pytest.raises(ValueError, match="direct checkout directory"):
        runner.check_checkout_link(tmp_path)


@pytest.mark.skipif(sys.platform != "win32", reason="native NTFS long paths")
def test_preflight_reads_deep_swift_link_without_redirecting_git(tmp_path, monkeypatch):
    root = tmp_path / ("r" * max(1, 234 - len(str(tmp_path))))
    link = Path("\\\\?\\" + str(root)) / runner.SWIFT_LINK
    link.parent.mkdir(parents=True)
    try:
        assert len(str(root / runner.SWIFT_LINK)) >= 260
        link.symlink_to(Path(runner.SWIFT_TARGET), target_is_directory=True)
        oid = subprocess.check_output(
            ["git", "hash-object", "--stdin"], input=runner.SWIFT_TARGET.encode("ascii")
        ).strip()

        def index(command, *, cwd, env):
            assert cwd == root
            assert command[-1] == runner.SWIFT_LINK
            return b"120000 " + oid + b" 0\t" + runner.SWIFT_LINK.encode("ascii") + b"\0"

        monkeypatch.setattr(subprocess, "check_output", index)
        runner.check_checkout_link(root)
    finally:
        link.unlink(missing_ok=True)
        link.parent.rmdir()


def test_native_workflow_checks_cli_library_tests_and_validates_serial_selections():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    check = workflow.split("\n  windows-consumer-check:", 1)[1].split("\n  windows-consumer-runtime:", 1)[0]
    packages = re.findall(r"-p (\w+)", check.split("cargo check --locked --tests", 1)[1])
    assert {"iroha_cli", "iroha_cli_lib"} <= set(packages)
    gas = workflow.split("- name: Require actual IVM SHA-NI", 1)[1].split("- name:", 1)[0]
    assert gas.index("unset IVM_REQUIRED_NATIVE_SHA256 IROHA_GAS_POLICY_TEST_CHILD") < gas.index("cargo test")
    assert "--test ivm_group_03 gas_bench_policy::" in gas
    assert "verify_result(GAS_BENCH_POLICY," in gas
    producer = workflow.split("- name: Exercise producer admission", 1)[1].split("- name:", 1)[0]
    assert producer.index("RUSTUP_TOOLCHAIN RUST_BACKTRACE RUST_LOG") < producer.index(
        "rustup which --toolchain 1.99.1-x86_64-pc-windows-msvc rustc"
    ) < producer.index('export PATH="${compiler%/*}:$PATH"') < producer.index(
        "grep -Fx 'host: x86_64-pc-windows-msvc'"
    ) < producer.index("python -m pytest")
    sdk = workflow.split("- name: Execute the actual Rust SDK", 1)[1].split("- name:", 1)[0]
    assert 'for suite in sdk_suites(windows=sys.platform == "win32"):' in sdk
    assert 'Path("target/platform-workflow") / f"{suite.package}.log"' in sdk
    commands = " ".join(sdk.replace("\\", "").split())
    for suite in runner.sdk_suites(windows=True):
        assert f'- "crates/{suite.package}/**"' in workflow.split("  workflow_dispatch:", 1)[0]
        assert (
            f"cargo test --locked -p {suite.package} --lib -- {' '.join(suite.filters)} "
            f"--test-threads=1 --format=pretty --color=never 2>&1 | tee target/platform-workflow/{suite.package}.log"
        ) in commands
    assert "verify_result(suite," in sdk
    for step in (gas, sdk):
        assert "--test-threads=1 --format=pretty --color=never" in step


def passing_transcript(names):
    return (
        f"running {len(names)} tests\n"
        + "".join(f"test {name} ... ok\n" for name in names)
        + f"\ntest result: ok. {len(names)} passed; 0 failed; 0 ignored; "
        "0 measured; 5 filtered out; finished in 0.01s\n"
    )


def test_gas_policy_requires_the_isolated_parent_and_all_three_actual_cases():
    names = [
        "gas_bench_policy::policy_parser_requires_an_explicit_known_selection",
        "gas_bench_policy::scalar_policy_is_observed_and_runtime_does_not_override_it",
        "gas_bench_policy::environment_entry_refuses_invalid_policy_in_an_isolated_process",
    ]
    assert runner.verify_result(runner.GAS_BENCH_POLICY, passing_transcript(names)) == 3
    for name in names:
        with pytest.raises(ValueError, match="missing required passes"):
            runner.verify_result(runner.GAS_BENCH_POLICY, passing_transcript(names).replace(name, "other"))


def sdk_selection(prefix, *, windows):
    suite, = (
        owner for owner in runner.sdk_suites(windows=windows)
        if any(prefix.startswith(selection) for selection in owner.filters)
    )
    minimum = {key: count for key, count in suite.minimum.items() if key.startswith(prefix)}
    return runner.Suite(suite.package, (prefix,), minimum=minimum)


def test_storage_requires_both_windows_custody_controls_only_on_windows():
    prefix = "workflow::storage::tests::"
    names = [f"{prefix}portable_{i}" for i in range(10)]
    names.extend([
        prefix + "original_journal_read_pins_native_name_through_both_read_boundaries",
        prefix + "file_runner_lease_retains_native_ancestry_after_all_stores_drop",
    ])
    windows = sdk_selection(prefix, windows=True)
    unix = sdk_selection(prefix, windows=False)
    unix_names = names[:-2] + [
        prefix + "original_journal_read_refuses_late_absence_and_equal_byte_substitution",
        prefix + "missing_workflow_under_displaced_root_is_unavailable_not_absent",
    ]
    assert runner.verify_result(windows, passing_transcript(names)) == 12
    assert runner.verify_result(unix, passing_transcript(unix_names)) == 12
    for suite, selected in ((windows, names), (unix, unix_names)):
        for missing in selected[-2:]:
            other = passing_transcript(selected).replace(missing, prefix + "other")
            with pytest.raises(ValueError, match=missing):
                runner.verify_result(suite, other)
        with pytest.raises(ValueError, match="missing required passes"):
            runner.verify_result(suite, passing_transcript(selected[1:]))


def test_sdk_group_runs_the_workflow_beyond_storage_and_engine():
    keys, workflow = runner.sdk_suites(windows=True)
    assert runner.GROUPS["sdk"][:2] == (keys, workflow)
    assert keys.package == "iroha"
    assert keys.filters == ("config::private_key_file::tests::",)
    assert keys.minimum["config::private_key_file::tests::canonical_private_key_loads_on_every_native_platform"] == 1
    assert keys.minimum["config::private_key_file::tests::native_key_parse_errors_never_echo_key_material"] == 1
    assert not keys.include_ignored and not keys.allowed_ignores
    assert workflow.package == "iroha_payment"
    assert workflow.filters == ("workflow::",)
    assert workflow.minimum["workflow::journal_tests::"] == 16
    assert workflow.minimum["workflow::scenario_tests::"] == 2
    assert not workflow.include_ignored
    assert set(workflow.allowed_ignores) == {
        "workflow::journal_tests::regenerate_canonical_byte_vectors",
        "workflow::scenario_tests::regenerate_state_machine",
    }


@pytest.mark.parametrize("windows", [False, True])
def test_sdk_suites_require_independent_transcripts(windows):
    keys, workflow = runner.sdk_suites(windows=windows)
    key_log = passing_transcript(list(keys.minimum))
    cases = [f"{prefix}case_{i}" for prefix, count in workflow.minimum.items() for i in range(count)]
    workflow_log = passing_transcript(cases)
    assert runner.verify_result(keys, key_log) == len(keys.minimum)
    assert runner.verify_result(workflow, workflow_log) == len(cases)
    for suite, other in ((keys, workflow_log), (workflow, key_log)):
        with pytest.raises(ValueError, match="missing required passes"):
            runner.verify_result(suite, other)
        with pytest.raises(ValueError, match="expected one successful libtest run"):
            runner.verify_result(suite, key_log + workflow_log)


def test_sdk_key_controls_require_both_unix_reader_tests_only_on_unix():
    prefix = "config::private_key_file::tests::"
    windows = sdk_selection(prefix, windows=True)
    unix = sdk_selection(prefix, windows=False)
    names = [
        prefix + "canonical_private_key_loads_on_every_native_platform",
        prefix + "native_key_parse_errors_never_echo_key_material",
        prefix + "native_key_reader_accepts_only_private_canonical_single_link_files",
        prefix + "native_key_reader_rejects_path_replacement_while_holding_original_file",
    ]
    assert runner.verify_result(windows, passing_transcript(names[:2])) == 2
    assert runner.verify_result(unix, passing_transcript(names)) == 4
    for missing in names:
        with pytest.raises(ValueError, match=missing):
            runner.verify_result(unix, passing_transcript(names).replace(missing, "other"))


def test_engine_requires_restart_secret_custody_and_both_continuations_but_allows_more_tests():
    prefix = "workflow::engine_tests::"
    names = [f"{prefix}case_{i}" for i in range(10)]
    names.extend([
        prefix + "a_secret_held_by_the_driver_never_reaches_the_durable_journal",
        prefix + "a_file_backed_workflow_resumes_in_a_new_process_without_resubmitting",
        prefix + "round_continuation_tests::first",
        prefix + "round_continuation_tests::second",
    ])
    suite = sdk_selection(prefix, windows=True)
    assert runner.verify_result(suite, passing_transcript(names + [prefix + "extra"])) == 15
    for missing in names[-4:]:
        with pytest.raises(ValueError, match="missing required passes"):
            runner.verify_result(suite, passing_transcript(names).replace(missing, prefix + "other"))
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(suite, passing_transcript(names[1:]))


def test_release_requires_both_native_cli_help_commands():
    workflow = (runner.ROOT / ".github/workflows/sorafs-cli-release.yml").read_text(encoding="utf-8")
    assert "1.99.1-x86_64-pc-windows-msvc" in workflow
    case = "release_help_writes_usage_to_stdout_and_rejects_invalid_arguments"
    for binary, target in (("sorafs_fetch", "sorafs_fetch_cli"), ("sorafs_cli", "sorafs_cli")):
        assert f'"artifacts/sorafs-cli/{binary}${{suffix}}" --help >' in workflow
        suite, = (s for s in runner.GROUPS["sorafs"] if s.target == ("--test", target))
        assert suite.minimum[case] == 1
        assert not suite.filters


def test_windows_kubo_step_authenticates_archive_and_requires_both_real_runs():
    workflow = (runner.ROOT / ".github/workflows/platform_native.yml").read_text(encoding="utf-8")
    step = workflow.split("- name: Check real Kubo publication", 1)[1].split("- name:", 1)[0]
    assert "if: matrix.group == 'sorafs'" in step
    assert re.search(r"KUBO_WINDOWS_AMD64_SHA256: [0-9a-f]{64}\n", step)
    assert step.index("sha256sum --check --strict") < step.index("python -m zipfile -e")
    assert 'SORAFS_RUN_KUBO_INTEGRATION: "1"' in step
    assert "export SORAFS_KUBO_BIN=" in step
    assert "--ignored --exact --test-threads=1" in step
    kubo = {
        name
        for suite in runner.GROUPS["sorafs"]
        for name in suite.allowed_ignores
        if "::real_kubo_publication_" in name
    }
    assert len(kubo) == 2 and all(name in step for name in kubo)
    assert "test result: ok. 2 passed; 0 failed; 0 ignored;" in step


def test_cargo_selection_uses_existing_targets_and_features():
    crates = runner.ROOT / "crates"
    logs = set()
    for suites in runner.GROUPS.values():
        assert suites
        for suite in suites:
            directory = suite.package.removesuffix("_lib")
            manifest = tomllib.loads((crates / directory / "Cargo.toml").read_text(encoding="utf-8"))
            assert manifest["package"]["name"] == suite.package
            assert (suite.package, suite.target) not in logs
            logs.add((suite.package, suite.target))
            features = set(suite.features.split(",")) if suite.features else set()
            declared = manifest.get("features", {})
            assert features <= declared.keys()
            if suite.target == ("--lib",):
                assert "lib" in manifest or (crates / directory / "src/lib.rs").is_file()
            else:
                kind, name = suite.target
                target = next(t for t in manifest[kind.removeprefix("--")] if t["name"] == name)
                assert set(target.get("required-features", [])) <= features.union(declared.get("default", []))
            command = suite.command()
            assert command[:3] == ["cargo", "test", "--locked"]
            assert command[command.index("-p") + 1] == suite.package
            if features:
                assert command[command.index("--features") + 1] == suite.features
            options = command[command.index("--") + 1:]
            assert "--test-threads=1" in options
            assert set(suite.filters) <= set(options)
            assert suite.minimum and all(count >= 1 for count in suite.minimum.values())


def test_only_car_library_opts_into_ignored_streaming_qualification():
    selected = [s for suites in runner.GROUPS.values() for s in suites if "--include-ignored" in s.command()]
    assert [(s.package, s.target) for s in selected] == [("sorafs_car", ("--lib",))]
    assert selected[0].minimum["streaming_input::source::tests::planning_crosses_the_eager_directory_bound"] == 1
    assert not selected[0].allowed_ignores


def test_core_requires_distinct_path_spelling_and_directory_link_checks():
    core, = runner.GROUPS["core"]
    assert "canonical_evidence" in core.filters
    assert core.minimum["read_only_evidence_rejects_parent_directory_symlinks"] == 1
    assert core.minimum["read_only_evidence_rejects_relative_and_non_normal_paths"] == 1


def test_directory_barriers_and_replacement_controls_are_selected():
    core, = runner.GROUPS["core"]
    barriers = "kura::tests::native_mutation_directory_barriers::"
    assert barriers in core.filters and core.minimum[barriers] == 4
    assert "kura::tests::bound_prepend_rejects_unjournaled_replacement_marker_without_mutation" in core.filters
    cli, = runner.GROUPS["cli"]
    assert cli.minimum["native_relative_journal_reopens_and_serializes_the_original_lock"] == 1
    assert cli.minimum["authority_custody_rejects_symlinked_original"] == 1
    assert cli.minimum["authority_custody_rejects_extra_names_hardlinks_and_changed_originals"] == 1
    assert "soracloud::tests::windows_bundle_pack_snapshots_handles_and_atomically_replaces_existing_output" in cli.filters


def test_core_selects_the_current_domain_and_asset_commitment_checks():
    core, = runner.GROUPS["core"]
    registry = runner.ROOT / "crates/iroha_core/src/state/authority_registry"
    for path, name in (
        ("domain_ownership/tests.rs", "named_descriptor_and_fixed_owner_commitments_are_exact_local_work"),
        ("grouped_ownership/asset_definitions/work_tests.rs",
         "asset_id_domain_commitment_policy_and_count_geometry_preserve_typed_refusal"),
    ):
        assert f"fn {name}(" in (registry / path).read_text(encoding="utf-8")
        assert any(token in name for token in core.filters)
        assert core.minimum[name] == 1


def test_native_persistence_and_removal_groups_require_every_windows_case():
    core, = runner.GROUPS["core"]
    torii = next(s for s in runner.GROUPS["services"] if s.package == "iroha_torii")
    for suite, prefix, count in (
        (core, "streaming::tests::native_snapshot_", 2),
        (core, "da::shard_cursor::tests::native_journal_", 2),
        (core, "sumeragi::artifact_read::tests::windows_path_original_", 2),
        (core, "sumeragi::records::tests::", 24),
        (core, "sumeragi::durable_artifact::tests::", 10),
        (core, "sumeragi::bodies::tests::", 15),
        (core, "sumeragi::node::replay::check::crash_tests::", 5),
        (core, "sumeragi::node::replay::check::tests::inventory_checks_the_locked_root_and_reads_nested_namesakes", 1),
        (core, "snapshot::checkpoint_pending::tests::", 14),
        (core, "snapshot::checkpoint_store::tests::", 5),
        (core, "snapshot::native_snapshot_moves_keep_exact_artifacts_and_refuse_occupied_names", 1),
        (core, "snapshot::tests::bound_generation_rejects_same_byte_directory_substitution", 1),
        (core, "kura::checkpoint_prefix::tests::", 11),
        (core, "kura::tests::sidecar_physical_", 4),
        (torii, "zk_attachments::tests::exact_", 3),
    ):
        assert prefix in suite.filters
        assert suite.minimum[prefix] == count
    for name, count in (
        ("query::finalized_archive_fs::windows::tests::", 15),
        ("sumeragi::bodies::tests::original_body_read_can_be_pruned_and_reports_only_actual_missing_source", 1),
        ("query::provider_ingest_finalized::tests::", 96),
        ("query::reputation_finalized::tests::", 68),
        ("pipeline_gas_policy::tests::policy_and_receiver_preserve_original_scoped_resource_refusals", 1),
        ("full_reverse_opaque_tail_and_fixed_multisig_id_geometry_are_admitted", 1),
        ("complete_asset_account_domain_scope_geometry_preserves_refusal", 1),
        ("complete_escrow_controller_id_status_and_optional_projection_geometry_is_paid", 1),
        ("borrowed_account_geometry_prepays_one_commitment_per_operand", 1),
        ("full_repo_name_and_account_geometry_precedes_equal_or_unequal_keys", 1),
        ("state::tiered::geometry_attempt::tests::", 12),
        ("state::tiered::geometry_attempt::tests::native_kura_sibling_pin_allows_cold_root_startup_relabel_and_rollback", 1),
        ("state::tiered::geometry_attempt::tests::preparation_refuses_moving_a_configured_root_or_its_ancestor", 1),
        ("native_finalized_archive_root_", 2),
        ("kura::native_compaction_recovery_tests::", 1),
        ("kura::lane_geometry::tests::native_geometry_snapshot_", 1),
        ("kura::lane_geometry::tests::native_geometry_completed_reader_", 1),
        ("kura::lane_geometry::tests::prepared_geometry_journal_", 10),
        ("kura::lane_geometry::tests::raw_geometry_", 12),
        ("kura::lane_geometry::tests::original_recovery_release_tests::", 8),
        ("state::tests::geometry_completion_tests::", 8),
        ("state::tests::configured_lane_catalog_", 6),
        ("receiver_snapshot::fastpq_source_archive_tests::", 12),
        ("receiver_snapshot::fastpq_source_archive_bridge_tests::", 11),
        ("kura::tests::native_pipeline_public_callers::", 3),
        ("kura::native_journal_tests::native_commit_marker_sync_preserves_create_and_replace_readback", 1),
    ):
        assert any(token in name for token in core.filters)
        assert core.minimum[name] == count
    assert "query::provider_ingest_finalized::tests::archive_is_single_writer" in core.filters
    assert "provider_prepared_plan_refuses_directory_substitution_before_publication" in core.filters
    assert "native_checkpoint_cleanup_retries_post_close_failure_before_rescan_and_new_insert" in core.filters
    assert "noncanonical_publication_fails_before_any_path_mutation" in core.filters
    assert "native_artifact_publication_syncs_parent_and_preserves_exact_retry" in torii.filters
    assert "makoto_keyed_cut::makoto_reader_seed_is_private_and_never_replaced" in torii.filters
    handlers = runner.ROOT / "crates/iroha_torii/src/tests/lib_runtime_handlers"
    owner = (handlers / "ledger_state_rows_http.rs").read_text(encoding="utf-8")
    assert "mod makoto_keyed_cut {" in owner
    assert not re.search(r"#\[cfg\(unix\)\]\s*mod makoto_keyed_cut\b", owner)
    cli, = runner.GROUPS["cli"]
    assert "commands::taikai::tests::policy_" in cli.filters
    assert "native_windows_cli_does_not_offer_unix_host_reset_commands" in cli.filters
    assert cli.minimum["policy_artifact_writer_replaces_existing_output_on_windows"] == 1
    assert cli.minimum["policy_artifact_writer_rejects_windows_reparse_target"] == 1


def test_cli_requires_private_state_root_and_native_discovery_reconstruction():
    cli, = runner.GROUPS["cli"]
    root = "taira_dataspace_deploy::definition::tests::native_state_root_is_private_original_and_status_never_creates_it"
    discovery = "soracloud::tests::public_service_discovery_cross_binds_canonical_document_and_artifact_envelope"
    assert "taira_dataspace_deploy::" in cli.filters and cli.minimum[root] == 1
    assert discovery in cli.filters


def test_daemon_requires_portable_device_resolution_and_bounded_log_drain():
    daemon, = (suite for suite in runner.GROUPS["services"] if suite.package == "irohad_lib")
    devices = "soracloud_runtime::inrou_cgroup_io_device_tests::tests::cgroup_io_device_"
    assert devices in daemon.filters
    assert daemon.minimum[devices] == 4
    assert "soracloud_runtime::tests::inrou_runtime_log_drain_caps_output_and_marks_truncation" in daemon.filters


def test_daemon_requires_credential_and_signer_checks_independently_of_symlink_privilege():
    daemon, = (suite for suite in runner.GROUPS["services"] if suite.package == "irohad_lib")
    assert daemon.minimum["runtime_credential::tests::"] == 6
    for case in (
        "runtime_credential::tests::credential_fixtures_keep_independent_private_stores",
        "runtime_credential_requires_an_absolute_single_link_file",
        "windows_runtime_credential_rejects_inherited_access_and_competing_writers",
        "windows_native_signer_refuses_inherited_dacl_and_competing_writer",
        "windows_native_signer_refuses_symlink_to_valid_credential",
    ):
        assert daemon.minimum[case] == 1


def test_network_requires_durable_soranet_revocations_and_replay_protection():
    crypto, = (suite for suite in runner.GROUPS["network"] if suite.package == "iroha_crypto")
    for prefix, case in (
        ("pow", "revocation_store_materializes_empty_ledger_on_load"),
        ("pow", "revocation_store_high_watermark_prevents_clock_rollback_replay"),
        ("pow", "revocation_store_rejects_concurrent_ledger_owner"),
        ("pow", "raw_ticket_revocation_rejects_replay_and_persists"),
        ("replay_lock", "ledger_lock_reserves_its_live_sidecar_name"),
        ("token", "persistent_store_blocks_replay_after_restart"),
    ):
        assert any(f"soranet::{prefix}::tests::{case}".startswith(f) for f in crypto.filters)
        assert crypto.minimum[case] == 1
    assert "soranet::snapshot_file::" in crypto.filters
    assert crypto.minimum["soranet::snapshot_file::windows::tests::"] == 4
    assert "soranet::replay::tests::" in crypto.filters


def test_daemon_requires_offline_checks_including_both_live_store_refusals():
    daemon, = (suite for suite in runner.GROUPS["services"] if suite.package == "irohad_lib")
    for prefix, count, action in (
        ("compatibility_probe::tests::", 9, "storage"),
        ("replay_check::tests::", 12, "replay"),
    ):
        assert prefix in daemon.filters
        assert daemon.minimum[prefix] == count
        assert daemon.minimum[f"check_{action}_refuses_a_store_owned_by_a_running_node"] == 1
    assert daemon.minimum["inventory_keeps_empty_locked_files_and_complete_nonempty_bytes"] == 1
    assert daemon.minimum["soracloud_runtime::tests::windows_inrou_egress_"] == 4
    runtime = runner.ROOT / "crates/irohad/src/soracloud_runtime/tests"
    startup_tests = (runtime / "part_04.rs").read_text(encoding="utf-8")
    for case in (
        "read_json_optional_treats_only_a_missing_file_as_absent",
        "startup_discards_what_an_earlier_process_published",
    ):
        assert f"soracloud_runtime::tests::{case}" in daemon.filters
        assert daemon.minimum[case] == 1
        assert f"fn {case}(" in startup_tests


def test_daemon_requires_all_portable_receipt_tests_including_lock_and_process_custody():
    daemon, = (suite for suite in runner.GROUPS["services"] if suite.package == "irohad_lib")
    prefix = "signer_operation::journal::portable_tests::"
    inventory = "signer_operation::journal::inventory_pool::tests::"
    assert inventory in daemon.filters
    assert daemon.minimum[inventory] == 6
    lock = "native_lock_control_substitution_never_becomes_missing_receipt_authority"
    lease = "native_pinned_receipt_excludes_a_separate_process_until_its_last_owner_drops"
    assert prefix in daemon.filters
    required = {key: daemon.minimum[key] for key in (prefix, lock, lease)}
    suite = runner.Suite(daemon.package, (prefix,), minimum=required)
    names = [prefix + lock, prefix + lease, *(f"{prefix}other_{i}" for i in range(7))]
    assert runner.verify_result(suite, passing_transcript(names)) == 9
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(suite, passing_transcript(names[:-1]))
    for missing in (lock, lease):
        with pytest.raises(ValueError, match=missing):
            runner.verify_result(suite, passing_transcript(names).replace(missing, "replacement"))


@pytest.mark.parametrize(("package", "prefix", "count", "case"), [
    ("iroha_core", "query::stream_token_gateway::storage::tests::", 10,
     "gateway_storage_missing_or_rolled_back_heads_cannot_hide_retained_history"),
    ("iroha_core", "query::stream_token_gateway::observation::tests::", 23,
     "serving_consumption_rechecks_durable_qc_even_without_state_publication"),
    ("iroha_torii", "sorafs::token::tests::", 33,
     "cancelled_account_worker_recovers_one_exact_receipt_with_fresh_observations"),
    ("iroha_torii", "sorafs::stream_token_admission::tests::", 21,
     "callback_crash_retains_row_for_exact_restart_replay"),
    ("iroha_torii", "sorafs::api::advert_tests::storage_token_", 14,
     "storage_token_runtime_signer_failures_are_payload_free_and_fail_closed"),
    ("iroha_torii", "sorafs::api::advert_tests::car_route_", 7,
     "car_route_current_custody_cutoff_excludes_revoked_unavailable_stale_and_wrong_phase"),
    ("irohad_lib", "signer_operation::stream_token::native::tests::", 32,
     "native_software_issue_and_recovery_execute_exact_signed_queue_operations"),
    ("irohad_lib", "sorafs_stream_token_gateway_runtime::native::tests::", 15,
     "native_gateway_provider_executes_real_admission_ack_serving_and_release_under_one_deadline"),
])
def test_native_stream_token_owners_require_recovery_and_custody_cases(package, prefix, count, case):
    owner, = (s for s in runner.GROUPS["core"] + runner.GROUPS["services"] if s.package == package)
    assert any(prefix.startswith(selector) for selector in owner.filters)
    assert owner.minimum[prefix] == count
    assert owner.minimum[case] == 1
    focused = runner.Suite(package, (prefix,), minimum={key: owner.minimum[key] for key in (prefix, case)})
    module = prefix.rsplit("::", 1)[0]
    names = [f"{module}::{case}", *(f"{prefix}other_{i}" for i in range(count - 1))]
    assert runner.verify_result(focused, passing_transcript(names)) == count
    with pytest.raises(ValueError, match=case):
        runner.verify_result(focused, passing_transcript([prefix + "replacement", *names[1:]]))
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(focused, passing_transcript(names[:-1]))


def test_torii_issuer_expected_panic_counts_once_only_on_a_libtest_pass():
    torii, = (s for s in runner.GROUPS["services"] if s.package == "iroha_torii")
    case = "sorafs::stream_token_runtime::tests::enabled_issuer_requires_operator_signatures"
    assert any(case.startswith(selector) for selector in torii.filters)
    assert torii.minimum[case] == 1
    focused = runner.Suite(torii.package, (case,))
    output = passing_transcript(["before", case + " - should panic", "after"])
    assert runner.verify_result(focused, output) == 3
    for bad in (
        output.replace("should panic ... ok", "should panic ... FAILED"),
        output.replace("should panic", "unexpected panic"),
        output.replace("before", case),
    ):
        with pytest.raises(ValueError):
            runner.verify_result(focused, bad)


def test_orchestrator_only_allows_the_three_explicit_cost_measurements():
    library, = (
        s for s in runner.GROUPS["sorafs"]
        if s.package == "sorafs_orchestrator" and s.target == ("--lib",)
    )
    assert set(library.allowed_ignores) == {
        "routing_authority::tests::measure_index_and_lookup_cost",
        "soranet::tests::private_fetch::largest_private_read_at_production_cost",
        "soranet::tests::selection_benchmark::benchmark_route_selection",
    }


def test_node_requires_root_walk_checkpointed_publication_and_ingest_leases():
    suite, = (s for s in runner.GROUPS["sorafs"] if s.package == "sorafs_node" and s.target == ("--lib",))
    shutdown = "cooperative_shutdown_drains_an_active_store_and_admits_no_further_row"
    for case in (
        "windows_root_walk_allows_unrelated_sibling_changes",
        "windows_root_walk_rejects_indirect_parent_of_the_same_directory",
        "retained_directory_retries_only_transient_metadata_races_on_the_same_handle",
        "two_slot_open_create_is_concurrent_and_canonical_wins",
        "source_loader_accepts_checkpointed_full_history_from_real_publisher",
        "slow_fetch_renews_the_source_lease_until_atomic_storage_finishes",
        "missed_renewal_expires_the_claim_before_fetch_can_finish",
        "mutating_storage_soft_timeout_awaits_late_success_without_retry",
        shutdown,
    ):
        assert suite.minimum[case] == 1
    ingest = runner.ROOT / "crates/sorafs_node/src/provider_ingest_runtime/tests/runtime.rs"
    assert f"fn {shutdown}(" in ingest.read_text(encoding="utf-8")


def test_node_cli_requires_original_receipts_and_both_proof_flows():
    node = {suite.target: suite for suite in runner.GROUPS["sorafs"] if suite.package == "sorafs_node"}
    binary = node[("--bin", "sorafs-node")]
    for prefix in ("preseed_receipt_publication_", "windows_preseed_", "windows_offline_files_"):
        assert binary.minimum[prefix] == 2
    pins = node[("--test", "pin_workflows")]
    assert pins.minimum["preseed_session_holds_all_locks_and_exact_rerun_is_idempotent"] == 1
    assert pins.minimum["sorafs_node_cli_ingest_por_"] == 2


# Real native tools may write to inherited stdout while a test is running.
# Daemon and TestNetwork diagnostics can also arrive after libtest prints ok.
OUTPUT = """    Finished test profile
running 3 tests
test custody::acl ... processed file: C:\\file
Successfully processed 1 files; Failed processing 0 files
ok
test custody::junction ... ok
TEST_NETWORK peer dir peer_a -> peer_a
test probe ... ignored, child entry invoked by its parent

test result: ok. 2 passed; 0 failed; 1 ignored; 0 measured; 5 filtered out; finished in 0.42s
"""
SUITE = runner.Suite(
    "consumer", ("acl", "junction"), minimum={"custody::": 2}, allowed_ignores=("probe",)
)


def test_known_child_probe_earns_no_pass_and_native_diagnostics_are_retained():
    assert runner.verify_result(SUITE, OUTPUT) == 2
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(runner.Suite("consumer", ("probe",), allowed_ignores=("probe",)), OUTPUT)


def test_wallet_distinguishes_corrupt_content_from_unsafe_discovery_names():
    wallet, = (s for s in runner.GROUPS["sccp"] if s.package == "iroha_sccp_wallet")
    assert "journal::tests::" in wallet.filters
    assert wallet.minimum["discovery_hint_resumes_bounded_pages_but_corruption_never_changes_original_custody"] == 1
    assert wallet.minimum["discovery_hint_rejects_a_second_name_for_valid_bytes"] == 1
    assert wallet.minimum["discovery_hint_rejects_a_symlink_to_the_original_operation"] == 1


@pytest.mark.parametrize(("group", "module", "probe", "parent"), [
    ("sccp", "journal::tests::", "relative_root_child",
     "root_accepts_relative_and_existing_dot_paths_without_creating_missing_parents"),
    ("network", "fslock_ports::port_lease::tests::", "lease_child",
     "cross_process_unbound_lease_and_abrupt_exit_release"),
    ("network", "windows_process::tests::", "process_child",
     "original_child_changes_from_alive_to_dead_even_with_exit_code_259"),
    ("network", "shutdown_tests::", "peer_shutdown_child_fixture",
     "native_shutdown_closes_original_input_and_waits_for_clean_exit"),
    ("services", "input_close::tests::", "stdin_shutdown_child_fixture",
     "actual_child_stdin_data_and_original_pipe_close_drive_shutdown"),
    ("services", "signer_operation::journal::portable_tests::", "receipt_lease_child",
     "native_pinned_receipt_excludes_a_separate_process_until_its_last_owner_drops"),
    ("cli", "taira_dataspace_deploy::windows::refresh::tests::", "refresh_crash_child",
     "real_crashes_recover_each_durable_state_without_fresh_journal_adoption"),
])
def test_child_entry_cannot_be_counted_as_a_parent_pass(group, module, probe, parent):
    child = module + probe
    suite, = (s for s in runner.GROUPS[group] if child in s.allowed_ignores)
    assert suite.minimum[parent] == 1
    assert any(selector in module for selector in suite.filters)
    focused = runner.Suite(
        suite.package, (module,), minimum={parent: 1}, allowed_ignores=suite.allowed_ignores,
    )
    output = f"""running 2 tests
test {module}{parent} ... ok
test {child} ... ignored, invoked by parent

test result: ok. 1 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.28s
"""
    assert runner.verify_result(focused, output) == 1
    stale = output.replace("ignored, invoked by parent", "ok").replace(
        "1 passed; 0 failed; 1 ignored", "2 passed; 0 failed; 0 ignored"
    )
    with pytest.raises(ValueError, match=child):
        runner.verify_result(focused, stale)
    with pytest.raises(ValueError, match="missing required passes"):
        runner.verify_result(focused, output.replace(parent, "other"))


def test_unfiltered_suite_cannot_be_satisfied_by_matching_only_its_required_subsets():
    suite = runner.Suite("consumer", minimum={"custody::": 2}, allowed_ignores=("probe",))
    with pytest.raises(ValueError, match="unfiltered suite"):
        runner.verify_result(suite, OUTPUT)
    assert runner.verify_result(suite, OUTPUT.replace("5 filtered", "0 filtered")) == 2


@pytest.mark.parametrize("transcript", [
    "",
    OUTPUT * 2,
    OUTPUT.replace("running 3", "running 4"),
    OUTPUT.replace("2 passed", "1 passed"),
    OUTPUT.replace("junction", "acl"),
    OUTPUT.replace("junction", "other"),
    OUTPUT.replace("custody::junction", "another::junction"),
    OUTPUT.replace("probe", "unexpected"),
    OUTPUT.replace("junction ... ok", "junction ... ignored"),
    OUTPUT.replace("junction ... ok", "junction ... FAILED\nok"),
    OUTPUT.replace("junction ... ok", "junction ... "),
    OUTPUT.replace("junction ... ok", "junction ... skipped"),
    OUTPUT.replace("test result: ok", "test result: FAILED"),
    "running 0 tests\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 5 filtered out; finished in 0.00s\n",
])
def test_empty_incomplete_failed_ignored_and_misselected_runs_are_refused(transcript):
    with pytest.raises(ValueError):
        runner.verify_result(SUITE, transcript)


@pytest.mark.parametrize("defect", ["platform", "rustc", "cargo", "target"])
def test_foreign_host_or_target_is_refused_before_testing(tmp_path, monkeypatch, defect):
    monkeypatch.setattr(runner, "sys", SimpleNamespace(platform="linux" if defect == "platform" else "win32"))
    monkeypatch.setenv("CARGO_BUILD_TARGET", "other" if defect == "target" else runner.HOST)

    def version(command, **kwargs):
        return f"host: {'other' if command[0] == defect else runner.HOST}\n"

    monkeypatch.setattr(runner.subprocess, "check_output", version)
    monkeypatch.setattr(runner.subprocess, "run", lambda *args, **kwargs: pytest.fail("unexpected Cargo test"))
    with pytest.raises(SystemExit) as failure:
        runner.main(["--log-dir", str(tmp_path)])
    assert failure.value.code == 2


@pytest.mark.parametrize(("exit_code", "complete"), [(0, True), (101, True), (0, False)])
def test_serial_runner_retains_logs_and_continues_after_failure(tmp_path, monkeypatch, exit_code, complete):
    monkeypatch.setattr(runner, "sys", SimpleNamespace(platform="win32", stderr=sys.stderr))
    monkeypatch.setattr(runner, "GROUPS", {"one": (SUITE,), "two": (runner.Suite("other"),)})
    inherited = (
        "SORAFS_NODE_SKIP_INGEST_TESTS", "IROHA_TEST_WINDOWS_RELATIVE_JOURNAL",
        "IROHA_TEST_WINDOWS_REFRESH_ROOT", "IROHA_TEST_WINDOWS_REFRESH_STEP",
        "IROHA_TEST_RELEASE_CACHE_CONTROL", "IROHA_TEST_NETWORK_LIVENESS_CHILD",
        "IROHA_TEST_PEER_SHUTDOWN_CHILD", "IROHAD_INPUT_CLOSE_TEST_CHILD",
        "IROHA_PORTABLE_SIGNER_JOURNAL_LEASE_CHILD_PATH",
        "IROHA_SCCP_RELATIVE_ROOT_CHILD",
        "IROHA_PORT_LEASE_TEST_ROOT", "IROHA_PORT_LEASE_TEST_MODE", "IROHA_PORT_LEASE_TEST_PORT",
    )
    for key in inherited:
        monkeypatch.setenv(key, "1")
    monkeypatch.delenv("CARGO_BUILD_TARGET", raising=False)
    monkeypatch.setattr(runner.subprocess, "check_output", lambda *args, **kwargs: f"host: {runner.HOST}\n")
    second = ("running 1 test\ntest example ... ok\n\n"
              "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n")
    first = OUTPUT if complete else "incomplete\n"
    executed = []

    def execute(command, *, cwd, env, stdout, stderr):
        assert cwd == runner.ROOT
        assert stderr == subprocess.STDOUT
        assert not set(inherited).intersection(env)
        assert env["CARGO_BUILD_TARGET"] == runner.HOST
        executed.append(command)
        output = first if command == SUITE.command() else second
        stdout.write(output.replace("\n", "\r\n").encode())
        return subprocess.CompletedProcess(command, exit_code if command == SUITE.command() else 0)

    monkeypatch.setattr(runner.subprocess, "run", execute)
    result = runner.main(["--group", "one", "--group", "two", "--group", "one", "--log-dir", str(tmp_path)])
    assert result == int(exit_code != 0 or not complete)
    assert executed == [SUITE.command(), runner.Suite("other").command()]
    assert (tmp_path / "consumer-lib.log").read_text() == first
    assert (tmp_path / "other-lib.log").read_text() == second
    assert (tmp_path / "rustc.log").read_text() == (tmp_path / "cargo.log").read_text() == f"host: {runner.HOST}\n"
