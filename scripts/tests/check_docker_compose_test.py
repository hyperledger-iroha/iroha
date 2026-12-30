"""Offline checks of the candidate build and four-validator Compose launcher."""

import json
import os
import re
import sys
import tomllib
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_docker_compose.sh"
WORKFLOWS = ROOT / ".github/workflows"


class ComposeCandidateTest(unittest.TestCase):
    def run_smoke(self, mode="", *, prepare=False, documented=False):
        with tempfile.TemporaryDirectory() as temp:
            tmp = Path(temp)
            runner = tmp / "runner scratch"
            runner.mkdir()
            revision = "a" * 40
            image = f"iroha-compose-candidate:{revision}" if documented else "candidate:123"
            directory = tmp / "prepared localnet"
            options = ["--prepare", str(directory)] if prepare else []
            command = [str(SCRIPT), *options, image]
            if documented:
                readme = (ROOT / "crates/irohad/README.md").read_text()
                section = readme.split("\n### Docker\n", 1)[1].split("\n### ", 1)[0]
                command = ["bash", "-c", section.split("```bash\n", 1)[1].split("```", 1)[0]]
                (tmp / "scripts").symlink_to(ROOT / "scripts", target_is_directory=True)
                (tmp / "defaults").symlink_to(ROOT / "defaults", target_is_directory=True)
                git = tmp / "git"
                git.write_text("""#!/bin/sh
case "$*" in
  'rev-parse --verify HEAD^{commit}') echo "$REVISION" ;;
  "archive --format=tar $REVISION") echo "archive $REVISION" ;;
  *) exit 99 ;;
esac
""")
                git.chmod(0o700)
            docker = tmp / "docker"
            docker.write_text(r'''#!/usr/bin/env python3
from pathlib import Path
import json, os, sys
args = sys.argv[1:]
out = Path(os.environ["RUNNER_TEMP"]).parent
with (out / "docker.log").open("a") as stream:
    print(json.dumps(args), file=stream)
mode = os.getenv("STUB_FAILURE")
image = os.environ["EXPECTED_IMAGE"]
revision = os.environ["REVISION"]
if args[:2] == ["buildx", "build"]:
    assert args[2:5] == ["--load", "--tag", image] and args[-1] == "-"
    assert sys.stdin.read() == f"archive {revision}\n"
    assert args[5:-1:2] == ["--build-arg"] * 4
    assert set(args[6:-1:2]) == {
        "IROHA_RUST_BUILDER_IMAGE=" + os.environ["IROHA_RUST_BUILDER_IMAGE"],
        "IROHA_RUNTIME_IMAGE=" + os.environ["IROHA_RUNTIME_IMAGE"],
        f"IROHA_GIT_COMMIT_HASH={revision}", f"VERGEN_GIT_SHA={revision}",
    }
elif args[:2] == ["image", "inspect"]:
    assert args[2:] == ["--format", '{{ index .Config.Labels "org.opencontainers.image.revision" }}', image]
    print("0" * 40 if mode == "wrong-revision" else revision)
elif args[0] == "run":
    assert "--pull=never" in args and args[args.index("--network")+1] == "none"
    scratch = Path(args[args.index("--mount")+1].split("src=")[1].split(",dst=")[0])
    assert args[args.index("--entrypoint")+1:args.index("--entrypoint")+3] == ["kagami", image]
    assert args[args.index("--peers")+1] == "4"
    bundle = scratch / "localnet"
    if "localnet" in args:
        assert "--seed" not in args
        bundle.mkdir()
        for file in ["genesis.public_key", "genesis.signed.nrt", "genesis.expected_hash",
                     *(f"peer{i}.toml" for i in range(4))]:
            if mode != file:
                (bundle / file).write_text("fixture")
    elif "--print" in args:
        example = Path(args[args.index("--out-file")+1]).name
        print((Path(os.environ["SOURCE_ROOT"]) / "defaults" / example).read_text(), end="")
        if mode == "snapshot":
            print("stale")
    else:
        assert "--seed" not in args and "--healthcheck" in args
        assert args[args.index("--image")+1] == image
        if mode == "roster":
            sys.exit(74)
        (scratch / "compose.yml").write_text("generated")
elif args[0] == "compose":
    if args[1:] == ["version"]:
        sys.exit(0)
    if args.count("-f") == 1:
        assert args[-2:] == ["config", "--quiet"]
        for key, file in [("SIGNED", "signed.nrt"), ("PUBLIC_KEY", "public_key"),
                          ("EXPECTED_HASH", "expected_hash")]:
            path = Path(os.environ[f"IROHA_GENESIS_{key}_FILE"])
            assert path.is_file() and path.name == f"genesis.{file}"
        for i in range(4):
            config = Path(os.environ[f"IROHA_PEER{i}_CONFIG_FILE"])
            assert config.is_file() and config.name == f"peer{i}.toml"
    else:
        overlay = Path(args[args.index("-f")+3]).read_text()
        for i in range(4):
            assert f'irohad{i}:\n    user: "{os.getuid()}:{os.getgid()}"' in overlay
        assert overlay.count(f"/config/runtime:uid={os.getuid()},gid={os.getgid()},mode=0700") == 4
        if "up" in args:
            assert "--wait" in args and "--no-build" in args and args[args.index("--pull")+1] == "never"
            if mode == "startup":
                sys.exit(73)
else:
    sys.exit(99)
''')
            docker.chmod(0o700)
            if mode == "existing":
                directory.mkdir()
                (directory / "compose.yml").write_text("keep this")
            result = subprocess.run(
                command, cwd=tmp, text=True, capture_output=True,
                timeout=30, env={**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}",
                                 "RUNNER_TEMP": str(runner), "STUB_FAILURE": mode,
                                 "REVISION": revision, "EXPECTED_IMAGE": image,
                                 "IROHA_RUST_BUILDER_IMAGE": "rust@sha256:" + "b" * 64,
                                 "IROHA_RUNTIME_IMAGE": ("runtime" if mode == "unpinned"
                                                         else "runtime@sha256:" + "c" * 64),
                                 "SOURCE_ROOT": str(ROOT)},
            )
            log = tmp / "docker.log"
            calls = [json.loads(line) for line in log.read_text().splitlines()] if log.exists() else []
            self.assertEqual(list(runner.iterdir()), [])
            if prepare and result.returncode == 0:
                self.assertEqual(directory.stat().st_mode & 0o777, 0o700)
                for name in ("compose.yml", "compose.override.yml", "localnet/genesis.signed.nrt"):
                    self.assertTrue((directory / name).is_file(), name)
            if mode == "existing":
                self.assertEqual((directory / "compose.yml").read_text(), "keep this")
            return result, calls

    def test_prepare_keeps_a_private_project_without_starting_it(self):
        result, calls = self.run_smoke(prepare=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(sum(call[0] == "run" for call in calls), 2)
        self.assertEqual(calls[-1][-2:], ["config", "--quiet"])
        self.assertFalse(any(set(call) & {"up", "down", "--seed"} for call in calls))
        self.assertIn("docker compose up", result.stdout)

    def test_prepare_never_overwrites_an_existing_project(self):
        result, calls = self.run_smoke("existing", prepare=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(any(call[0] == "run" for call in calls))

    def test_daemon_readme_builds_and_checks_the_same_candidate(self):
        result, calls = self.run_smoke(documented=True)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(calls[0][:2], ["buildx", "build"])
        self.assertEqual(calls[1][:2], ["image", "inspect"])
        self.assertEqual(sum("--print" in call for call in calls), 3)
        self.assertIn("up", calls[-2])
        self.assertIn("down", calls[-1])

    def test_daemon_readme_stops_on_unpinned_base_or_revision_mismatch(self):
        for mode, count, error in (("unpinned", 0, "runtime base image"),
                                   ("wrong-revision", 2, "Image revision mismatch")):
            with self.subTest(mode=mode):
                result, calls = self.run_smoke(mode, documented=True)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn(error, result.stderr)
                self.assertEqual(len(calls), count)

    def test_all_snapshots_then_prepared_startup(self):
        result, calls = self.run_smoke()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(sum("--print" in call for call in calls), 3)
        self.assertEqual(sum("config" in call for call in calls), 4)
        self.assertIn("up", calls[-2])
        self.assertIn("down", calls[-1])

    def test_incomplete_bundle_or_snapshot_drift_cannot_launch(self):
        for failure in ("peer3.toml", "snapshot", "roster"):
            with self.subTest(failure):
                result, calls = self.run_smoke(failure)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse(any("up" in call for call in calls))

    def test_startup_failure_is_preserved_and_project_is_cleaned(self):
        result, calls = self.run_smoke("startup")
        self.assertEqual(result.returncode, 73, result.stderr)
        self.assertIn("logs", calls[-2])
        self.assertIn("down", calls[-1])
        self.assertEqual(calls[-3][:7], calls[-1][:7])

    def test_compose_workflow_covers_image_and_localnet_inputs(self):
        body = (WORKFLOWS / "pr_docker_compose.yml").read_text()
        paths = body.split("    paths:\n", 1)[1].split("\n\n", 1)[0].splitlines()
        for path in (
            "Dockerfile", ".dockerignore", "scripts/docker_entrypoint.sh",
            "scripts/validate_release_image_bases.py", "scripts/check_docker_compose.sh",
            "crates/iroha_swarm/**", "crates/iroha_kagami/src/swarm.rs",
            "crates/iroha_kagami/src/swarm/**", "crates/iroha_kagami/src/localnet.rs",
            "crates/iroha_deploy/src/localnet.rs", "crates/iroha_deploy/src/localnet/**",
        ):
            with self.subTest(path=path):
                self.assertIn(f"      - {path}", paths)
        for test in ("docker_entrypoint_test.py", "check_docker_compose_test.py"):
            self.assertIn(f"      - scripts/tests/{test}", paths)
            self.assertIn(f"unittest discover -s scripts/tests -p {test}", body)

    def test_slim_runtime_provisions_account_tools_before_creating_iroha(self):
        dockerfile = (ROOT / "Dockerfile").read_text()
        runtime = dockerfile.split("FROM ${IROHA_RUNTIME_IMAGE}\n", 1)[1]
        before_group, creation = runtime.split('addgroup --gid "$GID" "$USER"', 1)
        # Both commands come from Debian's adduser package. The single and
        # nexus images skip the Taira-only package installation.
        common = before_group.split("apt-get update -y", 1)[1].split('if [ "$CONFIG_PROFILE"', 1)[0]
        packages = common.split("apt-get install -y", 1)[1].split()
        self.assertIn("adduser", packages)
        self.assertIn('adduser --disabled-password', creation)
        self.assertIn('USER ${UID}:${GID}', creation)

    def test_compose_uses_pinned_public_bases_on_hosted_linux(self):
        body = (WORKFLOWS / "pr_docker_compose.yml").read_text()
        self.assertIn("runs-on: ubuntu-24.04", body)
        self.assertIn("persist-credentials: false", body)
        self.assertIn("      - ci/provision_hosted_build_swap.py", body)
        self.assertIn("      - rust-toolchain.toml", body)
        validate = body.index("python3 scripts/validate_release_image_bases.py")
        swap = body.index("python3 -I -S ci/provision_hosted_build_swap.py")
        self.assertLess(validate, swap)
        self.assertLess(swap, body.index("uses: docker/build-push-action@"))
        self.assertIn('"CARGO_BUILD_JOBS=2"', body)
        channel = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]["channel"]
        builder, runtime = [
            re.findall(rf"^  {key}: (\S+)$", body, re.MULTILINE)
            for key in ("IROHA_RUST_BUILDER_IMAGE", "IROHA_RUNTIME_IMAGE")
        ]
        self.assertEqual(len(builder), 1)
        self.assertEqual(len(runtime), 1)
        self.assertTrue(builder[0].startswith(f"docker.io/library/rust:{channel}-trixie@"))
        self.assertTrue(runtime[0].startswith("docker.io/library/debian:trixie-slim@"))
        subprocess.run([
            sys.executable, str(ROOT / "scripts/validate_release_image_bases.py"),
            "--builder", builder[0], "--runtime", runtime[0],
        ], check=True)

    def test_build_revision_matches_checked_source(self):
        for name in ("publish", "publish_dev", "publish_custom", "publish_xx", "pr_docker_compose"):
            with self.subTest(workflow=name):
                body = (WORKFLOWS / f"{name}.yml").read_text()
                if name in ("publish_custom", "publish_xx"):
                    revision = "${{ needs.release-feature-graph.outputs.revision }}"
                    self.assertIn("ref: ${{ inputs.checkout_ref }}", body)
                    self.assertIn("revision: ${{ steps.source.outputs.commit }}", body)
                    self.assertIn(f"ref: {revision}", body)
                else:
                    revision = "${{ github.sha }}"
                for step in body.split("uses: docker/build-push-action@")[1:]:
                    action = step.split("\n      - ", 1)[0]
                    self.assertIn(f'"IROHA_GIT_COMMIT_HASH={revision}"', action)
                    self.assertIn(f'"VERGEN_GIT_SHA={revision}"', action)
                if name in ("publish", "pr_docker_compose"):
                    self.assertIn("bash scripts/check_docker_compose.sh", body)
                    self.assertNotIn("sora-network generate", body)
