"""Check Docker examples and the cross-image build context offline with Python 3.11+."""

from fnmatch import fnmatchcase
import json
import os
from pathlib import Path
import re
import shlex
import shutil
import subprocess
import tempfile
import tomllib
import unittest


ROOT = Path(__file__).resolve().parents[2]
PROFILE_DIRECTORIES = (
    ("dev", "debug"), ("test", "debug"), ("bench", "release"),
    ("release", "release"), ("deploy", "deploy"), ("profiling", "profiling"),
)


def excluded(path: Path, rules: list[str]) -> bool:
    """Apply this checkout's ordered root and subtree ignore rules to a relative input."""
    names = [part.as_posix() for part in (path, *path.parents) if part != Path(".")]
    ignored = False
    for rule in rules:
        if not rule or rule.startswith("#"):
            continue
        pattern = rule.removeprefix("!").strip("/")
        if any(fnmatchcase(name, pattern) for name in names):
            ignored = not rule.startswith("!")
    return ignored


class CrossImageInventoryTests(unittest.TestCase):
    def test_cross_builder_copies_the_filtered_checkout_before_cargo(self):
        source = (ROOT / "Dockerfile.cross").read_text()
        builder = source.split(" AS xx-build\n", 1)[1].split("cargo fetch", 1)[0]
        self.assertIn("WORKDIR /app\n", builder)
        self.assertRegex(builder, r"(?m)^COPY \. (?:\.|/app/?)$")
        self.assertIn("cargo fetch --locked", source)
        self.assertIn("xx-cargo build --locked", source)
        self.assertIn("cargo metadata --locked --no-deps --format-version 1", source)
        self.assertNotIn(".workspace_metadata", source)

    @unittest.skipUnless(shutil.which("sh"), "requires sh")
    def test_native_staging_reads_the_cargo_profile_output_directory(self):
        source = (ROOT / "Dockerfile").read_text()
        start = source.index("cargo_target_profile_dir=")
        selection = source[start:source.index("for bin in ${build_bins}", start)]
        for profile, directory in PROFILE_DIRECTORIES:
            for config in ("single", "taira"):
                with self.subTest(profile=profile, config=config):
                    result = subprocess.run(
                        ["sh", "-eu", "-c", selection + 'echo "$cargo_target_profile_dir"'],
                        env={"PROFILE": profile, "CONFIG_PROFILE": config, "CARGOFLAGS": "",
                             "FEATURES": "external-software-signer-bin"},
                        text=True, capture_output=True,
                    )
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout.strip(), directory)

    @unittest.skipUnless(shutil.which("sh"), "requires sh")
    def test_cross_staging_reads_the_cargo_profile_output_directory(self):
        source = (ROOT / "Dockerfile.cross").read_text()
        stage = source.split("target=/app/target <<EOF\n", 1)[1].split("\nEOF", 1)[0]
        for profile, directory in PROFILE_DIRECTORIES:
            with self.subTest(profile=profile), tempfile.TemporaryDirectory() as work:
                root = Path(work)
                target = root / "target" / "example-triple" / directory
                target.mkdir(parents=True)
                (target / "iroha3d").write_text(profile)
                for name, command in (
                    ("xx-cargo", 'test "$1" = --print-target-triple && echo example-triple'),
                    ("xx-verify", 'test -f "$1" && echo "$1"'),
                ):
                    tool = root / name
                    tool.write_text(f"#!/bin/sh\n{command}\n")
                    tool.chmod(0o700)
                result = subprocess.run(
                    ["sh", "-c", stage], cwd=work, capture_output=True, text=True,
                    env={
                        "PATH": work + os.pathsep + os.defpath,
                        "BINARIES": "iroha3d",
                        "PROFILE": profile,
                    },
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout.strip(), f"./target/example-triple/{directory}/iroha3d")
                self.assertEqual((root / "bins/iroha3d").read_text(), profile)

    def test_docker_examples_supply_required_image_and_validator_inputs(self):
        guide = (ROOT / "specs/docker_build.md").read_text().replace("\\\n", " ")
        commands = [
            shlex.split(line)
            for block in re.findall(r"```bash\n(.*?)```", guide, re.DOTALL)
            for line in re.findall(r"\bdocker (?:buildx? |run )[^\n]+", block)
        ]

        def values(command, flag):
            return [command[i + 1] for i, arg in enumerate(command) if arg == flag]

        (builder,) = (cmd for cmd in commands if "Dockerfile.build" in cmd)
        self.assertIn("IROHA_CI_BUILDER_IMAGE=$IROHA_CI_BUILDER_IMAGE", values(builder, "--build-arg"))
        (build,) = (cmd for cmd in commands if "CONFIG_PROFILE=taira" in values(cmd, "--build-arg"))
        args = values(build, "--build-arg")
        for arg in ("IROHA_RUST_BUILDER_IMAGE", "IROHA_RUNTIME_IMAGE"):
            self.assertIn(f"{arg}=${arg}", args)
        for arg in ("IROHA_GIT_COMMIT_HASH", "VERGEN_GIT_SHA"):
            self.assertIn(f"{arg}=$revision", args)
        (image,) = values(build, "-t")
        (run,) = (cmd for cmd in commands if cmd[1] == "run" and cmd[-1] == image)
        mounts = values(run, "--mount")
        env = dict(arg.split("=", 1) for arg in values(run, "--env"))
        for variable in ("IROHA_TAIRA_GENESIS", "IROHA_TAIRA_SIGNED_GENESIS"):
            self.assertTrue(any(m.endswith(f",dst={env[variable]},readonly") for m in mounts))
        self.assertTrue(any(m.endswith(",dst=/storage") for m in mounts))

    @unittest.skipUnless(shutil.which("jq") and shutil.which("sh"), "requires jq and sh")
    def test_cross_binary_selection_uses_only_the_cargo_metadata_list(self):
        source = (ROOT / "Dockerfile.cross").read_text()
        selection = source.split('  bins="${BINARIES}"', 1)[1].split("  for bin do", 1)[0]
        shell = 'set -eu\ncargo() { cat; }\nbins=""\n' + selection + '\nprintf "%s\\n" "$@"'
        inventory = ["iroha", "example_tool", "test-bin"]
        for metadata in (
            {"metadata": {"docker_bins": inventory}},
            {"workspace_metadata": {"docker_bins": inventory}},
            {"metadata": {"docker_bins": []}},
            {"metadata": {"docker_bins": ["iroha", "../invalid"]}},
            {"metadata": {"docker_bins": ["iroha", "kagami\n"]}},
            {"metadata": {"docker_bins": ["iroha", 3]}},
        ):
            with self.subTest(metadata=metadata):
                result = subprocess.run(
                    ["sh", "-c", shell], input=json.dumps(metadata), text=True,
                    capture_output=True, check=False,
                )
                if metadata.get("metadata", {}).get("docker_bins") == inventory:
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(result.stdout.splitlines(), inventory)
                else:
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(result.stdout, "")

    def test_cross_context_retains_workspace_and_embedded_inputs(self):
        ignore = ROOT / "Dockerfile.cross.dockerignore"
        if not ignore.exists():
            ignore = ROOT / ".dockerignore"
        rules = [line.strip() for line in ignore.read_text().splitlines()]
        self.assertTrue(excluded(Path("bins/old-output"), rules))
        self.assertFalse(excluded(Path("crates/irohad/bins/Cargo.toml"), rules))
        inputs = {ROOT / name for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml")}
        workspace = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]
        for member in workspace["members"]:
            manifests = list(ROOT.glob(f"{member}/Cargo.toml"))
            self.assertTrue(manifests, member)
            inputs.update(manifests)

        # This path dependency has its own workspace outside the member list.
        owner = ROOT / "crates/iroha_core_zk"
        dependencies = tomllib.loads((owner / "Cargo.toml").read_text())["dependencies"]
        inputs.add((owner / dependencies["zk-spartan"]["path"] / "Cargo.toml").resolve())
        inputs.add(ROOT / "artifacts/poseidon/constants.ron")
        for module in (
            "iroha_kagami/src/wizard.rs",
            "iroha_kagami/src/privacy_bootstrap/release.rs",
            "iroha_cli/src/sccp/mod.rs",
            "iroha_cli/src/taira_dataspace_deploy_definition.rs",
            "iroha_cli/src/taira_parliament_seating.rs",
            "iroha_cli/src/taira_public_reset_native_edge.rs",
            "iroha_cli/src/taira_public_reset_validator_units.rs",
        ):
            source = ROOT / "crates" / module
            paths = re.findall(r'include_(?:str|bytes)!\(\s*"([^"]+)"', source.read_text())
            self.assertTrue(paths, module)
            inputs.update((source.parent / path).resolve() for path in paths)
        for path in sorted(inputs):
            relative = path.relative_to(ROOT)
            self.assertTrue(path.is_file(), relative)
            self.assertFalse(excluded(relative, rules), f"{ignore.name} excludes {relative}")

    def test_ignore_reinclusion_and_directory_exclusion(self):
        rules = ["artifacts/*", "!artifacts/poseidon/", "!artifacts/poseidon/**", "**/build"]
        self.assertFalse(excluded(Path("artifacts/poseidon/constants.ron"), rules))
        self.assertTrue(excluded(Path("artifacts/private/input"), rules))
        self.assertTrue(excluded(Path("crates/example/build/input"), rules))
        self.assertTrue(excluded(Path(".oss-scanner/build-features/Cargo.toml"), [".oss-scanner"]))
