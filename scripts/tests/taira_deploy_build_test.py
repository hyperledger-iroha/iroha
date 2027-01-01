"""Offline build orchestration with real immutable capture files and a simulated producer."""

import argparse
import contextlib
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import call, patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import taira_deploy_build as build
import taira_release as release


def private_folder(test):
    """A new folder that passes the custody check of a release build, which walks every parent folder."""
    parent = Path(tempfile.gettempdir()).resolve()
    if any(path.stat().st_mode & 0o022 for path in (parent, *parent.parents)):
        # Linux /tmp is world-writable.
        parent = Path(release.__file__).resolve().parents[1] / "target/unit-tests/script-tests"
        parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    root = Path(tempfile.mkdtemp(dir=parent))

    def remove():
        # A finished capture is read-only.
        for path in (root, *root.rglob("*")):
            if path.is_dir() and not path.is_symlink():
                path.chmod(0o700)
        shutil.rmtree(root)

    test.addCleanup(remove)
    return root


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

    def capture(self, change=None, listed=None):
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
        digest = release.write_feature_list(directory.parent, base, rows, ["iroha_core 1.0.0 -"])
        if listed is not None:
            features = directory.parent / release.RESOLVED_FEATURES
            features.chmod(0o600)
            features.write_text(listed)
            features.chmod(0o400)
        release.write_record(self.output / "result.json", dict(
            base, attempt="attempts/000005", timings_seconds={}, artifacts=rows, resolved_features_sha256=digest))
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

    def test_another_compiled_feature_list_is_rejected(self):
        self.capture(listed="iroha_core 1.0.0 -\n")
        with patch.object(build, "signed_head", return_value=(self.commit, self.signer)), \
             patch.object(subprocess, "run"), self.assertRaisesRegex(RuntimeError, "feature list differs"):
            build.build_release(self.root, self.output, **self.pins)

    def test_a_package_with_another_program_is_rejected(self):
        def add(_base, rows):
            path = Path(rows[0]["path"]).with_name("another-program")
            shutil.copy2(rows[0]["path"], path)
            rows.append(dict(rows[0], name=path.name, path=str(path)))
        self.reject_capture(add, "incomplete captured binaries")

    def test_missing_features_are_rejected(self):
        self.reject_capture(lambda base, _: base["command"].remove("--features"), "feature selection")


class CompiledFeatureTests(unittest.TestCase):
    """The features that a release may hold. The test writes Cargo's messages itself."""

    def features(self, *packages, made=("iroha3d_taira",)):
        """Read a complete record of the validator's Cargo run with these packages and features.

        `made` names the programs that Cargo reports.
        """
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        folder = Path(temporary.name)
        messages = [{"reason": "compiler-artifact", "package_id": f"path+file:///source/{name}#{name}@2.0.0",
                     "features": features, "executable": None} for name, features in packages]
        messages += [{"reason": "compiler-artifact", "package_id": "path+file:///source/program#program@2.0.0",
                      "features": [], "executable": str(folder / name)} for name in made]
        messages.append({"reason": "build-finished", "success": True})
        log = folder / "cargo.log"
        log.write_text("".join(json.dumps(row, separators=(",", ":")) + "\n" for row in messages))
        return release.compiled_features(log, folder / "iroha3d_taira")

    def test_the_run_must_make_the_validator_exactly_once(self):
        # A file of an earlier build could lie in the target folder. Only Cargo's record shows what this run made.
        packages = ("iroha_core", ["node"]), ("iroha_data_model", [])
        self.assertIn("iroha_core 2.0.0 node", self.features(*packages))
        for made in ((), ("iroha",), ("iroha3d_taira",) * 2):
            with self.subTest(made), self.assertRaisesRegex(release.PrepareError, "one successful build of iroha3d_taira$"):
                self.features(*packages, made=made)

    def test_a_feature_named_after_tests_is_refused_in_every_package_of_the_source(self):
        core, model = ("iroha_core", []), ("iroha_data_model", [])
        for package, feature in (("iroha_p2p", "test-fixtures"), ("iroha_crypto", "bfv-test-fixtures"),
                                 ("iroha_core_zk", "test-utils"), ("iroha_core", "zk-tests"), ("mv", "test"),
                                 ("iroha_sumeragi", "sim"), ("iroha_core", "kagemusha-simulator"),
                                 ("iroha_core", "fault_injection")):
            with self.subTest(package, feature=feature), \
                 self.assertRaisesRegex(release.PrepareError, f"test-only feature {package}/{feature}$"):
                self.features(core, model, (package, ["plain", feature]))
        # Only the word counts. A package from the registry may have such a feature: it is not ours to judge.
        self.features(("iroha_core", ["attestation", "latest", "contest-x", "simd", "avx2-simd"]), model)
        release.refuse_test_features({"package_id": "registry+https://github.com/rust-lang/crates.io-index#tokio@1.0.0",
                                      "features": ["test-util"]})

    def test_a_native_build_with_test_features_is_refused(self):
        log = private_folder(self) / "cargo.jsonl"

        def emitted(package, *features):
            rows = [{"reason": "compiler-artifact", "package_id": f"path+file:///source/{package}#2.0.0",
                     "features": list(features), "target": {"name": package}}, {"reason": "build-finished", "success": True}]
            log.write_text("".join(json.dumps(row) + "\n" for row in rows))
            return release.native_artifact_emissions(log, Path("/source"), Path("/target"), "host", binaries=(), profile="release")

        self.assertEqual(emitted("iroha_core", "node"), [])
        with self.assertRaisesRegex(release.PrepareError, "test-only feature iroha_sccp/test-fixtures"):
            emitted("iroha_sccp", "node", "test-fixtures")

    def test_every_release_is_built_from_named_packages(self):
        # One run over the workspace would unify the test features of all its packages into the release.
        source, target = Path("/source"), Path("/target")
        mac = "aarch64-apple-darwin"
        commands = {
            "node": release.build_command(source, target, "cargo", release.TARGET),
            "runtime": release.native_runtime_build_command(source, target, "cargo", mac),
            **{name: release.client_build_command(source, target, "cargo", mac, name) for name in release.CLIENT_BINARIES},
        }
        for name, command in commands.items():
            with self.subTest(name):
                self.assertIn("-p", command)
                self.assertFalse({"--workspace", "--all", "--all-features", "--all-targets", "--tests"} & set(command))


# Stands in for Cargo. It writes down its arguments, makes the programs that it is asked for and prints the record of
# Cargo for the packages and features that the test names for this run. It compiles nothing.
CARGO = f"""#!{sys.executable} -I
import json, pathlib, sys
here = pathlib.Path(__file__).parent
arguments = sys.argv[1:]
values = lambda name: [arguments[at + 1] for at, item in enumerate(arguments) if item == name]
with open(here / "calls", "a") as calls:
    calls.write(json.dumps(arguments) + "\\n")
programs, [target], [folder] = values("--bin"), values("--target"), values("--target-dir")
release = pathlib.Path(folder) / target / "release"
release.mkdir(mode=0o700, parents=True, exist_ok=True)
def record(package, features, executable):
    print(json.dumps(dict(reason="compiler-artifact", package_id=f"path+file:///source/{{package}}#{{package}}@2.0.0",
                          features=features, executable=executable), separators=(",", ":")))
for package, features in json.loads((here / "packages").read_text()).items():
    record(package, features, None)
for program in programs:
    path = release / program
    path.write_bytes(bytes.fromhex("7f454c46020101") + bytes(9) + bytes.fromhex("03003e00") + bytes(44) + program.encode())
    path.chmod(0o700)
    record("bin-" + program, [], str(path))
print(json.dumps(dict(reason="build-finished", success=True), separators=(",", ":")))
"""


class PrepareLoopTests(unittest.TestCase):
    """The whole preparation with a stand-in for Cargo. Only the source, the tools and the free space are invented."""

    node = [name for name, _ in release.BINARIES]

    def setUp(self):
        self.root = private_folder(self)
        self.target, self.output, self.temporary = (self.root / name for name in ("target", "prepared", "temporary"))
        self.target.mkdir(mode=0o700)
        # The preparation refuses a temporary folder that others can read, whoever runs this test.
        self.temporary.mkdir(mode=0o700)
        self.tools = {}
        for name in ("cargo", "zig", "cargo-zigbuild", "compiler", "linker"):
            self.tools[name] = self.root / name
            self.tools[name].write_text(CARGO if name == "cargo" else name)
            self.tools[name].chmod(0o700)
        self.packages = {"iroha_core": ["node"], "iroha_data_model": ["of-the-node"]}

    def prepare(self):
        (self.root / "packages").write_text(json.dumps(self.packages))
        digest = lambda name: hashlib.sha256(self.tools[name].read_bytes()).hexdigest()
        arguments = argparse.Namespace(
            repo_root=Path(release.__file__).resolve().parents[1], target_dir=self.target, target=release.TARGET,
            native_check_scope="build-only", native_linker="system", output_dir=self.output, expected_commit="a" * 40,
            expected_signer="A" * 40, zig=self.tools["zig"], zig_sha256=digest("zig"),
            cargo_zigbuild=self.tools["cargo-zigbuild"], cargo_zigbuild_sha256=digest("cargo-zigbuild"))
        source = self.target / "source"
        invented = dict(
            verify_signed_source=lambda *_: "b" * 40, commit_entries=lambda *_: b"", signed_source_size=lambda *_: 0,
            capture_source=lambda *_, **__: source, frozen_snapshot=lambda *_: [], local_package_names=lambda *_: set(),
            isolated_cargo_environment=lambda _root, _source, env: (dict(env, CARGO=str(self.tools["cargo"])), []),
            admit_source_fingerprints=lambda *_, **__: [], capacity_preflight=lambda *_: [],
            source_fingerprints=lambda *_, **__: contextlib.nullcontext([]),
            system_native_linker_paths=lambda: tuple(
                (role, self.tools[role], self.tools[role]) for role in ("compiler", "linker")))
        with patch.multiple(release, **invented), \
             patch.object(release.shutil, "which", return_value=str(self.tools["cargo-zigbuild"])), \
             patch.dict(os.environ, {"TMPDIR": str(self.temporary)}), \
             contextlib.redirect_stdout(io.StringIO()):
            return release.prepare(arguments)

    def calls(self):
        """Every start of Cargo: its packages, programs and features."""
        calls = [json.loads(line) for line in (self.root / "calls").read_text().splitlines()]
        return [{option: [call[at + 1] for at, item in enumerate(call) if item == option]
                 for option in ("-p", "--bin", "--features")} for call in calls]

    def test_the_programs_come_from_exactly_one_cargo_run(self):
        result = self.prepare()
        call, = self.calls()
        self.assertEqual((call["--bin"], call["--features"]), (self.node, [",".join(release.TAIRA_RELEASE_FEATURES)]))
        self.assertEqual([row["name"] for row in result["artifacts"]], self.node)

    def test_the_feature_list_comes_from_the_cargo_run_of_the_programs(self):
        result = self.prepare()
        attempt = self.output / result["attempt"]
        digests = {row["name"]: row["sha256"] for row in result["artifacts"]}
        rows = [f"{package} 2.0.0 {','.join(features)}" for package, features in self.packages.items()]
        rows += [f"bin-{program} 2.0.0 -" for program in self.node]
        text = (attempt / "resolved-features.txt").read_text()
        self.assertEqual(text.splitlines(), [f"commit {'a' * 40}", f"target {release.TARGET}",
                                             f"executable {digests['iroha3d_taira']}", *sorted(rows)])
        self.assertEqual(result["resolved_features_sha256"], hashlib.sha256(text.encode()).hexdigest())
        self.assertEqual([path.name for path in attempt.glob("*.log")], ["cargo.log"])
        # A completed release is used again without another start of Cargo.
        self.assertEqual(self.prepare(), result)
        self.assertEqual(len(self.calls()), 1)

    def test_a_wrong_record_stops_the_release_before_a_program_is_captured(self):
        self.packages["iroha_p2p"] = ["test-fixtures"]
        with self.assertRaisesRegex(release.PrepareError, "test-only feature iroha_p2p/test-fixtures"):
            self.prepare()
        self.assertEqual(len(self.calls()), 1)
        self.assertFalse((self.output / "result.json").exists())
        self.assertEqual([path for path in self.output.rglob("*")
                          if path.name in ("bin", "capture.json") or path.name.startswith("resolved-features")], [])

    def test_each_program_is_searched_for_the_functions_of_a_test_committee(self):
        # The stand-in for Cargo writes the name of a program into its file. So a name that holds the function stands
        # for a program that links it. The feature lists are right in every case.
        write = "program.encode())"
        self.assertEqual(CARGO.count(write), 1)
        for name in ("iroha3d_taira", self.node[-1]):
            with self.subTest(name):
                self.setUp()
                self.tools["cargo"].write_text(CARGO.replace(
                    write, f"program.encode() + ({release.TEST_ONLY_SYMBOLS[-1]!r} if program == {name!r} else b''))"))
                with self.assertRaisesRegex(release.PrepareError, f"^{name} contains the test-only function with_test_"):
                    self.prepare()
                self.assertFalse((self.output / "result.json").exists())


class TestSymbolTests(unittest.TestCase):
    """A release file with a test-only function is refused while it is captured. The files are synthetic."""

    def setUp(self):
        self.root = private_folder(self)

    def capture(self, text, *, native):
        """Capture one program with this text, from a Linux or a macOS build."""
        run = Path(tempfile.mkdtemp(dir=self.root))
        host = "aarch64-apple-darwin" if native else release.TARGET
        header = (struct.pack("<IIII", 0xfeedfacf, 0x100000c, 0, 2) if native
                  else b"\x7fELF\x02\x01\x01" + bytes(9) + b"\x03\x00\x3e\x00") + bytes(32)
        program = run / "target" / host / "release/tool"
        program.parent.mkdir(parents=True)
        program.write_bytes(header + text)
        program.chmod(0o700)
        output = run / "output"
        output.mkdir(mode=0o700)
        self.addCleanup(lambda: [path.chmod(0o700) for path in output.iterdir()])
        if native:
            return release.capture_native_binaries(run / "target", output, host, binaries=(("tool", "package", "", ""),),
                                                   profile="release", revalidate=lambda: None)
        return release.capture_artifacts(run / "target", output, host, (("tool", "package"),))

    def test_the_list_has_every_function_of_the_data_model_that_puts_in_a_test_committee(self):
        """Whoever adds a public test function to the finality module decides here whether it belongs into the list."""
        source = Path(release.__file__).resolve().parents[1] / "crates/iroha_data_model/src"
        # These two change no committee.
        others = {"empty_for_testing", "with_changed_decision_for_tests"}
        found = {name for path in (source / "sumeragi_finality").rglob("*.rs")
                 for name in re.findall(r"\bpub(?:\([^)]*\))? fn (\w+)", path.read_text(encoding="utf-8"))
                 if {"test", "tests", "testing"} & set(name.split("_"))}
        self.assertEqual(found - others, {symbol.decode() for symbol in release.TEST_ONLY_SYMBOLS})

    def test_a_release_file_with_a_test_function_is_refused(self):
        block = 1024 * 1024
        for symbol in release.TEST_ONLY_SYMBOLS:
            mangled = b"_ZN16iroha_data_model" + str(len(symbol)).encode() + symbol + b"17h0123456789abcdefE"
            for native in (False, True):
                header = 48 if native else 52
                self.assertEqual(self.capture(b"x" * block + symbol[:-1], native=native)[0]["name"], "tool")
                # At the start, at the very end, and across the border of two blocks at every position.
                borders = [bytes(block - header - cut) + symbol for cut in range(0, len(symbol) + 1, 11)]
                for text in (mangled + bytes(9), bytes(9) + symbol, *borders):
                    with self.subTest(symbol, native=native, size=len(text)), \
                         self.assertRaisesRegex(release.PrepareError, f"tool contains the test-only function {symbol.decode()}"):
                        self.capture(text, native=native)


if __name__ == "__main__":
    unittest.main()
