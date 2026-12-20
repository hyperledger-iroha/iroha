"""Offline checks of the candidate build and four-validator Compose launcher."""

import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts/check_docker_compose.sh"
WORKFLOWS = ROOT / ".github/workflows"


class ComposeCandidateTest(unittest.TestCase):
    def run_smoke(self, mode="", *, prepare=False):
        with tempfile.TemporaryDirectory() as temp:
            tmp = Path(temp)
            runner = tmp / "runner scratch"
            runner.mkdir()
            docker = tmp / "docker"
            docker.write_text(r'''#!/usr/bin/env python3
from pathlib import Path
import json, os, sys
args = sys.argv[1:]
out = Path(os.environ["RUNNER_TEMP"]).parent
with (out / "docker.log").open("a") as stream:
    print(json.dumps(args), file=stream)
mode = os.getenv("STUB_FAILURE")
if args[0] == "run":
    assert "--pull=never" in args and args[args.index("--network")+1] == "none"
    scratch = Path(args[args.index("--mount")+1].split("src=")[1].split(",dst=")[0])
    assert args[args.index("--entrypoint")+1:args.index("--entrypoint")+3] == ["kagami", "candidate:123"]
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
        assert args[args.index("--image")+1] == "candidate:123"
        (scratch / "compose.yml").write_text("generated")
elif args[0] == "compose":
    if args[1:] == ["version"]:
        sys.exit(0)
    if args.count("-f") == 1:
        assert args[-2:] == ["config", "--quiet"]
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
            directory = tmp / "prepared localnet"
            options = ["--prepare", str(directory)] if prepare else []
            if mode == "existing":
                directory.mkdir()
                (directory / "compose.yml").write_text("keep this")
            result = subprocess.run(
                [str(SCRIPT), *options, "candidate:123"], cwd=tmp, text=True, capture_output=True,
                timeout=30, env={**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}",
                                 "RUNNER_TEMP": str(runner), "STUB_FAILURE": mode,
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

    def test_all_snapshots_then_prepared_startup(self):
        result, calls = self.run_smoke()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(sum("--print" in call for call in calls), 3)
        self.assertEqual(sum("config" in call for call in calls), 4)
        self.assertIn("up", calls[-2])
        self.assertIn("down", calls[-1])

    def test_incomplete_bundle_or_snapshot_drift_cannot_launch(self):
        for failure in ("peer3.toml", "snapshot"):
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
