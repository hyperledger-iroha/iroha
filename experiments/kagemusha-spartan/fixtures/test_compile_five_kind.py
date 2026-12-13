import contextlib
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import compile_five_kind as runner


class CompilerRunnerTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.output = self.root / "public"
        self.stages = []

    def stage(self, crate, name, env):
        self.stages.append((crate, name))
        output = Path(env[runner.TEST_OUTPUT]) if runner.TEST_OUTPUT in env else None
        if name.endswith("::compile_wallet_program_bundle"):
            output.mkdir()
            (output / "program-bundle.norito").touch()
        elif name.endswith("::issue_software_device_fixture_from_public_bundle"):
            self.assertTrue(Path(env[runner.FOUR_BUNDLE]).is_file())
            output.mkdir()
            for file in ("program-bundle.norito", "parameter-manifest.norito", "parameter-signature.bin"):
                (output / file).touch()
        elif name.startswith("host_tests::"):
            self.assertEqual(crate, runner.EXP / "device/runtime")
            self.assertEqual(Path(env[runner.INPUTS[1]]).stat().st_mode & 0o777, 0o700)
        elif name.endswith("::compile_completed_archive_programs_group_four"):
            self.assertTrue(Path(env[runner.INPUTS[2]]).is_dir())
            output.mkdir()
            for file in ("archive-primary.program", "archive-secondary.program"):
                (output / file).touch()
        elif name.endswith("::rederive_four_variable_fixed_point_public_profile"):
            previous = Path(env[runner.INPUTS[3]])
            self.assertEqual(previous.name, "final.round-4.unqualified.norito")
            self.assertTrue(previous.is_file())
            self.assertFalse(previous.samefile(Path(env["KAGEMUSHA_SPARTAN_ARCHIVE_FINAL"])))
            output.write_bytes(b"test inspection")
        else:
            self.assertEqual(name, runner.COMPILER + "fixed_point::compile_five_kind_wallet_program_bundle_group_four")
            output.mkdir()
            # One changing round, the first equality and its confirming round.
            self.write_rounds(output, (b"earlier programs",) + (b"test programs",) * 3)
            (output / "program-bundle.norito").write_bytes(b"test programs")
            (output / "public-program-profile.json").write_bytes(b"test inspection")

    @staticmethod
    def write_rounds(final, tapes):
        for old in final.parent.glob(final.name + ".round-*"):
            old.unlink()
        for n, data in enumerate(tapes, start=1):
            final.with_suffix(f".round-{n}.unqualified.norito").write_bytes(data)
        return final.with_suffix(f".round-{len(tapes)}.unqualified.norito")

    def run_mocked_compiler(self, supplied=(), bundle=None):
        with (patch.dict(os.environ, dict(supplied), clear=True),
              patch.object(runner, "test_case", self.stage),
              patch.object(runner, "export", side_effect=lambda source, out: out.mkdir()),
              patch.object(runner, "check_final") as validated,
              contextlib.redirect_stdout(io.StringIO())):
            runner.compile_five_kind(self.output, bundle)
            validated.assert_called_once()
        self.assertTrue((self.output / "program-bundle.norito").is_file())
        self.assertTrue((self.output / "public-program-profile.json").is_file())
        self.assertFalse(list(self.root.glob(".public-compiler-*")))

    def test_fresh_scope_builds_every_stage(self):
        self.run_mocked_compiler()
        self.assertEqual(len(self.stages), 6)
        self.assertEqual(self.stages[0][1], "full::backend_chain_tests::compile_wallet_program_bundle")

    def test_public_four_kind_bundle_skips_only_first_compiler(self):
        bundle = self.root / "public-four.norito"
        bundle.touch()
        self.run_mocked_compiler(bundle=bundle)
        self.assertEqual(len(self.stages), 5)
        self.assertTrue(self.stages[0][1].endswith("::issue_software_device_fixture_from_public_bundle"))

    def test_prepared_fixture_rechecks_final_compiler(self):
        supplied = {}
        for key in runner.INPUTS:
            path = self.root / key
            path.mkdir()
            supplied[key] = str(path)
        for name in ("archive-primary.program", "archive-secondary.program"):
            (Path(supplied[runner.INPUTS[3]]) / name).touch()
        self.run_mocked_compiler(supplied.items())
        self.assertEqual(len(self.stages), 2)

    def test_recheck_refuses_missing_rounds_aliased_exports_and_substituted_profile(self):
        self.output.mkdir()
        bundle = self.output / "program-bundle.norito"
        bundle.write_bytes(b"final programs")
        (self.output / "public-program-profile.json").write_bytes(b"compiler profile")
        last = self.output.with_suffix(".round-3.unqualified.norito")
        last.hardlink_to(bundle)
        with self.assertRaisesRegex(ValueError, "missing consecutive"):
            runner.recheck_fixed_point(self.output, {})
        for n in (1, 2):
            self.output.with_suffix(f".round-{n}.unqualified.norito").write_bytes(bundle.read_bytes())
        with self.assertRaisesRegex(ValueError, "aliases"):
            runner.recheck_fixed_point(self.output, {})
        last.unlink()
        last.write_bytes(bundle.read_bytes())
        def changed_profile(crate, name, env):
            self.assertEqual(Path(env[runner.INPUTS[3]]), last)
            Path(env[runner.TEST_OUTPUT]).write_bytes(b"substituted profile")
        with (patch.object(runner, "test_case", changed_profile),
              self.assertRaisesRegex(ValueError, "independently derived")):
            runner.recheck_fixed_point(self.output, {})

    def test_recheck_needs_exactly_three_identical_final_rounds(self):
        self.output.mkdir()
        (self.output / "program-bundle.norito").write_bytes(b"F")
        def reached(crate, name, env):
            raise LookupError("rederive")
        for tapes, accepted in (
                ((b"A", b"F", b"F", b"F"), True),
                ((b"F", b"F", b"F"), True),
                ((b"A", b"B", b"F", b"F", b"F"), True),
                ((b"A", b"F", b"F"), False),   # the first equal pair, unconfirmed
                ((b"F", b"F"), False),
                ((b"F",) * 4, False),
                ((b"A", b"A", b"F", b"F", b"F"), False),
                ((b"A", b"F", b"F", b"G"), False)):
            self.write_rounds(self.output, tapes)
            with patch.object(runner, "test_case", reached), self.subTest(tapes=tapes):
                with self.assertRaisesRegex(LookupError if accepted else ValueError,
                                            "rederive" if accepted else "exactly three identical"):
                    runner.recheck_fixed_point(self.output, {})

    def test_existing_output_and_partial_fixture_fail_before_cargo(self):
        with patch.dict(os.environ, {runner.INPUTS[0]: str(self.root)}, clear=True):
            with self.assertRaisesRegex(ValueError, "incomplete precomputed"):
                runner.compile_five_kind(self.output, None)
        self.output.mkdir()
        with self.assertRaisesRegex(ValueError, "new directory"):
            runner.compile_five_kind(self.output, None)

    def test_cargo_success_with_zero_selected_cases_refuses(self):
        class EmptyResult:
            stdout = ["test result: ok. 0 passed; 0 failed; 0 ignored\n"]

            def wait(self):
                return 0

        with (patch.object(runner.subprocess, "Popen",
                           return_value=contextlib.nullcontext(EmptyResult())) as cargo,
              contextlib.redirect_stdout(io.StringIO()),
              self.assertRaisesRegex(ValueError, "one passing test")):
            runner.test_case(runner.EXP, "exact::case", {})
        cmd = cargo.call_args.args[0]
        self.assertEqual(cmd[:3], [str(runner.REPO / "scripts/cargo_fast.sh"), "--", "test"])
        self.assertEqual(cargo.call_args.kwargs["cwd"], runner.REPO)
        self.assertIn("--locked", cmd)
        self.assertIn("--offline", cmd)
        self.assertIn("--release", cmd)
        self.assertIn("--exact", cmd)
        self.assertIn("--ignored", cmd)
        self.assertEqual(cmd[cmd.index("--target-dir") + 1], str(runner.EXP / "target"))


if __name__ == "__main__":
    unittest.main()
