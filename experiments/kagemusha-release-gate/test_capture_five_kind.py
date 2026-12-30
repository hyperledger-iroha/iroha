"""Offline capture tests with the adapter's tiny, synthetic Norito tapes."""
import contextlib
import io
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import unittest
from unittest.mock import patch

import capture_five_kind as capture
import test_five_kind_evidence as fixture

fk = capture.evidence
compiler = capture.compiler


class Capture(fixture.Fixture):
    def setUp(self):
        super().setUp()
        self.run_path = self.tmp / "private"
        self.source_id = {"sourceCommit": self.commit, "sourceTree": self.tree_id}
        self.enterContext(patch.object(fk, "CHECKOUT", self.tree))
        self.enterContext(patch.object(compiler, "REPO", self.tree))
        self.enterContext(patch.object(compiler, "EXP", self.tree / fk.EXPERIMENT))

    def test_capture_through_real_adapter_and_refuse_tampering(self):
        # Only the expensive compiler invocations and software-device export
        # are substituted. Each stage still runs in its own process.
        image = self.tmp / "fixture"
        image.write_text(f"#!{sys.executable}\n" + """
from pathlib import Path
import os, shutil, sys
name = sys.argv[1]
assert sys.argv[2:] == ["--exact", "--ignored", "--nocapture"]
assert "KAGEMUSHA_SPARTAN_HOST_LAUNCH" not in os.environ
assert "KAGEMUSHA_SPARTAN_QUALIFICATION_WORLD_INSTALL" not in os.environ
assert "KAGEMUSHA_SPARTAN_EXISTING_FIXTURE_MANIFEST" not in os.environ
assert "ZKS_REFUSE" not in os.environ
root = Path(__file__).parent
staged = root / "run"
out = Path(os.environ.get("KAGEMUSHA_SPARTAN_TEST_OUTPUT", "."))
if name.endswith("::compile_wallet_program_bundle"):
    out.mkdir()
    (out / "program-bundle.norito").touch()
elif name.endswith("::issue_software_device_fixture_from_public_bundle"):
    shutil.copytree(root / "sealed/software-device", out)
elif name.startswith("host_tests::"):
    shutil.copytree(root / "sealed/wallet", os.environ["KAGEMUSHA_SPARTAN_DEVICE_ROOT"],
                    dirs_exist_ok=True)
elif name.endswith("::compile_completed_archive_programs_group_four"):
    shutil.copytree(staged / "archive-seeds", out)
elif name.endswith("::compile_five_kind_wallet_program_bundle_group_four"):
    shutil.copytree(staged / "final", out)
    for p in staged.glob("final.round-*"):
        shutil.copyfile(p, out.parent / p.name)
    print((staged / "five.log").read_text())
    sys.exit()
elif name.endswith("::rederive_four_variable_fixed_point_public_profile"):
    shutil.copyfile(staged / "independent-profile.json", out)
    print((staged / "rederive.log").read_text())
    sys.exit()
else:
    raise ValueError(name)
print("test result: ok. 1 passed; 0 failed; 0 ignored")
""")
        image.chmod(0o700)
        # Keep test-only binaries and fake metadata outside the compared tree.
        (compiler.EXP / "device/runtime").mkdir(parents=True)
        (self.repo / fk.EXPERIMENT / "device/runtime").mkdir(parents=True)
        for directory in (self.tree, self.repo):
            (directory / fk.EXPERIMENT / "device/runtime/Cargo.toml").write_text("[workspace]\n")
        fixture.git(self.repo, "add", "-A")
        fixture.git(self.repo, "commit", "-q", "-m", "device crate")
        self.commit = fixture.git(self.repo, "rev-parse", "HEAD")
        run = subprocess.run

        def dispatch(argv, **kw):
            if argv[:2] == ["cargo", "metadata"]:
                self.assertIn("--locked", argv)
                self.assertIn("--offline", argv)
                return subprocess.CompletedProcess(argv, 0)
            return run(argv, **kw)

        def export(wallet, dest):
            shutil.copytree(self.receipt_path.parent / "originals", dest)

        with (patch.dict(os.environ, {"KAGEMUSHA_SPARTAN_HOST_LAUNCH": "3",
                                     "KAGEMUSHA_SPARTAN_QUALIFICATION_WORLD_INSTALL": "/stale/world",
                                     "KAGEMUSHA_SPARTAN_EXISTING_FIXTURE_MANIFEST": "/stale/manifest",
                                     "ZKS_REFUSE": "1"}),
              patch.object(capture, "build_image", return_value=(image, fk.sha256_file(image))),
              patch.object(compiler, "export", export),
              patch.object(subprocess, "run", side_effect=dispatch),
              contextlib.redirect_stdout(io.StringIO())):
            capture.capture(self.repo, self.commit, "optimizations", self.run_path)
        self.assertEqual(self.run_path.stat().st_mode & 0o777, 0o700)
        data = self.run_path / "evidence.json"
        doc = json.loads(data.read_text())
        self.assertEqual(self.source(doc, "producing run")["outcome"], "attested")
        self.assertEqual(self.source(doc, "compiler input record")["outcome"], "attested")
        self.assertEqual(self.source(doc, "authenticated originals receipt")["outcome"], "verified")
        self.assertEqual(len(fk.round_paths(self.run_path / "final")), 4)
        self.assertNotIn("authority", doc)
        self.assertEqual(fixture.quiet_main(["verify", str(data)]), 0)
        (self.run_path / "archive-seeds/archive-primary.program").write_bytes(b"changed")
        self.assertNotEqual(fixture.quiet_main(["verify", str(data)]), 0)

    def test_check_only_and_stale_lock_stop_before_build_or_output(self):
        run = subprocess.run
        calls = []

        def dispatch(argv, **kw):
            if argv[:2] == ["cargo", "metadata"]:
                calls.append(argv[argv.index("--manifest-path") + 1])
                if len(calls) == 4:
                    raise subprocess.CalledProcessError(101, argv)
                return subprocess.CompletedProcess(argv, 0)
            return run(argv, **kw)

        with (patch.object(subprocess, "run", side_effect=dispatch),
              patch.object(capture, "build_image") as build,
              contextlib.redirect_stdout(io.StringIO())):
            capture.capture(self.repo, self.commit, "optimizations", None)
            self.assertEqual(calls, [str(compiler.EXP / "Cargo.toml"),
                                     str(compiler.EXP / "device/runtime/Cargo.toml")])
            with self.assertRaises(subprocess.CalledProcessError):
                capture.capture(self.repo, self.commit, "optimizations", self.run_path)
            self.assertFalse(self.run_path.exists())
            build.assert_not_called()

    def test_refuses_changed_export_before_cargo(self):
        (self.tree / fk.RUNNER_SOURCE).write_text("changed")
        with self.assertRaisesRegex(ValueError, "differing_paths"):
            capture.capture(self.repo, self.commit, "optimizations", self.run_path)
        self.assertFalse(self.run_path.exists())

    def test_image_must_be_the_one_test_artifact_for_the_crate(self):
        binary = compiler.EXP / "target/test-lib"
        binary.touch()
        log = self.tmp / "cargo.log"
        event = {"reason": "compiler-artifact", "manifest_path": str(compiler.EXP / "Cargo.toml"),
                 "profile": {"test": True}, "executable": str(binary)}

        def emit(cmd, **kw):
            for flag in ("--release", "--locked", "--offline", "--lib", "--no-run"):
                self.assertIn(flag, cmd)
            kw["stdout"].write(b"[cargo-fast] repo=...\n")
            kw["stdout"].write((json.dumps(event) + "\n").encode())

        with patch.object(subprocess, "run", side_effect=emit):
            self.assertEqual(capture.build_image(compiler.EXP, log, {}),
                             (binary, fk.sha256_file(binary)))
            event["manifest_path"] = "unrelated"
            with self.assertRaisesRegex(ValueError, "exactly one"):
                capture.build_image(compiler.EXP, self.tmp / "other.log", {})

    def test_zero_tests_and_image_replacement_never_pass(self):
        image = self.tmp / "no-tests"
        image.write_text("#!/bin/sh\necho 'test result: ok. 0 passed; 0 failed;'\n")
        image.chmod(0o700)
        stages = capture.Stages(self.tmp, self.source_id, {compiler.EXP: (image, fk.sha256_file(image))})
        with self.assertRaisesRegex(ValueError, "one passing test"):
            stages(compiler.EXP, "zero", {compiler.TEST_OUTPUT: str(self.final)})
        self.assertFalse(json.loads((self.tmp / "zero.json").read_text())["passed"])
        image.write_text("changed")
        with self.assertRaisesRegex(ValueError, "image changed"):
            stages(compiler.EXP, "again", {})

    def test_final_must_be_separate_and_match_last_round(self):
        bundle = self.final / "program-bundle.norito"
        bundle.write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "byte-identical"):
            capture.run_result(self.final, self.source_id)
        bundle.unlink()
        bundle.hardlink_to(self.last_round())
        with self.assertRaisesRegex(ValueError, "separate"):
            capture.run_result(self.final, self.source_id)

    def test_receipt_rejects_symlinks(self):
        (self.seeds / "link").symlink_to(self.last_round())
        with self.assertRaisesRegex(ValueError, "unexpected fixture entry"):
            capture.inventory(self.seeds)


if __name__ == "__main__":
    unittest.main()
