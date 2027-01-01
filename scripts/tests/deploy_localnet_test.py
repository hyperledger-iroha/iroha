"""Offline launch and safety tests for scripts/deploy_localnet.sh."""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "deploy_localnet.sh"


class DeployLocalnetShellSafetyTest(unittest.TestCase):
    def _run_network(self, *args: str, default_output: bool = False, **overrides: str):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        root = Path(temporary.name)
        workspace = root / "workspace"
        (workspace / "scripts").mkdir(parents=True)
        tools = workspace / "target" / "debug"
        tools.mkdir(parents=True)
        for path, code in {
            workspace / "scripts" / "cargo_fast.sh": r"""#!/bin/sh
printf '%s\n' "$@" > "$STUB_ROOT/build"
exit "${BUILD_STATUS:-0}"
""",
            tools / "iroha": r"""#!/bin/sh
echo "$@" >> ledger
case "$*" in *"tools address convert "*) echo test-recipient ;; esac
""",
            tools / "iroha3d": r"""#!/bin/sh
test "$1" = --config && test -s "$2" && test "$3" = --check-config || exit 91
echo "$2" >> "$STUB_ROOT/config-checks"
if [ "$(basename "$2")" = "$REJECT_CONFIG" ]; then exit 92; fi
""",
            tools / "kagami": r"""#!/usr/bin/env python3
import json, os, sys
from pathlib import Path
args = sys.argv[1:]
if args[0] == "keys":
    out = Path(args[args.index("--out-dir") + 1])
    out.mkdir()
    (out / "public.key").write_text("test-recipient-key")
    sys.exit(0)
assert args[:2] == ['localnet', 'generate']
print("client_account: test-sender")
root = Path(args[args.index('--out-dir') + 1])
root.mkdir(exist_ok=True)
assert not any(root.iterdir())
(root / 'args').write_text(json.dumps(args))
(root / 'genesis.signed.nrt').touch()
(root / 'start.sh').write_text('#!/bin/sh\ntest -x "$IROHAD_BIN"\n')
(root / 'stop.sh').write_text('#!/bin/sh\ntouch stopped\n')
for index in range(4):
    pipeline = os.environ.get('STUB_PIPELINE', '') if index % 2 else ''
    (root / f'peer{index}.toml').write_text(pipeline + '[queue]\ncapacity = 42\n')
""",
            root / "curl": r"""#!/bin/sh
for url in "$@"; do :; done
echo "$url" >> requests
case "$url" in
  */status/blocks)
    if [ "$(wc -l < requests)" -ge 4 ]; then echo "${FINAL_HEIGHT:-1}"; else echo 1; fi ;;
  */v1/assets/aliases/resolve)
    printf '{"asset_definition_id":"6TEAJqbb8oEPmLncoNiMRbLEK6tw","alias":"xor#universal","asset_name":"%s"}' "${ASSET_NAME_STUB:-XOR}" ;;
  *) exit 90 ;;
esac
""",
        }.items():
            path.write_text(code)
            path.chmod(0o700)
        result = subprocess.run(
            [str(SCRIPT), "--iroha-dir", "workspace",
             *([] if default_output else ["--out-dir", "network"]),
             "--target-dir", "target", "--queue-capacity", "128", *args],
            env={**os.environ, "PATH": f"{root}:{os.environ['PATH']}",
                 "TMPDIR": str(root), "STUB_ROOT": str(root), "SKIP_TOOL_BUILD": "false", **overrides},
            cwd=root, capture_output=True, text=True, timeout=45,
        )
        return root, result

    def test_default_launch_uses_a_fresh_private_directory_each_time(self):
        root, first = self._run_network("--no-build", default_output=True)
        self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
        second = subprocess.run(
            first.args, cwd=root, capture_output=True, text=True, timeout=20,
            env={**os.environ, "PATH": f"{root}:{os.environ['PATH']}",
                 "TMPDIR": str(root), "STUB_ROOT": str(root)},
        )
        self.assertEqual(second.returncode, 0, second.stdout + second.stderr)
        networks = list(root.glob("iroha-localnet-*"))
        self.assertEqual(len(networks), 2)
        for network in networks:
            self.assertEqual(network.stat().st_mode & 0o777, 0o700)
            self.assertTrue((network / "args").exists())
            self.assertIn(f"Client config: {network}/client.toml", first.stdout + second.stdout)

    def test_force_preserves_the_previous_network_if_build_fails(self):
        root, first = self._run_network("--no-build")
        self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
        failed = subprocess.run(
            [str(SCRIPT), "--iroha-dir", "workspace", "--out-dir", "network", "--force", "--fast"],
            cwd=root, capture_output=True, text=True, timeout=20,
            env={**os.environ, "STUB_ROOT": str(root), "SKIP_TOOL_BUILD": "false", "BUILD_STATUS": "89"},
        )
        self.assertEqual(failed.returncode, 89, failed.stdout + failed.stderr)
        self.assertNotIn("Stopping existing Iroha peers", failed.stdout)
        self.assertTrue((root / "network/genesis.signed.nrt").exists())

    def test_force_rechecks_the_original_directory_after_build(self):
        root, first = self._run_network("--no-build")
        self.assertEqual(first.returncode, 0, first.stdout + first.stderr)
        build = root / "workspace/scripts/cargo_fast.sh"
        build.write_text("#!/bin/sh\nset -e\nmv ../network ../original\nmkdir ../network\n")
        result = subprocess.run(
            [str(SCRIPT), "--iroha-dir", "workspace", "--out-dir", "network", "--force", "--fast"],
            cwd=root, capture_output=True, text=True, timeout=20,
            env={**os.environ, "SKIP_TOOL_BUILD": "false"},
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("changed during the build", result.stderr)
        self.assertTrue((root / "original/genesis.signed.nrt").exists())
        self.assertTrue((root / "network").is_dir())

    def test_native_generation_options_reach_kagami(self):
        options = [
            "--validator-algorithm", "ml-dsa", "--extra-accounts", "3",
            "--asset-definition-id", "66owaQmAQMuHxPzxUN3bqZ6FJfDa",
            "--asset-definition-id", "7EAD8EFYUx1aVKZPUU1fyKvr8dF1",
            "--npos-epoch-blocks", "8",
        ]
        root, result = self._run_network("--no-build", "--consensus-mode", "npos", *options)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        args = json.loads((root / "network/args").read_text())
        self.assertEqual(args[2:2 + len(options)], options)
        self.assertEqual(args[args.index("--consensus-mode") + 1], "npos")

    def test_fast_build_split_and_ready_committee(self) -> None:
        root, result = self._run_network("--fast", "--fast-zero-debug",
                                         "--base-api-port", "29121", "--base-p2p-port", "29121")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        build = (root / "build").read_text().splitlines()
        self.assertEqual(build[:4], ["--zero-debug", "--", "build", "--locked"])
        output = root / "network"
        args = json.loads((output / "args").read_text())
        self.assertNotIn("--seed", args)
        api = int(args[args.index("--base-api-port") + 1])
        p2p = int(args[args.index("--base-p2p-port") + 1])
        self.assertGreaterEqual(abs(api - p2p), 4)
        self.assertEqual((output / "requests").read_text().splitlines(), [
            *(f"http://127.0.0.1:{api + i}/status/blocks" for i in range(4)),
            f"http://127.0.0.1:{api}/v1/assets/aliases/resolve",
        ])
        self.assertEqual((output / "peer0.toml").stat().st_mode & 0o777, 0o600)
        self.assertIn("capacity = 128", (output / "peer0.toml").read_text())
        self.assertFalse((output / "stopped").exists())

    def test_ivm_cache_limit_written_to_every_final_peer_config(self):
        existing = "[pipeline]\nivm_cache_max_bytes = 42\nivm_execution_max_bytes = 12345\n"
        root, result = self._run_network("--no-build", "--ivm-cache-max-bytes", "268435456",
                                         STUB_PIPELINE=existing)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        for index in range(4):
            text = (root / "network" / f"peer{index}.toml").read_text()
            self.assertEqual(text.count("[pipeline]"), 1)
            self.assertEqual(text.count("ivm_cache_max_bytes"), 1)
            self.assertIn("ivm_cache_max_bytes = 268435456", text)
            self.assertIn("capacity = 128", text)
            if index % 2:
                self.assertIn("ivm_execution_max_bytes = 12345", text)

    def test_invalid_ivm_cache_limit_fails_before_generation(self):
        for value in ("-1", "01", "4\n[other]"):
            with self.subTest(value=value):
                root, result = self._run_network("--no-build", "--ivm-cache-max-bytes", value)
                self.assertNotEqual(result.returncode, 0)
                self.assertFalse((root / "network").exists())

    def test_optional_smoke_registers_transfers_and_reads_the_generated_accounts(self):
        root, result = self._run_network("--no-build", "--smoke-transfer")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        calls = (root / "network" / "ledger").read_text().splitlines()
        self.assertEqual(len(calls), 5)
        self.assertTrue(all("--fee-payer authority" in line for line in calls))
        self.assertIn("account register --id test-recipient", calls[1])
        self.assertIn("ledger asset get --definition", calls[2])
        self.assertIn("ledger asset transfer --definition", calls[3])
        self.assertIn("--account test-sender --to test-recipient --quantity 1", calls[3])
        self.assertIn("ledger asset get --definition", calls[4])
        self.assertIn("--account test-recipient", calls[4])

    def test_invalid_final_validator_config_prevents_any_launch(self):
        root, result = self._run_network("--no-build", REJECT_CONFIG="peer3.toml")
        self.assertEqual(result.returncode, 92, result.stdout + result.stderr)
        self.assertEqual(len((root / "config-checks").read_text().splitlines()), 4)
        self.assertFalse((root / "network" / "requests").exists())
        self.assertFalse((root / "network" / "stopped").exists())

    def test_no_build_waits_for_final_peer_and_cleans_up_on_timeout(self) -> None:
        root, result = self._run_network("--no-build", "--timeout", "2", "--seed", "dev", FINAL_HEIGHT="0")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Peer 3 did not report a committed block", result.stderr)
        self.assertFalse((root / "build").exists())
        output = root / "network"
        args = json.loads((output / "args").read_text())
        self.assertEqual(args[args.index("--seed") + 1], "dev")
        self.assertTrue((output / "stopped").exists())
        self.assertNotIn("aliases/resolve", (output / "requests").read_text())

    def test_alias_failure_also_stops_own_network(self) -> None:
        root, result = self._run_network("--no-build", ASSET_NAME_STUB="other")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("expected asset_name XOR", result.stderr)
        self.assertTrue((root / "network" / "stopped").exists())

    def test_skip_build_alias_is_rejected(self) -> None:
        result = subprocess.run(
            [str(SCRIPT), "--skip-build", "--help"],
            capture_output=True, text=True, timeout=10,
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("Unknown option: --skip-build", result.stderr)

    def test_bad_args_and_force_cannot_erase_an_unrelated_directory(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            marker = Path(directory) / "unrelated"
            marker.write_text("keep")
            for args in ([], ["--base-api-port", "65534"], ["--timeout", "0"], ["--seed"]):
                result = subprocess.run(
                    [str(SCRIPT), "--no-build", "--out-dir", directory, "--force", *args],
                    capture_output=True, text=True, timeout=10,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertEqual(marker.read_text(), "keep")

    def test_force_rejects_linked_localnet_originals(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / "network"
            output.mkdir(mode=0o700)
            for name in ("peer0.toml", "start.sh", "stop.sh"):
                (output / name).touch(mode=0o600)
            original = root / "original"
            original.write_text("keep")
            (output / "genesis.signed.nrt").symlink_to(original)
            result = subprocess.run(
                [str(SCRIPT), "--no-build", "--out-dir", str(output), "--force"],
                capture_output=True, text=True, timeout=10,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("linked or non-private localnet file", result.stderr)
            self.assertTrue((output / "genesis.signed.nrt").is_symlink())
            self.assertEqual(original.read_text(), "keep")

    def test_current_generator_keeps_committed_fee_policy_out_of_peer_config(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            generator = root / "kagami"
            generator.write_text('''#!/usr/bin/env python3
from pathlib import Path
import sys
assert sys.argv[1:3] == ['localnet', 'generate']
assert sys.argv[sys.argv.index('--block-cadence-ms') + 1] == '5000'
root = Path(sys.argv[sys.argv.index('--out-dir') + 1])
root.mkdir()
(root / 'peer0.toml').write_text('[pipeline]\\nivm_execution_max_bytes = 16777216\\n')
(root / 'start.sh').write_text('#!/bin/sh\\nexit 92\\n')
(root / 'stop.sh').write_text('#!/bin/sh\\nexit 0\\n')
''')
            generator.chmod(0o700)
            output = root / 'network'
            result = subprocess.run(
                ['bash', str(SCRIPT), '--iroha-dir', str(REPO_ROOT),
                 '--out-dir', str(output), '--no-build', '--block-cadence-ms', '5000'],
                env={**os.environ, 'KAGAMI_BIN': str(generator),
                     'IROHAD_BIN': '/usr/bin/true', 'IROHA_BIN': '/usr/bin/true'},
                capture_output=True, text=True, timeout=30,
            )
            self.assertEqual(result.returncode, 92, result.stdout + result.stderr)
            self.assertEqual((output / 'peer0.toml').read_text(),
                             '[pipeline]\nivm_execution_max_bytes = 16777216\n')

    def test_script_parses(self) -> None:
        subprocess.run(["bash", "-n", str(SCRIPT)], check=True)

    def test_builtin_xor_asset_verification_cannot_be_skipped(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")
        self.assertNotIn("SKIP_ASSET_CHECK", text)
        self.assertIn("Verifying built-in XOR fee alias", text)
        for flag in ("--skip-asset-check", "--skip-asset-register"):
            self.assertNotIn(flag, text)
            rejected = subprocess.run(
                ["bash", str(SCRIPT), flag], capture_output=True, text=True, timeout=10
            )
            self.assertEqual(rejected.returncode, 2)
            self.assertIn(f"Unknown option: {flag}", rejected.stderr)
        for helper in ("run_10k_localnet.sh", "run_100tps_profile_localnet.sh", "run_localnet_memory_guard.py"):
            self.assertNotIn("--skip-asset-register", (REPO_ROOT / "scripts" / helper).read_text(encoding="utf-8"))

    def test_force_cleanup_uses_guarded_pid_ownership_checks(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")
        self.assertIn("pid_matches_localnet_peer()", text)
        self.assertIn("pid_is_running()", text)
        self.assertIn("command -v ps >/dev/null 2>&1 || return 0", text)
        self.assertIn("stop_existing_localnet()", text)
        self.assertIn('grep -F -- "--config $config_path"', text)
        self.assertIn('kill "$pid" 2>/dev/null || true', text)
        self.assertNotIn("kill -0", text)
        self.assertNotIn('kill -9 "$pid"', text)
        self.assertNotIn("kill -KILL", text)
        self.assertNotIn("&& ./stop.sh 2>/dev/null", text)
        self.assertIn(
            "Stopping existing Iroha peers in $OUT_DIR with guarded pid ownership checks",
            text,
        )
        self.assertIn(
            "Out-dir $OUT_DIR still has live or mismatched pidfiles; not removing it.",
            text,
        )
        self.assertIn(
            "Refusing to remove existing out-dir while localnet peer",
            text,
        )
        self.assertIn(
            "live pid $pid does not match $config_path",
            text,
        )

    def test_10k_perf_profile_caps_kura_hot_cache(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")
        self.assertIn("--kura-blocks-in-memory <N>", text)
        self.assertIn("IROHA_LOCALNET_KURA_BLOCKS_IN_MEMORY", text)
        self.assertIn("10k-*)", text)
        self.assertIn("KURA_BLOCKS_IN_MEMORY=32", text)
        self.assertIn("blocks_in_memory = \" blocks", text)

    def test_peer_count_fails_closed_to_sumeragi_committee_geometry(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")
        self.assertIn("PEERS < 4 || PEERS > 31", text)
        self.assertIn("(PEERS - 1) % 3 != 0", text)
        self.assertIn("exact Sumeragi 3f + 1 committee", text)

    def test_cadence_override_uses_the_signed_genesis_block_cadence_flag(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")
        self.assertIn("--block-cadence-ms)", text)
        self.assertIn('KAGAMI_ARGS+=(--block-cadence-ms "$BLOCK_CADENCE_MS")', text)

    def test_tool_binaries_share_one_cargo_build_invocation(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")
        start = text.index("build_tool_bins() {")
        end = text.index("\n}", start)
        build_function = text[start:end]

        self.assertEqual(build_function.count('"${cargo_runner[@]}" build'), 1)
        for package_and_binary in (
            "-p iroha_kagami --bin kagami",
            "-p irohad --bin iroha3d",
            "-p iroha_cli --bin iroha",
        ):
            self.assertIn(package_and_binary, build_function)


if __name__ == "__main__":
    unittest.main()
