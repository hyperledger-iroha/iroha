"""Offline build orchestration with real immutable capture files and a simulated producer."""

import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import taira_deploy_build as build
import taira_release as release


class DeployBuildTests(unittest.TestCase):
    commit = "a" * 40
    signer = "B" * 40

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve()
        self.output = self.root / "preparation"
        self.tools = {}
        for name in ("zig", "cargo-zigbuild"):
            actual = self.root / (name + ".real")
            actual.write_bytes(name.encode())
            actual.chmod(0o700)
            (self.root / name).symlink_to(actual)
            self.tools[name] = (actual, hashlib.sha256(name.encode()).hexdigest())
        self.enterContext(patch.dict(os.environ, PATH=str(self.root), RUSTFLAGS="excluded",
                                    PYTHONPATH="/untrusted", IROHA_PRIVATE_KEY="excluded"))
        self.pins = dict(signer=self.signer, zig_sha256=self.tools["zig"][1],
                         cargo_zigbuild_sha256=self.tools["cargo-zigbuild"][1])

    def test_verified_head_returns_fingerprint_only_after_git_verification(self):
        for fingerprint in (self.signer, "A" * 64, "SHA256:" + "A" * 43):
            responses = [b"optimizations", self.commit.encode(), b"", fingerprint.encode()]
            with patch.object(release, "git", side_effect=responses) as git:
                self.assertEqual(build.signed_head(self.root), (self.commit, fingerprint))
                self.assertEqual(git.call_args_list[-2:], [
                    call(self.root, "verify-commit", self.commit),
                    call(self.root, "show", "--no-patch", "--format=%GF", self.commit),
                ])
        for responses in ([b"other"], [b"optimizations", self.commit.encode(), b"", b"short"],
                          [b"optimizations", self.commit.encode(), release.PrepareError("unsigned")]):
            with patch.object(release, "git", side_effect=responses), self.assertRaises(RuntimeError):
                build.signed_head(self.root)

    def test_unverified_commit_names_the_blocked_revision_before_tool_or_host_access(self):
        responses = [b"optimizations", self.commit.encode(), release.PrepareError("git verify-commit failed")]
        with patch.object(release, "git", side_effect=responses), \
             self.assertRaisesRegex(release.PrepareError, "signature on a{12}.*git verify-commit HEAD"):
            build.signed_head(self.root)

    def test_discovers_real_tool_paths_and_never_runs_unapproved_tools(self):
        with patch.object(subprocess, "run") as run:
            self.assertEqual(build.inspect_build_tools(), self.tools)
            (self.root / "cargo-zigbuild").unlink()
            with self.assertRaisesRegex(RuntimeError, "cargo-zigbuild"):
                build.inspect_build_tools()
            run.assert_not_called()

    def test_approval_mismatch_stops_before_prepare(self):
        with patch.object(build, "signed_head", return_value=(self.commit, self.signer)), \
             patch.object(subprocess, "run") as run:
            for field in ("commit", *self.pins):
                with self.subTest(field=field), self.assertRaises(RuntimeError):
                    build.build_release(self.root, self.output, **(self.pins | {field: "wrong"}))
            run.assert_not_called()

    def capture(self, change=None):
        source = self.root / "target/source"
        cargo = release.build_command(source, self.root / "target", "/usr/bin/cargo", release.TARGET)
        base = dict(commit=self.commit, signer_fingerprint=self.signer, profile="release",
                    source_unchanged=True, toolchain_unchanged=True, target=release.TARGET,
                    command=cargo, source_root=str(source),
                    tools=[release.verify_tool(*tool) for tool in self.tools.values()])
        rows = []
        directory = self.output / "attempts/000005/bin"
        directory.mkdir(mode=0o700, parents=True)
        self.addCleanup(directory.chmod, 0o700)
        for name, package in release.BINARIES:
            path = directory / name
            raw = b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x03\x00\x3e\x00" + bytes(44) + name.encode()
            path.write_bytes(raw)
            path.chmod(0o500)
            rows.append(dict(name=name, package=package, path=str(path), size=len(raw),
                             sha256=hashlib.sha256(raw).hexdigest()))
        if change:
            change(base, rows)
        directory.chmod(0o500)
        release.write_record(self.output / "request.json", dict(
            base, schema=release.SESSION_SCHEMA, repo_root=str(self.root), target_dir=str(self.root / "target")))
        release.write_record(self.output / "result.json", dict(
            base, attempt="attempts/000005", timings_seconds={}, artifacts=rows))
        return directory

    def test_prepare_uses_pins_sanitizes_environment_and_returns_completed_attempt(self):
        directory = self.capture()
        with patch.object(build, "signed_head", return_value=(self.commit, self.signer)), \
             patch.object(subprocess, "run") as run:
            result = build.build_release(self.root, self.output, **self.pins)
            run.assert_called_once()
        argv = run.call_args.args[0]
        args = release.parser().parse_args(argv[argv.index("prepare"):])
        self.assertEqual((args.expected_commit, args.expected_signer), (self.commit, self.signer))
        self.assertEqual((args.zig, args.zig_sha256), self.tools["zig"])
        self.assertEqual((args.cargo_zigbuild, args.cargo_zigbuild_sha256), self.tools["cargo-zigbuild"])
        self.assertEqual((args.output_dir, args.target), (self.output, "x86_64-unknown-linux-gnu"))
        self.assertTrue(run.call_args.kwargs["check"])
        self.assertFalse({"RUSTFLAGS", "PYTHONPATH", "IROHA_PRIVATE_KEY"} & run.call_args.kwargs["env"].keys())
        self.assertEqual(result.result, self.output / "result.json")
        self.assertEqual(result.binaries, {name: directory / name for name, _ in release.BINARIES})
        self.assertEqual(result.digests["iroha"], hashlib.sha256((directory / "iroha").read_bytes()).hexdigest())

    def test_failed_producer_cannot_reuse_stale_receipt(self):
        self.capture()
        with patch.object(build, "signed_head", return_value=(self.commit, self.signer)), \
             patch.object(subprocess, "run", side_effect=subprocess.CalledProcessError(1, "prepare")), \
             self.assertRaises(subprocess.CalledProcessError):
            build.build_release(self.root, self.output, **self.pins)

    def test_head_movement_stops_after_prepare(self):
        with patch.object(build, "signed_head", side_effect=[(self.commit, self.signer), ("d" * 40, self.signer)]), \
             patch.object(subprocess, "run"), self.assertRaisesRegex(RuntimeError, "during preparation"):
            build.build_release(self.root, self.output, **self.pins)

    def reject_capture(self, edit, error):
        self.capture(edit)
        with patch.object(build, "signed_head", return_value=(self.commit, self.signer)), \
             patch.object(subprocess, "run"), self.assertRaisesRegex(RuntimeError, error):
            build.build_release(self.root, self.output, **self.pins)

    def test_missing_binary_is_rejected(self):
        self.reject_capture(lambda _, rows: rows.pop(), "incomplete captured binaries")

    def test_substituted_cli_is_rejected(self):
        self.reject_capture(lambda _, rows: rows[1].update(sha256="c" * 64), "artifact changed")

    def test_other_signer_is_rejected(self):
        self.reject_capture(lambda base, _: base.update(signer_fingerprint="A" * 40), "approved release")

    def test_missing_features_are_rejected(self):
        self.reject_capture(lambda base, _: base["command"].remove("--features"), "feature selection")


if __name__ == "__main__":
    unittest.main()
