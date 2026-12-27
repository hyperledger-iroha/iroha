"""Controls for exact, whole-binary node test execution and coverage receipts."""

import contextlib
import copy
import importlib.util
import io
import os
import shutil
import subprocess
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

MODULE = Path(__file__).resolve().parents[2] / "ci" / "node_test_archives.py"
SPEC = importlib.util.spec_from_file_location("node_archives", MODULE)
ci = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ci)


class NodeTestArchives(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.helper = self.root / "fixture"
        self.helper.write_text("original helper")
        self.runnable = {"case": "ok", "later": "ignored"}
        self.suites = {}
        self.results = {}
        for binary, package, kind, group, cases in [
            ("iroha_core", "iroha_core", "lib", "core", self.runnable),
            ("iroha_torii::endpoint", "iroha_torii", "test", "torii", {"endpoint": "ok"}),
            ("cli::bin/tool", "cli", "bin", "other", {}),
        ]:
            path = self.root / binary.replace(":", "_").replace("/", "_")
            env = {"CARGO_PKG_NAME": package, "CARGO_BIN_EXE_fixture": str(self.helper)}
            self.suites[binary] = {"kind": kind, "package": package, "group": group,
                                    "cwd": str(self.root), "path": str(path), "env": env, "build_env": {}, "cases": cases}
            self.write_program(binary, cases)
            self.results[binary] = {"binary": binary, "sha256": ci.digest(path), "cases": cases}

    def write_program(self, binary, cases, *, status=0, summary=True, extra="", write_log=True, extra_summary=False, display=None):
        suite = self.suites[binary]
        path = Path(suite["path"])
        output = [f"test {name} ... {state}" for name, state in cases.items()]
        records = [f"{state} {name}" for name, state in cases.items()]
        if extra:
            records.append(extra)
        if summary:
            ignored = sum(state == "ignored" for state in cases.values())
            output.append(f"test result: ok. {len(cases)-ignored} passed; 0 failed; {ignored} ignored; "
                          "0 measured; 0 filtered out; finished in 0.01s")
            if display is not None:
                output[-1] = display(output[-1])
            if extra_summary:
                output.append(output[-1])
        path.write_text(
            "#!/usr/bin/env python3\nfrom pathlib import Path\nimport os, sys\n"
            f"assert Path.cwd() == Path({str(self.root)!r})\n"
            "if not Path(os.environ['CARGO_BIN_EXE_fixture']).is_file(): sys.exit(94)\n"
            "assert Path(os.environ['CARGO_BIN_EXE_fixture']).read_text() == 'original helper'\n"
            f"assert os.environ['CARGO_PKG_NAME'] == {suite['package']!r}\n"
            "assert sys.argv[1] == '--logfile' and len(sys.argv) == 3\n"
            f"if {write_log!r}: Path(sys.argv[2]).write_text({chr(10).join(records)!r})\n"
            f"print({chr(10).join(output)!r}); sys.exit({status})\n"
        )
        path.chmod(0o755)
        suite["sha256"] = ci.digest(path)

    def make_receipts(self):
        manifest = {"suites": self.suites, "order": list(self.suites), "packages": ["iroha_core", "iroha_torii", "cli"],
                    "archives": dict.fromkeys(ci.GROUPS, "a" * 64)}
        complete = self.root / "complete.json"
        ci.save(complete, manifest)
        for binary, suite in self.suites.items():
            g = suite["group"]
            ci.save(self.root / f"receipt-{g}.json",
                    {"group": g, "complete": ci.digest(complete), "results": [self.results[binary]]})

    def test_native_results_preserve_working_directory_helper_and_ignored_cases(self):
        with contextlib.redirect_stdout(io.StringIO()):
            for binary, suite in self.suites.items():
                self.assertEqual(ci.run_harness(binary, suite), self.results[binary])
        self.helper.unlink()
        with self.assertRaises(ValueError), contextlib.redirect_stdout(io.StringIO()):
            ci.run_harness("iroha_core", self.suites["iroha_core"])

    def test_failed_missing_duplicate_extra_ignored_and_zero_results(self):
        for kwargs, cases in [
            ({"status": 1}, self.runnable),
            ({}, {"case": "ok"}),
            ({}, {**self.runnable, "unplanned": "ok"}),
            ({}, {**self.runnable, "later": "ok"}),
            ({"extra": "ok case"}, self.runnable),
            ({"extra": "ok additional"}, self.runnable),
            ({"extra": "ignored: wrong reason ghost"}, self.runnable),
            ({"extra_summary": True}, self.runnable),
            ({"display": lambda s: s + s[s.find(". "):]}, self.runnable),
            ({"display": lambda s: s.replace("ok.", "FAILED.")}, self.runnable),
            ({"display": lambda s: s.replace("ok.", "none.")}, self.runnable),
            ({"display": lambda s: s.replace("0 failed", "1 failed")}, self.runnable),
            ({"display": lambda s: s.replace("0 filtered out", "1 filtered out")}, self.runnable),
            ({"write_log": False}, {}),
            ({"summary": False}, {}),
        ]:
            binary = "iroha_core" if cases else "cli::bin/tool"
            with self.subTest(kwargs=kwargs, cases=cases):
                self.write_program(binary, cases, **kwargs)
                with self.assertRaises(ValueError), contextlib.redirect_stdout(io.StringIO()):
                    ci.run_harness(binary, self.suites[binary])

    def test_native_summary_keeps_its_three_chunks_across_concurrent_stdout(self):
        def interleaved(summary):
            return ("product trace " + summary.replace("result: ok.", "result: TRACE\nokMORE TRACE.")
                    .replace("filtered out;", "filtered outTRACE\n;"))

        self.write_program("iroha_core", self.runnable, display=interleaved)
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(ci.run_harness("iroha_core", self.suites["iroha_core"])["cases"], self.runnable)

    def test_nested_sample_archive_uses_only_the_captured_cargo_output(self):
        import tomllib

        with contextlib.chdir(self.root):
            ci.OUTPUT.mkdir(parents=True)
            self.assertEqual(ci.sample_archive_args(self.suites), [])
            out = self.root / "target/debug/build/iroha_test_samples-1234/out"
            (out / "ivm/samples").mkdir(parents=True)
            (out.parent.parent / "iroha_test_samples-stale/out/ivm").mkdir(parents=True)
            self.suites["iroha_test_samples"] = {"env": {"OUT_DIR": str(out)}}
            flag, value = ci.sample_archive_args(self.suites)
            self.assertEqual(flag, "--tool-config-file")
            tool, path = value.split(":", 1)
            self.assertEqual(tool, "iroha")
            include = tomllib.loads(Path(path).read_text())["profile"]["default"]["archive"]["include"]
            self.assertEqual(include, [{"path": "debug/build/iroha_test_samples-1234/out/ivm",
                                        "relative-to": "target", "depth": 2, "on-missing": "error"}])
            (out / "ivm").rename(out / "absent")
            with self.assertRaises(FileNotFoundError):
                ci.sample_archive_args(self.suites)

    def test_cargo_invocations_must_match_each_native_harness(self):
        launches = [{key: suite[key] for key in ("path", "cwd", "env")} for suite in self.suites.values()]
        self.assertEqual(ci.bind_invocations(self.suites, launches), list(self.suites))
        for invalid in (launches[:-1], launches + launches[:1], [{**launches[0], "path": "/wrong"}] + launches[1:],
                        [{**launches[0], "cwd": "/wrong"}] + launches[1:]):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                ci.bind_invocations(copy.deepcopy(self.suites), invalid)

    def test_coverage_rejects_missing_duplicate_extra_stale_and_unsuccessful_receipts(self):
        self.make_receipts()
        with contextlib.redirect_stdout(io.StringIO()):
            ci.verify(self.root)
        path = self.root / "receipt-other.json"
        good = ci.load(path)
        for bad in (None, {**good, "results": []}, {**good, "results": good["results"] * 2},
                    {**good, "results": [self.results["iroha_core"]]}, {**good, "complete": "stale"},
                    {**good, "results": [{**good["results"][0], "cases": {"ghost": "FAILED"}}]}):
            if bad is None:
                path.unlink()
            else:
                ci.save(path, bad)
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                ci.verify(self.root)
        ci.save(path, good)
        ci.save(self.root / "receipt-extra.json", good)
        with self.assertRaises(ValueError):
            ci.verify(self.root)

    def test_capture_preserves_package_build_environment_and_only_exported_runtime_values(self):
        path = self.suites["iroha_core"]["path"]
        record = self.root / "capture.jsonl"
        ci.save(record.with_suffix(".env.json"), {path: {"DERIVED_VALUE": "from-build-script"}})
        env = {"CARGO_PKG_NAME": "iroha_core", "DERIVED_VALUE": "from-build-script", "UNRELATED": "not exported"}
        with patch.dict(os.environ, env, clear=True):
            ci.capture(record, [path])
        self.assertEqual(ci.load(record)["env"], {"CARGO_PKG_NAME": "iroha_core", "DERIVED_VALUE": "from-build-script"})
        with patch.dict(os.environ, {**env, "DERIVED_VALUE": "stale"}, clear=True), self.assertRaises(ValueError):
            ci.capture(record, [path])

    @unittest.skipUnless(shutil.which("rustc"), "the native libtest control needs rustc")
    def test_empty_native_libtest_requires_its_real_empty_log_and_summary(self):
        source = self.root / "empty.rs"
        source.write_text("//! Native binary without test cases.\n")
        binary = "cli::bin/tool"
        suite = self.suites[binary]
        subprocess.run(["rustc", "--test", source, "-o", suite["path"]], check=True)
        suite["sha256"] = ci.digest(Path(suite["path"]))
        output = io.StringIO()
        with contextlib.redirect_stdout(output):
            self.assertEqual(ci.run_harness(binary, suite)["cases"], {})
        self.assertIn("0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;", output.getvalue())

    @unittest.skipUnless(shutil.which("rustc"), "the native libtest control needs rustc")
    def test_real_libtest_launches_its_original_cargo_helper(self):
        # Compile the helper path into the harness, as Kagami and Torii do on Linux.
        helper = self.root / "cargo_helper"
        helper.write_text("#!/bin/sh\nprintf 'real helper'\n")
        helper.chmod(0o755)
        source = self.root / "case.rs"
        source.write_text(
            '#[test] fn case() {\n'
            '  assert_eq!(std::env::current_dir().unwrap(), std::path::Path::new(env!("CARGO_MANIFEST_DIR")));\n'
            '  let helper = env!("CARGO_BIN_EXE_fixture");\n'
            '  assert_eq!(std::env::var("CARGO_BIN_EXE_fixture").unwrap(), helper);\n'
            '  assert_eq!(std::process::Command::new(helper).output().unwrap().stdout, b"real helper");\n'
            '  use std::io::Write as _;\n'
            '  let writer = std::thread::spawn(|| std::io::stdout().write_all(b"native trace on stdout ").unwrap());\n'
            '  writer.join().unwrap();\n'
            '}\n#[test] #[ignore = "expensive on this machine"] fn later() { panic!("not runnable"); }\n'
            '#[test] #[should_panic(expected = "intentional")] fn expected_panic() { panic!("intentional"); }\n'
        )
        suite = self.suites["iroha_core"]
        suite["cases"] = {**self.runnable, "expected_panic": "ok"}
        suite["env"].update(CARGO_MANIFEST_DIR=str(self.root), CARGO_BIN_EXE_fixture=str(helper))
        subprocess.run(["rustc", "--test", source, "-o", suite["path"]], env={**os.environ, **suite["env"]}, check=True)
        suite["sha256"] = ci.digest(Path(suite["path"]))
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(ci.run_harness("iroha_core", suite)["cases"], suite["cases"])
        helper.unlink()
        with self.assertRaises(ValueError), contextlib.redirect_stdout(io.StringIO()):
            ci.run_harness("iroha_core", suite)

    def test_inventory_and_executable_identity_fail_closed(self):
        ci_suite = {"status": "listed", "kind": "lib", "package-name": "iroha_core", "binary-id": "iroha_core",
                    "package-id": "pid", "binary-path": "/binary", "cwd": "/source", "testcases": {"case": {
                        "ignored": False, "kind": "test", "filter-match": {"status": "matches"}}}}
        data = {"test-count": 1, "rust-suites": {"iroha_core": ci_suite}, "rust-build-meta": {"build-script-info": {}}}
        self.assertEqual(ci.inventory(data, ["iroha_core"])["iroha_core"]["cases"], {"case": "ok"})
        ci_suite["testcases"]["case"]["filter-match"] = {"status": "mismatch", "reason": "partition"}
        with self.assertRaises(ValueError):
            ci.inventory(data, ["iroha_core"])
        ci_suite["testcases"] = {}
        with self.assertRaises(ValueError):
            ci.inventory(data, ["iroha_core"])
        suite = self.suites["iroha_core"]
        Path(suite["path"]).write_text("#!/bin/sh\nexit 0\n")
        with self.assertRaises(ValueError):
            ci.run_harness("iroha_core", suite)


if __name__ == "__main__":
    unittest.main()
