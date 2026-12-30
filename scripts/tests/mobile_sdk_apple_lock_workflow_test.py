#!/usr/bin/env python3
"""Exercise the Apple artifact workflow's independent reviewed lock handoff."""

from __future__ import annotations

import hashlib
import re
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path


ROOT = Path(__file__).resolve().parents[2]
WORKFLOW = ROOT / ".github/workflows/mobile_sdk_artifacts.yml"
APPLE_WORKFLOWS = (
    (WORKFLOW, "apple-mobile-sdk", 3),
    (ROOT / ".github/workflows/sorafs-orchestrator-sdk.yml", "sdk-parity", 2),
    (ROOT / ".github/workflows/numeric_v1_sdk.yml", "swift", 2),
)
STEP_NAME = "Materialize the authenticated external Apple Cargo lock"
LOCK_INPUT = b'version = 4\n\n[[package]]\nname = "reviewed-fixture"\nversion = "1.0.0"\n'


def materialization_step(workflow: Path = WORKFLOW) -> str:
    """Read the exact checked-in shell step, without a YAML dependency."""
    source = workflow.read_text(encoding="utf-8")
    match = re.search(
        rf"(?m)^      - name: {re.escape(STEP_NAME)}\n"
        r"(?:        working-directory: \$\{\{ github.workspace \}\}\n)?"
        r"        shell: bash\n        run: \|\n((?:          .*\n)+)",
        source,
    )
    if match is None:
        raise AssertionError("Apple external lock materialization step is missing")
    return textwrap.dedent(match.group(1))


class AppleWorkflowLockTests(unittest.TestCase):
    """Execute the workflow shell against the real lock materialization owner."""

    def setUp(self) -> None:
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.base = Path(self.temporary.name).resolve()
        self.root = self.base / "source"
        (self.root / "ci").mkdir(parents=True)
        self.source_lock = self.root / "Cargo.lock"
        self.source_lock.write_bytes(LOCK_INPUT)
        self.source_lock.chmod(0o400)
        # This explicit fixture declaration owns only these public test bytes.
        # All materialization and path authentication code remains unchanged.
        owner = (ROOT / "ci/privacy_sdk_cargo_lockfile.sh").read_text(encoding="utf-8")
        declaration = r'(readonly PRIVACY_SDK_CANONICAL_CARGO_LOCK_SHA256=\\\n")[0-9a-f]{64}("\n)'
        owner, replacements = re.subn(
            declaration,
            lambda match: match.group(1) + hashlib.sha256(LOCK_INPUT).hexdigest() + match.group(2),
            owner,
        )
        self.assertEqual(replacements, 1)
        (self.root / "ci/privacy_sdk_cargo_lockfile.sh").write_text(owner, encoding="utf-8")
        self.runner_temp = self.base / "runner-temp"
        self.runner_temp.mkdir(mode=0o700)
        self.github_env = self.base / "github-env"
        self.github_env.touch()
        self.source_identity = self.source_lock.stat()

    def run_step(
        self, *, runner_temp: Path | None = None, workflow: Path = WORKFLOW,
    ) -> subprocess.CompletedProcess[str]:
        """Execute the original workflow command without Cargo or network activity."""
        return subprocess.run(
            ["/bin/bash", "-e", "-o", "pipefail", "-c", materialization_step(workflow)],
            cwd=self.root,
            env={
                "PATH": "/usr/bin:/bin",
                "GITHUB_WORKSPACE": str(self.root),
                "RUNNER_TEMP": str(runner_temp or self.runner_temp),
                "GITHUB_ENV": str(self.github_env),
                "MOBILE_SDK_PYTHON_BINARY": str(Path(sys.executable).resolve()),
            },
            capture_output=True,
            text=True,
            check=False,
        )

    def test_real_owner_creates_an_independent_read_only_external_snapshot(self) -> None:
        for workflow, _, _ in APPLE_WORKFLOWS:
            with self.subTest(workflow=workflow.name):
                runner_temp = self.runner_temp / workflow.stem
                runner_temp.mkdir(mode=0o700)
                self.github_env.write_bytes(b"")
                result = self.run_step(runner_temp=runner_temp, workflow=workflow)
                self.assertEqual(result.returncode, 0, result.stderr)
                selected = runner_temp / "iroha-mobile-apple-lock/Cargo.lock"
                self.assertEqual(selected.resolve(strict=True), selected)
                self.assertEqual(selected.read_bytes(), LOCK_INPUT)
                metadata = selected.stat()
                self.assertEqual(stat.S_IMODE(metadata.st_mode), 0o400)
                self.assertEqual(metadata.st_nlink, 1)
                self.assertNotEqual(
                    (metadata.st_dev, metadata.st_ino),
                    (self.source_identity.st_dev, self.source_identity.st_ino),
                )
                self.assertEqual(self.source_lock.read_bytes(), LOCK_INPUT)
                after = self.source_lock.stat()
                for field in ("st_dev", "st_ino", "st_mode", "st_size", "st_mtime_ns", "st_ctime_ns"):
                    self.assertEqual(getattr(after, field), getattr(self.source_identity, field))
                self.assertEqual(
                    self.github_env.read_text(),
                    f"IROHA_PRIVACY_RELEASE_CARGO_LOCKFILE_PATH={selected}\n",
                )

    def test_unreviewed_root_graph_is_refused_before_export(self) -> None:
        self.source_lock.chmod(0o600)
        self.source_lock.write_bytes(LOCK_INPUT + b"# unreviewed graph change\n")
        self.source_lock.chmod(0o400)
        result = self.run_step()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("differs from its authenticated reviewed state", result.stderr)
        self.assertEqual(self.github_env.read_bytes(), b"")
        self.assertFalse((self.runner_temp / "iroha-mobile-apple-lock/Cargo.lock").exists())

    def test_existing_snapshot_directory_is_preserved_and_refused(self) -> None:
        selected_parent = self.runner_temp / "iroha-mobile-apple-lock"
        selected_parent.mkdir()
        retained = selected_parent / "Cargo.lock"
        retained.write_bytes(b"retained existing input\n")
        result = self.run_step()
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(retained.read_bytes(), b"retained existing input\n")
        self.assertEqual(self.github_env.read_bytes(), b"")

    def test_source_contained_snapshot_is_refused(self) -> None:
        result = self.run_step(runner_temp=self.root)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("explicit canonical external Cargo.lock", result.stderr)
        self.assertEqual(self.github_env.read_bytes(), b"")

    def test_numeric_swift_provisions_and_checks_its_own_external_bridge(self) -> None:
        workflow = ROOT / ".github/workflows/numeric_v1_sdk.yml"
        job = workflow.read_text().split("  swift:\n", 1)[1].split("\n  python:", 1)[0]
        self.assertNotIn("MOBILE_SDK_WALLET_", job)
        self.assertIn('MOBILE_SDK_REQUIRE_EXTERNAL_APPLE_ARTIFACT: "1"', job)
        self.assertLess(job.index("chmod -R a-w"), job.index(STEP_NAME))
        self.assertLess(job.index("scripts/build_norito_xcframework.sh"), job.index("--apple-only"))
        self.assertIn('[[ "$MOBILE_SDK_APPLE_ARTIFACT_DIR" == "$NORITO_BRIDGE_OUT_DIR" ]]', job)
        self.assertLess(job.index("--apple-only"), job.index("swift test"))
        self.assertEqual(job.count('swift test --disable-automatic-resolution --scratch-path "$MOBILE_SDK_SWIFT_SCRATCH_DIR" --filter'), 5)
        prepare = job.split("Prepare the same-source Swift bridge build\n", 1)[1]
        command = textwrap.dedent(prepare.split("        run: |\n", 1)[1].split("      - name:", 1)[0])
        # Substitute only the tool invocations. Exercise the actual path and export logic.
        tools = self.base / "tools"
        tools.mkdir()
        for name, body in {
            "rustup": 'if [[ "$1" == which ]]; then echo "/toolchain/$4"; else [[ "$1" == target ]]; fi',
            "cargo": '[[ "$*" == "fetch --locked" ]]',
            "git": 'echo 1234567890',
        }.items():
            tool = tools / name
            tool.write_text("#!/bin/bash\n" + body + "\n")
            tool.chmod(0o700)
        env = {
            "PATH": f"{tools}:/usr/bin:/bin",
            "MOBILE_SDK_PYTHON_BINARY": str(Path(sys.executable).resolve()),
            "GITHUB_ENV": str(self.github_env),
            "RUNNER_TEMP": str(self.runner_temp),
        }

        def run(**overrides: str) -> subprocess.CompletedProcess[str]:
            return subprocess.run(
                ["/bin/bash", "-e", "-o", "pipefail", "-c", command],
                cwd=self.root, env={**env, **overrides}, text=True, capture_output=True,
            )

        self.assertNotEqual(run(RUNNER_TEMP=str(self.root)).returncode, 0)
        self.assertEqual(self.github_env.read_bytes(), b"")
        result = run()
        self.assertEqual(result.returncode, 0, result.stderr)
        exported = dict(line.split("=", 1) for line in self.github_env.read_text().splitlines())
        self.assertEqual(exported["MOBILE_SDK_APPLE_ARTIFACT_DIR"], exported["NORITO_BRIDGE_OUT_DIR"])
        roots = [Path(exported[name]) for name in (
            "MOBILE_SDK_APPLE_ARTIFACT_DIR", "NORITO_BRIDGE_BUILD_DIR",
            "CARGO_TARGET_DIR", "MOBILE_SDK_SWIFT_SCRATCH_DIR",
        )]
        self.assertEqual(len(set(roots)), len(roots))
        for root in roots:
            self.assertTrue(root.is_dir() and root.is_relative_to(self.runner_temp))
            self.assertEqual(root.resolve(strict=True), root)
        self.assertEqual(exported["RUSTC"], "/toolchain/rustc")
        self.assertEqual(exported["RUSTDOC"], "/toolchain/rustdoc")
        self.assertEqual(exported["CARGO_NET_OFFLINE"], "true")

    def test_every_apple_artifact_owner_receives_the_same_external_selection(self) -> None:
        for workflow, job_name, count in APPLE_WORKFLOWS:
            with self.subTest(workflow=workflow.name):
                source = workflow.read_text(encoding="utf-8")
                job = re.search(
                    rf"(?ms)^  {re.escape(job_name)}:\n.*?(?=^  [A-Za-z0-9_-]+:\n|\Z)",
                    source,
                )
                self.assertIsNotNone(job)
                apple = job.group(0)
                calls = [
                    line for line in apple.splitlines()
                    if (
                        "scripts/build_norito_xcframework.sh" in line
                        or "scripts/check_mobile_sdk_artifacts.sh --apple-only" in line
                        or "scripts/package_mobile_sdk_artifacts.sh --apple " in line
                    )
                ]
                self.assertEqual(len(calls), count)
                for call in calls:
                    self.assertIn('--lockfile-path "$IROHA_PRIVACY_RELEASE_CARGO_LOCKFILE_PATH"', call)
                    self.assertNotIn('$GITHUB_WORKSPACE/Cargo.lock', call)
                    self.assertNotIn("--local-integration", call)
                    self.assertNotIn("--allow-dirty-source", call)
                self.assertLess(apple.index(STEP_NAME), apple.index(calls[0]))
                self.assertEqual(materialization_step(workflow), materialization_step())


class SwiftParityTests(unittest.TestCase):
    """Run the parity shell with a fixture projection and the real pin relationship check."""

    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name).resolve()
        self.artifact = self.base / "external"
        self.artifact.mkdir()
        self.manifest = self.artifact / "NoritoBridge.artifacts.json"
        self.commit = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True,
        ).strip()
        self.manifest.write_text('{"source_commit":"' + self.commit + '"}')
        self.checked = ROOT / "IrohaSwift/Sources/IrohaSwift/NativeBridge.swift"
        self.projected = self.base / "projection"
        contents, count = re.subn(
            rb'("(?:macos-arm64_x86_64|ios-arm64|ios-arm64_x86_64-simulator)": ")[a-f0-9]{64}',
            lambda match: match[1] + b"1" * 64, self.checked.read_bytes(),
        )
        self.assertEqual(count, 3)
        self.projected.write_bytes(contents)
        self.digest = hashlib.sha256(contents).hexdigest()

    def check(self, **overrides: str) -> subprocess.CompletedProcess[str]:
        checker = (ROOT / "scripts/check_mobile_sdk_artifacts.sh").read_text()
        helper = checker[checker.index("check_pr_swift_loader()"):checker.index("check_apple()")]
        # The pin owner has its own real-artifact tests. Substitute only its
        # output and check the complete argument vector at this shell boundary.
        shell = helper + r"""
run_isolated_checker_python() { "$PYTHON" -I -S -B "$@"; }
run_source_authenticated_python() {
  [[ "$1" == "$ROOT_DIR/scripts/update_norito_bridge_swift_pins.py" &&
     "$2" == --root && "$3" == "$ROOT_DIR" && "$4" == --artifact-dir && "$5" == "$ARTIFACT" &&
     "$6" == --lockfile-path && "$7" == "$CARGO_LOCKFILE" &&
     "$8" == --expected-preimage-sha256 && "$9" == "$PREIMAGE" &&
     "${10}" == --output ]] || return 1
  if [[ -n "${NORITO_BRIDGE_OUTPUT_LOCK_FD+x}" ]]; then
    [[ $# == 12 && "${12}" == "--artifact-lock-fd=$NORITO_BRIDGE_OUTPUT_LOCK_FD" ]] || return 1
  else
    [[ $# == 11 ]] || return 1
  fi
  cp "$FIXTURE" "${11}"
}
stage="$(mktemp -d "$ARTIFACT/.NoritoBridge.publish.XXXXXX")"
check_pr_swift_loader "$ARTIFACT" "$ARTIFACT/NoritoBridge.artifacts.json" \
  "$CHECKED" "$stage/.NoritoBridge.prospective.NativeBridge.swift"
"""
        return subprocess.run(
            ["/bin/bash", "-eu", "-c", shell], capture_output=True, text=True,
            env={
                "PATH": "/usr/bin:/bin", "PYTHON": str(Path(sys.executable).resolve()),
                "ROOT_DIR": str(ROOT), "ARTIFACT": str(self.artifact),
                "CHECKED": str(self.checked), "FIXTURE": str(self.projected),
                "PREIMAGE": hashlib.sha256(self.checked.read_bytes()).hexdigest(),
                "CARGO_LOCKFILE": str(self.base / "Cargo.lock"),
                "GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": "pull_request",
                "GITHUB_WORKFLOW": "Numeric V1 SDK parity", "GITHUB_JOB": "swift",
                "GITHUB_SHA": self.commit, "MOBILE_SDK_REQUIRE_EXTERNAL_APPLE_ARTIFACT": "1",
                "MOBILE_SDK_PR_LOADER_SHA256": self.digest,
                "CHECK_ANDROID": "0", "LOCAL_INTEGRATION": "0", "ALLOW_DIRTY_SOURCE": "0",
                **overrides,
            },
        )

    def test_only_clean_pr_builds_export_the_projection_digest(self) -> None:
        builder = (ROOT / "scripts/build_norito_xcframework.sh").read_text()
        hasher = builder[builder.index("sha256_file() {"):builder.index("PYTHON_VERSION=")]
        handoff = builder.split("# Bind later PR parity checks", 1)[1].split("\n", 1)[1]
        handoff = handoff.split("\nfi\n", 1)[0] + "\nfi\n"
        for event, dirty, local, export in [
            ("pull_request", "0", "0", True), ("push", "0", "0", False),
            ("pull_request", "1", "0", False), ("pull_request", "0", "1", False),
        ]:
            output = self.base / "output"
            output.write_text("")
            subprocess.run(
                ["/bin/bash", "-eu", "-c", hasher + handoff], check=True,
                env={
                    "PATH": "/usr/bin:/bin", "PYTHON_BINARY": str(Path(sys.executable).resolve()),
                    "USER_HOME_DIR": str(self.base), "MOBILE_TMPDIR": str(self.base),
                    "GITHUB_ACTIONS": "true", "GITHUB_EVENT_NAME": event,
                    "GITHUB_OUTPUT": str(output), "PUBLISH_PROSPECTIVE_LOADER": str(self.projected),
                    "ALLOW_DIRTY_SOURCE": dirty, "LOCAL_INTEGRATION": local,
                },
            )
            self.assertEqual(output.read_text(), f"swift_loader_sha256={self.digest}\n" if export else "")

    def test_pr_swift_jobs_bind_the_build_output(self) -> None:
        for name, job, count in [
            ("mobile_sdk_artifacts", "apple-mobile-sdk", 3),
            ("numeric_v1_sdk", "swift", 1),
            ("sorafs-orchestrator-sdk", "sdk-parity", 1),
            ("pr_privacy_sdk_guard", "privacy_swift_sdk_parse", 2),
        ]:
            workflow = (WORKFLOW.parent / f"{name}.yml").read_text()
            self.assertEqual(workflow.count("id: norito-bridge"), 1)
            self.assertEqual(workflow.count(
                "MOBILE_SDK_PR_LOADER_SHA256: ${{ github.event_name == 'pull_request' && "
                "(steps.norito-bridge.outputs.swift_loader_sha256 || 'missing') || '' }}"
            ), count)
            result = self.check(GITHUB_WORKFLOW=workflow.splitlines()[0].split(": ", 1)[1],
                                GITHUB_JOB=job)
            self.assertEqual(result.returncode, 0, result.stderr)
        builder = (ROOT / "scripts/build_norito_xcframework.sh").read_text()
        self.assertLess(builder.index('assert_bridge_source_seal "pre-publication artifact verification"'),
                        builder.index("swift_loader_sha256="))

    def test_pr_package_and_consumer_archive_checks_preserve_the_projection_context(self) -> None:
        for path, command in [
            (WORKFLOW, "scripts/validate_norito_bridge_archive.py"),
            (ROOT / "scripts/package_mobile_sdk_artifacts.sh", '"$APPLE_ARCHIVE_VALIDATOR"'),
        ]:
            with self.subTest(path=path):
                before, after = path.read_text().rsplit("-I -S -B " + command, 1)
                context = before.rsplit("env -i", 1)[1]
                for name in ("GITHUB_ACTIONS", "GITHUB_EVENT_NAME", "GITHUB_WORKFLOW",
                             "GITHUB_JOB", "GITHUB_SHA", "MOBILE_SDK_REQUIRE_EXTERNAL_APPLE_ARTIFACT"):
                    self.assertIn(name + '="${' + name + ':-}"', context)
                self.assertIn('--pr-loader-sha256 "${MOBILE_SDK_PR_LOADER_SHA256:-}"',
                              after.split("--scratch-dir", 1)[0])

    def test_package_passes_its_source_lock_to_the_isolated_pin_owner(self) -> None:
        result = self.check(
            GITHUB_WORKFLOW="Mobile SDK Artifacts", GITHUB_JOB="apple-mobile-sdk",
            NORITO_BRIDGE_OUTPUT_LOCK_FD="9",
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_rejects_missing_or_mismatched_output_and_wrong_context(self) -> None:
        for setting, value in [
            ("MOBILE_SDK_PR_LOADER_SHA256", "missing"),
            ("MOBILE_SDK_PR_LOADER_SHA256", "0" * 64),
            ("GITHUB_SHA", "0" * 40), ("GITHUB_EVENT_NAME", "push"),
            ("GITHUB_WORKFLOW", "Mobile SDK Artifacts"), ("GITHUB_JOB", "apple-mobile-sdk"),
            ("ALLOW_DIRTY_SOURCE", "1"), ("LOCAL_INTEGRATION", "1"),
            ("MOBILE_SDK_REQUIRE_EXTERNAL_APPLE_ARTIFACT", "0"),
            ("MOBILE_SDK_STAGED_BUILD_VALIDATION", "1"),
        ]:
            with self.subTest(setting=setting, value=value):
                self.assertNotEqual(self.check(**{setting: value}).returncode, 0)

    def test_matching_digest_cannot_authorize_unrelated_swift_changes(self) -> None:
        data = self.projected.read_bytes() + b"// unrelated change\n"
        self.projected.write_bytes(data)
        result = self.check(MOBILE_SDK_PR_LOADER_SHA256=hashlib.sha256(data).hexdigest())
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("beyond the three fallback digests", result.stderr)


if __name__ == "__main__":
    unittest.main()
