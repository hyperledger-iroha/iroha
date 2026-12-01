"""Exercise the production candidate Cargo capture, transfer and measurement boundary."""

import copy
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

ROOT = Path(__file__).resolve().parents[2]
SPEC = importlib.util.spec_from_file_location("candidate_benches", ROOT / "scripts/kotodama_candidate_benches.py")
B = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(B)


class CandidateBenches(unittest.TestCase):
    def test_real_native_cargo_build_then_execute_exact_three_on_clean_target(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp = Path(tmp).resolve()
            root = tmp / "candidate"
            root.mkdir()
            crate_rows = {"ivm": ["bench_kotodama"], "iroha_core": ["kotodama_runtime_cache", "queries"]}
            (root / "Cargo.toml").write_text('[workspace]\nmembers=["crates/*"]\nresolver="2"\n')
            for package, names in crate_rows.items():
                crate = root / "crates" / package
                (crate / "benches").mkdir(parents=True)
                (crate / "Cargo.toml").write_text(
                    f'[package]\nname="{package}"\nversion="0.1.0"\nedition="2021"\n'
                    '[features]\nbench=[]\niroha-core-tests=[]\n' +
                    ''.join(f'[[bench]]\nname="{n}"\nharness=false\n' for n in names))
                (crate / "fixture.c").write_text("int original_library_value(void) { return 42; }")
                (crate / "build.rs").write_text('''
fn main() {
    println!("cargo:rustc-env=COMPILED_FIXTURE=candidate");
    if cfg!(target_os="linux") && std::env::var("CARGO_PKG_NAME").unwrap()=="ivm" {
        let out=std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        assert!(std::process::Command::new("cc").args(["-shared","-fPIC","fixture.c","-o"])
            .arg(out.join("libivmprobe.so")).status().unwrap().success());
        println!("cargo:rustc-link-search=native={}",out.display());
        println!("cargo:rustc-link-lib=dylib=ivmprobe");
    }
}
''')
                for name in names:
                    feature_check = ('assert!(cfg!(all(feature="bench",feature="iroha-core-tests")));'
                                     if name == "queries" else 'assert!(!cfg!(feature="bench"));')
                    if package == "ivm":
                        feature_check += (' #[cfg(target_os="linux")] { unsafe extern "C" { fn original_library_value() -> i32; } '
                                          ' assert_eq!(unsafe { original_library_value() }, 42); }')
                    (crate / "benches" / (name + ".rs")).write_text('''
use std::{env,fs,io::Write};
fn main() {
    assert_eq!(env::var("COMPILED_FIXTURE").unwrap(), env!("COMPILED_FIXTURE"));
    assert_eq!(env::current_dir().unwrap(), std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
    FEATURE_CHECK
    let mut file=fs::OpenOptions::new().create(true).append(true).open(env::var("RESULTS_FILE").unwrap()).unwrap();
    writeln!(file, "{} {}", env!("CARGO_CRATE_NAME"), env::args().skip(1).collect::<Vec<_>>().join(" ")).unwrap();
}'''.replace("FEATURE_CHECK", feature_check))
            target, results = tmp / "target", tmp / "ran.txt"
            source = {"root": str(root), "rustc": subprocess.check_output(["rustc", "-vV"], text=True)}
            prior = Path.cwd()
            os.chdir(root)
            self.addCleanup(os.chdir, prior)
            subprocess.run(["cargo", "generate-lockfile", "--offline"], check=True)
            env = {"CARGO_TARGET_DIR": str(target), "RESULTS_FILE": str(results), "GITHUB_RUN_ATTEMPT": "1"}
            # Linux CI exercises the real dynamic loader. Elsewhere we can test the native
            # Cargo invocation and transfer; system-library resolution is Linux-specific.
            resolver = (mock.patch.object(B, "linked_files", wraps=B.linked_files) if sys.platform == "linux"
                        else mock.patch.object(B, "linked_files", return_value={}))
            with mock.patch.dict(os.environ, env), mock.patch.object(B, "source_identity", return_value=source), resolver:
                records = {}
                for lane in B.SPECS:
                    directory = tmp / lane
                    digest = B.prepare(lane, directory, "fixture-head")
                    records[lane] = (directory, digest)
                    self.assertFalse(results.exists(), "the build worker must not sample")
                    if lane == "ivm" and sys.platform == "linux":
                        library = B.load(directory / "manifest.json")["libraries"]["libivmprobe.so"]
                        self.assertTrue(Path(library["path"]).is_relative_to(target))
                        self.assertEqual(B.sha(directory / ("dep-" + library["sha256"])), library["sha256"])
                    shutil.rmtree(target)  # Each matrix build has its own filesystem.
                for lane, (directory, digest) in records.items():
                    B.measure(lane, directory, "fixture-head", digest)
                self.assertEqual(results.read_text().splitlines(), [
                    "bench_kotodama --save-baseline candidate --bench",
                    "kotodama_runtime_cache --save-baseline candidate --bench",
                    "queries typed_core_query_ --save-baseline candidate --bench",
                ])
                directory, digest = records["queries"]
                original = B.load(directory / "manifest.json")
                for name, change in (
                    ("wrong executable", lambda r: r["artifact"].update(executable=str(tmp / "unrelated"))),
                    ("injected filter", lambda r: r["launch"]["argv"].insert(1, "different")),
                    ("relocated launch", lambda r: r["launch"].update(cwd=str(root))),
                    ("wrong feature", lambda r: r["artifact"].update(features=[])),
                    ("wrong source", lambda r: r["source"].update(root="another-checkout")),
                    ("wrong library", lambda r: r["libraries"].update(injected={"path": "/lib/x", "sha256": "0"*64})),
                    ("foreign ambient env", lambda r: r["launch"]["env"].update(SECRET_FROM_HOST="x")),
                ):
                    with self.subTest(name=name):
                        record = copy.deepcopy(original)
                        change(record)
                        (directory / "manifest.json").write_text(json.dumps(record))
                        with self.assertRaises(ValueError):
                            B.measure("queries", directory, "fixture-head", B.sha(directory / "manifest.json"))
                (directory / "manifest.json").unlink()
                B.save(directory / "manifest.json", original)
                with self.assertRaisesRegex(ValueError, "manifest digest"):
                    B.measure("queries", directory, "fixture-head", "0"*64)
                for file in ("executable", "dep-info"):
                    with self.subTest(file=file):
                        contents = (directory / file).read_bytes()
                        (directory / file).write_bytes(contents + b"tampered")
                        with self.assertRaisesRegex(ValueError, "wrong transferred file"):
                            B.measure("queries", directory, "fixture-head", digest)
                        (directory / file).write_bytes(contents)
                (directory / "criterion.json").write_text("stale sample")
                with self.assertRaisesRegex(ValueError, "unexpected or missing"):
                    B.measure("queries", directory, "fixture-head", digest)
                self.assertEqual(len(results.read_text().splitlines()), 3)
            os.chdir(prior)

    def test_library_resolution_rejects_missing_and_records_each_loader_object(self):
        with tempfile.TemporaryDirectory() as tmp:
            dso = Path(tmp) / "libexample.so"
            dso.write_bytes(b"original dependency")
            output = f"linux-vdso.so.1 (0x123f)\n  libexample.so => {dso} (0xfeed)\n"
            with mock.patch("subprocess.run", return_value=mock.Mock(stdout=output)):
                self.assertEqual(B.linked_files(dso, {}), {"libexample.so": {"path": str(dso), "sha256": B.sha(dso)}})
            for invalid in (output + "missing.so => not found", output + output):
                with mock.patch("subprocess.run", return_value=mock.Mock(stdout=invalid)), self.assertRaises(ValueError):
                    B.linked_files(dso, {})

    def test_reject_stale_misidentified_and_miscompiled_cargo_artifacts(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            target = root / "target"
            package = root / "crates/iroha_core"
            source = package / "benches/queries.rs"
            source.parent.mkdir(parents=True)
            source.write_text("fn main() {}")
            binary = target / "release/deps/queries-0123456789abcdef"
            binary.parent.mkdir(parents=True)
            binary.write_bytes(b"candidate")
            dep = binary.with_suffix(".d")
            dep.write_text(f"{binary}: {source}\n")
            artifact = {"reason": "compiler-artifact", "target": {"name": "queries", "kind": ["bench"],
                        "crate_types": ["bin"], "src_path": str(source)}, "fresh": False,
                        "manifest_path": str(package / "Cargo.toml"), "package_id": "test",
                        "features": ["bench", "iroha-core-tests"], "executable": str(binary),
                        "filenames": [str(binary)], "profile": {}}
            done = {"reason": "build-finished", "success": True}
            def classify(records):
                return B.artifact(records, root, target, "iroha_core", "queries", ["bench","iroha-core-tests"], False)
            self.assertEqual(classify([artifact, done])["executable_sha256"], B.sha(binary))
            for invalid in ([artifact, artifact, done], [done], [artifact, dict(done, success=False)],
                            [dict(artifact, fresh=True), done], [dict(artifact, features=["bench"]), done],
                            [dict(artifact, manifest_path=str(root / "other/Cargo.toml")), done]):
                with self.assertRaises(ValueError):
                    classify(invalid)
            dep.write_text(f"{binary}: foreign/queries.rs\n")
            with self.assertRaisesRegex(ValueError, "dep-info"):
                classify([artifact, done])

    def test_duplicate_manifest_keys_are_refused(self):
        with self.assertRaisesRegex(ValueError, "duplicate key"):
            json.loads('{"lane":"ivm","lane":"core"}', object_pairs_hook=B.unique)


if __name__ == "__main__":
    unittest.main()
