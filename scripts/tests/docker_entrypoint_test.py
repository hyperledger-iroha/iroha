"""Tests for scripts/docker_entrypoint.sh."""

from __future__ import annotations

import os
import stat
import subprocess
import tempfile
import tomllib
import unittest
from pathlib import Path


ENTRYPOINT_PATH = Path(__file__).resolve().parents[1] / "docker_entrypoint.sh"


class DockerEntrypointTest(unittest.TestCase):
    """Exercises the image entrypoint without requiring a Docker build."""

    def setUp(self) -> None:
        self._tempdir = tempfile.TemporaryDirectory()
        self.addCleanup(self._tempdir.cleanup)
        self.temp_path = Path(self._tempdir.name)
        self.bin_dir = self.temp_path / "bin"
        self.bin_dir.mkdir()
        self.irohad_path = self.bin_dir / "irohad"
        self.irohad_path.write_text(
            "#!/usr/bin/env bash\n"
            "printf '%s\\n' \"$0\" \"$@\"\n",
            encoding="utf-8",
        )
        self.irohad_path.chmod(self.irohad_path.stat().st_mode | stat.S_IEXEC)

    def _run(self, *args: str, env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
        full_env = os.environ.copy()
        full_env["PATH"] = f"{self.bin_dir}:{full_env['PATH']}"
        if env:
            full_env.update(env)
        return subprocess.run(
            [str(ENTRYPOINT_PATH), *args],
            capture_output=True,
            text=True,
            env=full_env,
            check=False,
        )

    def test_defaults_to_plain_irohad_for_non_taira_profiles(self) -> None:
        result = self._run()

        self.assertEqual(result.returncode, 0)
        self.assertEqual(
            result.stdout.splitlines(),
            [str(self.irohad_path)],
        )

    def test_compose_persists_the_manifest_policy_and_budget(self) -> None:
        manifest = self.temp_path / "genesis.json"
        manifest.write_text(
            '{"consensus_mode":"Npos","crypto":{"allowed_signing":["ed25519","bls_normal"],'
            '"allowed_curve_ids":[1,3]}}',
            encoding="utf-8",
        )
        signed = self.temp_path / "genesis.signed.nrt"
        signed.write_bytes(b"signed")
        env = {
            "CONFIG_DIR": str(self.temp_path),
            "KURA_STORE_DIR": str(self.temp_path),
            "GENESIS_CONSENSUS_MODE": "",
            "GENESIS": str(signed),
        }
        result = self._run("--compose-peer", env=env)
        config = self.temp_path / "compose.toml"
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout.splitlines(), [str(self.irohad_path), "--config", str(config)])
        with config.open("rb") as f:
            data = tomllib.load(f)
        self.assertEqual(data["sumeragi"]["consensus_mode"], "npos")
        self.assertEqual(data["crypto"]["allowed_signing"], ["ed25519", "bls_normal"])
        self.assertEqual(data["crypto"]["curves"]["allowed_curve_ids"], [1, 3])
        self.assertEqual(data["confidential"], {"enabled": True, "assume_valid": False})
        self.assertTrue(data["zk"]["halo2"]["enabled"])
        with config.open("a", encoding="utf-8") as f:
            f.write("[nexus.storage]\\nlocal_budget_bytes = 1000000\\n")
        before = config.read_bytes()
        self.assertEqual(self._run("--compose-peer", env=env).returncode, 0)
        self.assertEqual(config.read_bytes(), before)

    def test_compose_waits_for_signed_genesis_before_starting(self) -> None:
        # A follower without Compose health checks can start before signing.
        (self.temp_path / "genesis.json").write_text("{}", encoding="utf-8")
        (self.temp_path / "compose.toml").write_text("", encoding="utf-8")
        signed = self.temp_path / "genesis.signed.nrt"
        sleep = self.bin_dir / "sleep"
        sleep.write_text('#!/usr/bin/env bash\nprintf signed > "$GENESIS"\n', encoding="utf-8")
        sleep.chmod(sleep.stat().st_mode | stat.S_IEXEC)
        result = self._run(
            "--compose-peer",
            env={
                "CONFIG_DIR": str(self.temp_path),
                "KURA_STORE_DIR": str(self.temp_path),
                "GENESIS": str(signed),
            },
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(signed.read_bytes(), b"signed")
        self.assertEqual(result.stdout.splitlines()[0], str(self.irohad_path))

    def test_compose_rejects_an_incomplete_policy_without_persisting_it(self) -> None:
        (self.temp_path / "genesis.json").write_text('{"consensus_mode":"Npos"}', encoding="utf-8")
        result = self._run(
            "--compose-peer",
            env={"CONFIG_DIR": str(self.temp_path), "KURA_STORE_DIR": str(self.temp_path)},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse((self.temp_path / "compose.toml").exists())
        self.assertEqual(result.stdout, "")

    def test_defaults_to_taira_boot_command(self) -> None:
        config_path = self.temp_path / "config.toml"
        runtime_config_path = self.temp_path / "runtime-config.toml"
        genesis_path = self.temp_path / "genesis.json"
        config_path.write_text("# config\nchain = \"taira\"\n", encoding="utf-8")
        genesis_path.write_text("{}\n", encoding="utf-8")

        result = self._run(
            env={
                "IROHA_IMAGE_CONFIG_PROFILE": "taira",
                "IROHA_TAIRA_CONFIG": str(config_path),
                "IROHA_TAIRA_RUNTIME_CONFIG": str(runtime_config_path),
                "IROHA_TAIRA_GENESIS": str(genesis_path),
            }
        )

        self.assertEqual(result.returncode, 0)
        self.assertEqual(runtime_config_path.read_text(encoding="utf-8"), config_path.read_text(encoding="utf-8"))
        self.assertEqual(
            result.stdout.splitlines(),
            [
                str(self.irohad_path),
                "--sora",
                "--config",
                str(runtime_config_path),
                "--genesis-manifest-json",
                str(genesis_path),
            ],
        )

    def test_signed_genesis_override_updates_runtime_config(self) -> None:
        config_path = self.temp_path / "config.toml"
        runtime_config_path = self.temp_path / "runtime-config.toml"
        genesis_path = self.temp_path / "genesis.json"
        signed_genesis_path = self.temp_path / "genesis.signed.nrt"
        config_path.write_text(
            "\n".join(
                [
                    "chain = \"taira\"",
                    "",
                    "[genesis]",
                    "public_key = \"ed0120DEADBEEF\"",
                    "",
                    "[logger]",
                    "level = \"info\"",
                    "",
                ]
            ),
            encoding="utf-8",
        )
        genesis_path.write_text("{}\n", encoding="utf-8")
        signed_genesis_path.write_bytes(b"norito")

        result = self._run(
            env={
                "IROHA_IMAGE_CONFIG_PROFILE": "taira",
                "IROHA_TAIRA_CONFIG": str(config_path),
                "IROHA_TAIRA_RUNTIME_CONFIG": str(runtime_config_path),
                "IROHA_TAIRA_GENESIS": str(genesis_path),
                "IROHA_TAIRA_SIGNED_GENESIS": str(signed_genesis_path),
            }
        )

        self.assertEqual(result.returncode, 0)
        rendered = runtime_config_path.read_text(encoding="utf-8")
        self.assertIn(f'file = "{signed_genesis_path}"', rendered)
        self.assertIn('public_key = "ed0120DEADBEEF"', rendered)
        self.assertEqual(
            result.stdout.splitlines(),
            [
                str(self.irohad_path),
                "--sora",
                "--config",
                str(runtime_config_path),
                "--genesis-manifest-json",
                str(genesis_path),
            ],
        )

    def test_explicit_command_overrides_profile_defaults(self) -> None:
        result = self._run(
            "bash",
            "-lc",
            "printf 'override\\n'",
            env={"IROHA_IMAGE_CONFIG_PROFILE": "taira"},
        )

        self.assertEqual(result.returncode, 0)
        self.assertEqual(result.stdout, "override\n")

    def test_taira_mode_requires_rendered_config(self) -> None:
        genesis_path = self.temp_path / "genesis.json"
        genesis_path.write_text("{}\n", encoding="utf-8")

        result = self._run(
            env={
                "IROHA_IMAGE_CONFIG_PROFILE": "taira",
                "IROHA_TAIRA_CONFIG": str(self.temp_path / "missing-config.toml"),
                "IROHA_TAIRA_GENESIS": str(genesis_path),
            }
        )

        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing Taira config", result.stderr)


if __name__ == "__main__":
    unittest.main()
