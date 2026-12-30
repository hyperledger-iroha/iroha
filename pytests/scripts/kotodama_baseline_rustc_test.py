"""Cross-revision controls for the authenticated historical benchmark fixtures."""

import hashlib
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

SCRIPTS = Path(__file__).resolve().parents[2] / "scripts"
sys.path.insert(0, str(SCRIPTS))
import check_kotodama_perf as perf
import kotodama_baseline_rustc as wrapper


def digest(data):
    return hashlib.sha256(data).hexdigest()


class FrozenQueryCompilerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        parent = Path(temp.name).resolve()
        self.root = parent / "checkout"
        self.query = self.root / wrapper.QUERY_SOURCE
        self.query.parent.mkdir(parents=True)
        self.package = self.query.parent.parent
        self.lib = self.package / "src/lib.rs"
        self.lib.parent.mkdir()
        self.lib.write_text("fn main() {}")
        self.query.write_text("fn main() { /* original */ }")
        self.external = parent / "fixture.rs"
        self.external.write_text("fn main() { /* grant */ }")
        lock = self.root / "Cargo.lock"
        lock.write_bytes(b"version = 4\n")
        git = ["git", "-C", str(self.root)]
        subprocess.run([*git, "init", "-q"], check=True)
        subprocess.run([*git, "add", "."], check=True)
        subprocess.run(
            [*git, "-c", "user.name=Kotodama test", "-c", "user.email=test@example.invalid",
             "commit", "-qm", "frozen query fixture"],
            check=True,
        )
        self.rev = perf._git_head(self.root)
        for patch in (
            mock.patch.object(perf, "QUERY_BASELINE_SHA", self.rev),
            mock.patch.object(perf, "QUERY_BASELINE_CARGO_LOCK_SHA256", digest(lock.read_bytes())),
            mock.patch.object(wrapper, "ORIGINAL_QUERY_SHA256", digest(self.query.read_bytes())),
            mock.patch.object(wrapper, "EFFECTIVE_QUERY_SHA256", digest(self.external.read_bytes())),
            mock.patch.dict(os.environ, KOTODAMA_BASELINE_ROOT=str(self.root),
                            CARGO_MANIFEST_DIR=str(self.package),
                            KOTODAMA_BASELINE_QUERY_FIXTURE=str(self.external)),
            mock.patch("subprocess.check_output", return_value="rustc 1.99.1"),
        ):
            patch.start()
            self.addCleanup(patch.stop)
        self.query_args = ["--crate-name", "queries", "--cfg", "test", str(self.query)]
        self.lib_args = ["--crate-name", "iroha_core", "--crate-type", "lib", str(self.lib)]

    def test_only_query_checkout_and_query_lane_accept_fixture_or_dependency_adjustment(self):
        self.assertEqual(wrapper.compiler_args("rustc", self.query_args)[-1], str(self.external))
        self.assertEqual(wrapper.compiler_args("rustc", self.lib_args),
                         [*self.lib_args, wrapper.WARNINGS["iroha_core", "lib"]])
        with mock.patch.object(perf, "QUERY_BASELINE_SHA", perf.BASELINE_SHA):
            for args in (self.query_args, self.lib_args):
                with self.subTest(args=args), self.assertRaisesRegex(perf.GateError, "revision mismatch"):
                    wrapper.compiler_args("rustc", args)
        del os.environ["KOTODAMA_BASELINE_QUERY_FIXTURE"]
        with self.assertRaisesRegex(SystemExit, "requires the authenticated query fixture"):
            wrapper.compiler_args("rustc", self.query_args)
        with self.assertRaisesRegex(SystemExit, "revision mismatch"):
            wrapper.compiler_args("rustc", self.lib_args)

    def test_query_lane_authenticates_lock_and_original_file_before_all_adjustments(self):
        for args in (self.query_args, self.lib_args):
            with (
                self.subTest(args=args),
                mock.patch.object(perf, "QUERY_BASELINE_CARGO_LOCK_SHA256", "0" * 64),
                self.assertRaisesRegex(perf.GateError, "lock digest mismatch"),
            ):
                wrapper.compiler_args("rustc", args)
            with (
                self.subTest(args=args),
                mock.patch.object(wrapper, "ORIGINAL_QUERY_SHA256", "0" * 64),
                self.assertRaisesRegex(SystemExit, "original query fixture mismatch"),
            ):
                wrapper.compiler_args("rustc", args)
        self.lib.write_text("fn main() { /* modified dependency */ }")
        with self.assertRaisesRegex(perf.GateError, "source drift"):
            wrapper.compiler_args("rustc", self.query_args)

    def test_query_dependency_rejects_tampered_input_and_indirect_external_path(self):
        alias = self.external.with_name("alias.rs")
        alias.symlink_to(self.external)
        with (
            mock.patch.dict(os.environ, KOTODAMA_BASELINE_QUERY_FIXTURE=str(alias)),
            self.assertRaisesRegex(SystemExit, "outside the checkout"),
        ):
            wrapper.compiler_args("rustc", self.lib_args)
        self.external.write_bytes(b"changed fixture")
        with self.assertRaisesRegex(SystemExit, "effective query fixture mismatch"):
            wrapper.compiler_args("rustc", self.lib_args)


class FrozenErasureCompilerTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.parent = Path(temp.name).resolve()
        self.root = self.parent / "reference"
        self.source = self.root / wrapper.ERASURE_SOURCE
        self.source.parent.mkdir(parents=True)
        self.external = self.parent / "effective bench.rs"
        self.destructor = self.root / "crates/ivm/src/memory/private_disposal.rs"
        self.destructor.parent.mkdir(parents=True)
        self.destructor.write_bytes((perf.REPOSITORY_ROOT / self.destructor.relative_to(self.root)).read_bytes())
        raw = perf.IVM_BENCHMARK_SOURCE.read_bytes()
        returned = b"std::hint::black_box(dirty.register(10));\n                template\n"
        self.assertEqual(raw.count(returned), 1)
        original = raw.replace(returned, b"std::hint::black_box(dirty.register(10));\n")
        self.source.write_bytes(original)
        self.enterContext(mock.patch.object(perf, "_authenticated_baseline_root", return_value=self.root))
        self.enterContext(mock.patch.object(perf, "ERASURE_ORIGINAL_BENCH_SHA256", digest(original)))
        self.enterContext(mock.patch.object(perf, "ERASURE_EFFECTIVE_BENCH_SHA256", digest(raw)))
        self.enterContext(mock.patch.dict(os.environ, {
            "KOTODAMA_BASELINE_ROOT": str(self.root),
            "KOTODAMA_ERASURE_BENCH_FIXTURE": str(self.external),
            "CARGO_MANIFEST_DIR": str(self.source.parents[1]),
        }))
        self.args = ["--crate-name", "bench_kotodama", "--cfg", "test", str(self.source)]

    def test_exact_criterion_setup_and_destruction_and_full_backing_are_required(self):
        self.assertEqual(perf.validate_erasure_baseline_provenance(self.root), perf.IVM_BENCHMARK_SOURCE.read_bytes())
        candidate = self.parent / "candidate.rs"
        for old, new in [
            ("std::hint::black_box(dirty.register(10));", "std::hint::black_box(dirty.remaining_gas());"),
            ("let mut ready = IVM::new(u64::MAX);", "let mut ready = IVM::new(1);"),
            ("                template\n", "                drop(template);\n"),
        ]:
            candidate.write_text(perf.IVM_BENCHMARK_SOURCE.read_text().replace(old, new))
            with self.subTest(change=new), self.assertRaisesRegex(perf.GateError, "setup, timed work or destruction"):
                perf.validate_erasure_baseline_provenance(self.root, candidate)
        self.destructor.write_text("// altered disposal\n")
        with self.assertRaisesRegex(perf.GateError, "image destructor"):
            perf.validate_erasure_baseline_provenance(self.root)

    def test_erasure_wrapper_exact_input_and_create_only_output(self):
        wrapper.erasure_fixture(self.root, self.external, create=True)
        with self.assertRaises(FileExistsError):
            wrapper.erasure_fixture(self.root, self.external, create=True)
        with self.assertRaisesRegex(SystemExit, "outside the checkout"):
            wrapper.erasure_fixture(self.root, self.source, create=True)
        with mock.patch.object(subprocess, "check_output", return_value="rustc 1.99.1 (test)"):
            self.assertEqual(wrapper.compiler_args("rustc", self.args), [*self.args[:-1], str(self.external)])
            self.assertEqual(wrapper.compiler_args("rustc", ["--version"]), ["--version"])
            with self.assertRaisesRegex(SystemExit, "compiler input"):
                wrapper.compiler_args("rustc", [*self.args[:2], "--test", str(self.source)])
            with mock.patch.dict(os.environ, KOTODAMA_BASELINE_QUERY_FIXTURE=str(self.external)):
                with self.assertRaisesRegex(SystemExit, "unexpected query fixture"):
                    wrapper.compiler_args("rustc", self.args)
            self.external.write_bytes(b"wrong source")
            with self.assertRaisesRegex(SystemExit, "fixture mismatch"):
                wrapper.compiler_args("rustc", self.args)

    def test_erasure_telemetry_warning_requires_the_original_proc_macro(self):
        wrapper.erasure_fixture(self.root, self.external, create=True)
        source = self.root / wrapper.ERASURE_TELEMETRY_SOURCE
        source.parent.mkdir(parents=True)
        source.write_text("pub fn original_macro() {}")
        package = source.parents[1]
        manifest = package / "Cargo.toml"
        manifest.write_text('[lib]\nproc-macro = true\n')
        args = ["--crate-name", "iroha_telemetry_derive", "--crate-type", "proc-macro", str(source)]
        with (
            mock.patch.dict(os.environ, CARGO_MANIFEST_DIR=str(package)),
            mock.patch.object(subprocess, "check_output", return_value="rustc 1.99.1"),
            mock.patch.object(wrapper, "ERASURE_TELEMETRY_SHA256", digest(source.read_bytes())),
            mock.patch.object(wrapper, "ERASURE_TELEMETRY_MANIFEST_SHA256", digest(manifest.read_bytes())),
        ):
            self.assertEqual(wrapper.compiler_args("rustc", args),
                             [*args, "-Wsemicolon-in-expressions-from-non-local-macros"])
            for other in (
                [*args[:3], "lib", str(source)],
                ["--crate-name", "ivm", *args[2:]],
            ):
                self.assertEqual(wrapper.compiler_args("rustc", other), other)
            with mock.patch.object(subprocess, "check_output", return_value="rustc 1.98.0"):
                with self.assertRaisesRegex(SystemExit, "compiler version"):
                    wrapper.compiler_args("rustc", args)
            with mock.patch.dict(os.environ, CARGO_MANIFEST_DIR=str(self.parent)):
                with self.assertRaisesRegex(SystemExit, "compiler input"):
                    wrapper.compiler_args("rustc", args)
            for path in (source, manifest):
                original = path.read_bytes()
                path.write_bytes(original + b"\n")
                with self.subTest(path=path), self.assertRaisesRegex(SystemExit, "macro or manifest"):
                    wrapper.compiler_args("rustc", args)
                path.write_bytes(original)

    def test_real_erasure_benchmark_receipt_binds_the_separate_source_and_executable(self):
        import json

        (self.root / "Cargo.toml").write_text('[workspace]\nmembers=["crates/ivm"]\nresolver="3"\n')
        (self.source.parents[1] / "Cargo.toml").write_text(
            '[package]\nname="ivm"\nversion="0.1.0"\nedition="2024"\n'
            '[features]\ndefault=["metal"]\nmetal=[]\n'
            '[[bench]]\nname="bench_kotodama"\nharness=false\n'
        )
        self.source.write_text('fn main() { panic!("original input ran"); }\n')
        self.external.write_text(
            'fn main() { assert_eq!(std::env::args().skip(1).collect::<Vec<_>>(), '
            '["^kotodama_runtime_phase_(dirty_reset|execute_prepared)$", '
            '"--save-baseline", "erasure-base", "--bench"]); '
            'assert!(std::path::Path::new("benches/bench_kotodama.rs").is_file()); '
            'let target = std::path::PathBuf::from(std::env::var_os("CARGO_TARGET_DIR").unwrap()); '
            'std::fs::write(target.join("measured"), "verified erasure reference input").unwrap(); }\n'
        )
        target = self.parent / "target"
        receipt = self.parent / "receipt.json"
        log = self.parent / "cargo.jsonl"
        adapter = self.parent / "rustc-fixture.py"
        adapter.write_text(
            "#!/usr/bin/env python3\nimport os, sys\n"
            "compiler, *args = sys.argv[1:]\n"
            "args = [os.environ['KOTODAMA_ERASURE_BENCH_FIXTURE'] if arg.endswith('benches/bench_kotodama.rs') else arg for arg in args]\n"
            "os.execvp(compiler, [compiler, *args])\n"
        )
        adapter.chmod(0o700)
        with (
            mock.patch.dict(os.environ, CARGO_TARGET_DIR=str(target), RUSTC_WRAPPER=str(adapter)),
            mock.patch.object(perf, "validate_erasure_baseline_provenance", return_value=self.external.read_bytes()),
            mock.patch.object(perf, "ERASURE_EFFECTIVE_BENCH_SHA256", digest(self.external.read_bytes())),
            mock.patch.object(perf, "ERASURE_ORIGINAL_BENCH_SHA256", digest(self.source.read_bytes())),
        ):
            subprocess.run(["cargo", "generate-lockfile", "--offline"], cwd=self.root, check=True)
            command = ["cargo", "bench", "--locked", "--offline", "-p", "ivm", "--bench", "bench_kotodama",
                       "--message-format=json-render-diagnostics"]
            with log.open("w") as output:
                subprocess.run([*command, "--no-run"], cwd=self.root, stdout=output, check=True)
            wrapper.measure_benchmark("erasure", log, receipt)
            self.assertEqual((target / "measured").read_text(), "verified erasure reference input")
            record = json.loads(receipt.read_text())
            self.assertEqual(record["compiled_input_sha256"], digest(self.external.read_bytes()))
            # Reject changes to the recorded Cargo settings before running.
            messages = log.read_text().splitlines()
            altered = self.parent / "other-profile.jsonl"
            for field, value in (("features", ["default", "metal", "other"]),
                                 ("profile", {**record["profile"], "opt_level": "1"})):
                modified = []
                for line in messages:
                    if line.startswith("{"):
                        item = json.loads(line)
                        if item.get("target", {}).get("name") == "bench_kotodama":
                            item[field] = value
                            line = json.dumps(item)
                    modified.append(line)
                altered.write_text("\n".join(modified) + "\n")
                with self.subTest(field=field), self.assertRaisesRegex(SystemExit, "verified reference"):
                    wrapper.erasure_benchmark_artifact(altered)
            failed = self.parent / "failed.json"
            for field, value in (("executable_sha256", "0" * 64), ("features", ["other"]), ("profile", {})):
                with (
                    self.subTest(field=field),
                    mock.patch.object(wrapper, "erasure_benchmark_artifact", side_effect=[record, {**record, field: value}]),
                    mock.patch.object(subprocess, "run"),
                    self.assertRaisesRegex(SystemExit, "changed during measurement"),
                ):
                    wrapper.measure_benchmark("erasure", log, failed)
                self.assertFalse(failed.exists())
            with (
                mock.patch.object(subprocess, "run", side_effect=subprocess.CalledProcessError(1, ["bench"])),
                self.assertRaises(subprocess.CalledProcessError),
            ):
                wrapper.measure_benchmark("erasure", log, failed)
            self.assertFalse(failed.exists())
            Path(record["executable"]).with_suffix(".d").write_text(f'{record["executable"]}: {self.source}\n')
            with self.assertRaisesRegex(SystemExit, "dep-info"):
                wrapper.erasure_benchmark_artifact(log)


if __name__ == "__main__":
    unittest.main()
