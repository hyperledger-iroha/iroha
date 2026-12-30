"""Offline command and safety tests for scripts/training_script_2.sh."""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "training_script_2.sh"


class TrainingScriptLocalnetSafetyTest(unittest.TestCase):
    def setUp(self) -> None:
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name) / "training workspace"
        self.script = self.root / "scripts" / SCRIPT.name
        self.script.parent.mkdir(parents=True)
        shutil.copy(SCRIPT, self.script)
        stubs = {
            "cargo": 'printf "%s\\n" "$@" > "$STUB_ROOT/build"',
            "scripts/cargo_fast.sh": 'printf "%s\\n" "$@" > "$STUB_ROOT/fast-build"',
            "sleep": 'echo "sleep $1" >> "$STUB_ROOT/events"',
            "iroha3d": r"""
test "$1" = --config && test -s "$2" && test "$3" = --check-config || exit 91
echo "check $2" >> "$STUB_ROOT/events"
test "${2##*/}" != "${REJECT_CONFIG:-}"
""",
            "kagami": r"""
test "$3" = --out-dir || test "$3" = --base-config
case "$1 $2" in
  "localnet generate")
    printf '%s\n' "$@" > "$STUB_ROOT/generate"
    mkdir "$4"
    echo 1 > "$STUB_ROOT/height"
    printf 'torii_url = "http://127.0.0.1:29080/"\n[account]\npublic_key = "host"\n' > "$4/client.toml"
    for i in 0 1 2 3; do
      printf '[torii]\naddress = "addr:127.0.0.1:2908%s#abcd"\n' "$i" > "$4/peer$i.toml"
    done
    printf '%s\n' '#!/bin/sh' 'test -x "$IROHAD_BIN" && echo start >> "$STUB_ROOT/events"' > "$4/start.sh"
    chmod 700 "$4/start.sh"
    ;;
  "advanced client-configs")
    test "$5" = --out-dir
    test "$7" = --seed-file
    grep -Eqx '[0-9a-f]{64}' "$8"
    test "$(wc -l < "$8")" -eq 1
    test "$(ls -ld "$8" | cut -c1-10)" = "-rw-------"
    test "$(ls -ld "$(dirname "$8")" | cut -c1-10)" = "drwx------"
    printf '%s\n' "$8" > "$STUB_ROOT/seed-file"
    mkdir "$6"
    for name in recipient sig1 sig2 sig3; do
      printf 'torii_url = "http://127.0.0.1:29080/"\n[account]\npublic_key = "%s"\n' "$name" > "$6/$name.toml"
    done
    ;;
  *) exit 92 ;;
esac
""",
            "curl": r"""
for url in "$@"; do :; done
case "$url" in */status) ;; *) exit 93 ;; esac
height=$(cat "$STUB_ROOT/height")
if [ "$url" = "${ZERO_PEER:-}" ]; then height=0; fi
echo "status $url $height" >> "$STUB_ROOT/events"
printf '{"blocks":%s,"commit_time_ms":5}\n' "$height"
""",
            "iroha": r"""
# The training client starts with an isolated environment.
STUB_ROOT=$(dirname "$0")
proposal=$(printf '%064d' 1)
instructions=$(printf '%064d' 3)
echo "$*" >> "$STUB_ROOT/events"
case "$*" in
  *"tools address convert "*) echo "account-$7"; exit 0 ;;
  *"account get "*) exit 0 ;;
  *"account meta get "*) cat "$STUB_ROOT/marker"; exit 0 ;;
  *"--emit-instructions "*"account meta set "*) cat > "$STUB_ROOT/marker"; echo '[]'; exit 0 ;;
esac
case "$*" in *"--fee-payer authority "*) ;; *) exit 94 ;; esac
case "$*" in
  *"ledger multisig register "*)
    echo 'multisig account id: training-multisig'
    if [ -e "$STUB_ROOT/CONFLICT" ]; then echo 'already exists with a different signatory policy' >&2; exit 1; fi
    touch "$STUB_ROOT/registered"
    ;;
  *"ledger multisig propose "*)
    test "$(cat)" = '[]'
    if [ -e "$STUB_ROOT/AMBIGUOUS" ]; then exit 95; fi
    if [ ! -e "$STUB_ROOT/MISSING_ID" ]; then echo "proposal_id: $proposal"; fi
    echo "instructions_hash: $instructions"
    ;;
  *"ledger multisig approve "*)
    case "$*" in
      *"--account training-multisig --proposal-id $proposal --instructions-hash $instructions") ;;
      *) exit 96 ;;
    esac
    ;;
  *"account register "*)
    if [ -e "$STUB_ROOT/registered" ]; then echo 'account already exists'; exit 1; fi
    ;;
  *"ledger asset mint "*|*"ledger asset transfer "*) ;;
  *) exit 97 ;;
esac
height=$(cat "$STUB_ROOT/height")
echo "$((height + 1))" > "$STUB_ROOT/height"
""",
        }
        for name, code in stubs.items():
            path = self.root / name
            path.write_text("#!/bin/sh\nset -eu\n" + code + "\n", encoding="utf-8")
            path.chmod(0o700)

    def launch(self, *args: str, **overrides: str) -> subprocess.CompletedProcess:
        for name in ("MISSING_ID", "CONFLICT", "AMBIGUOUS"):
            flag = self.root / name
            if overrides.pop(name, None):
                flag.touch()
            else:
                flag.unlink(missing_ok=True)
        return subprocess.run(
            ["bash", self.script, "--out-dir", self.root / "runs", "--auto-ports",
             "--ready-timeout", "3", "--height-timeout", "3", *args],
            cwd=self.root,
            env={
                **os.environ, "PATH": f"{self.root}{os.pathsep}{os.environ['PATH']}",
                "STUB_ROOT": str(self.root), "CARGO_TARGET_DIR": str(self.root / "target"),
                "KAGAMI_BIN": str(self.root / "kagami"), "IROHAD_BIN": "iroha3d",
                "IROHA_BIN": str(self.root / "iroha"), **overrides,
            },
            text=True,
            capture_output=True,
            timeout=25,
        )

    def test_every_searched_peer_log_message_is_printed_by_the_node(self) -> None:
        printed_by = {
            "Failed to bind TCP listener": "crates/iroha_p2p/src/lib.rs",
            "DAG fingerprint mismatch": "crates/irohad/src/main.rs",
        }
        patterns = re.findall(r'rg -n "([^"]+)" "\$run_dir"/peer', SCRIPT.read_text(encoding="utf-8"))
        searched = {message for pattern in patterns for message in pattern.split("|")}
        # The operating system's own text for an occupied address.
        searched.remove("Address already in use")
        self.assertEqual(searched, set(printed_by))
        for message, source in printed_by.items():
            self.assertIn(message, (REPO_ROOT / source).read_text(encoding="utf-8"))

    def test_fresh_training_starts_with_genesis_and_uses_current_cli(self) -> None:
        result = self.launch()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual(
            (self.root / "build").read_text().splitlines(),
            "build --locked --release -p iroha_kagami --bin kagami -p irohad --bin iroha3d "
            "-p iroha_cli --bin iroha".split(),
        )
        generated = (self.root / "generate").read_text().splitlines()
        self.assertEqual(generated[:2], ["localnet", "generate"])
        self.assertEqual(generated[generated.index("--asset-definition-id") + 1], "7EAD8EFYUx1aVKZPUU1fyKvr8dF1")
        events = (self.root / "events").read_text().splitlines()
        self.assertEqual(events.index("start"), 4)
        mint = next(i for i, line in enumerate(events) if "ledger asset mint" in line)
        before_mint = [s for s in events[:mint] if s.startswith("status ")]
        self.assertEqual(before_mint, [f"status http://127.0.0.1:2908{i}/status 1" for i in range(4)])
        for height in (2, 10):
            self.assertEqual(
                [s for s in events if s.startswith("status ") and s.endswith(f" {height}")],
                [f"status http://127.0.0.1:2908{i}/status {height}" for i in range(4)],
            )
        self.assertEqual(sum("xor#universal" in s for s in events), 3)
        proposals = [s.split("--proposal-nonce ")[-1] for s in events if "multisig propose" in s]
        self.assertEqual(len(proposals), 1)
        self.assertRegex(proposals[0], r"^[0-9a-f]{64}$")
        self.assertEqual((self.root / "marker").read_text(), f'"congratulations-{proposals[0]}"')
        self.assertEqual(sum("multisig approve" in s for s in events), 2)
        self.assertIn("final_height=14", result.stdout)
        # The client seed reached Kagami in an owner-only file that did not outlive the call.
        seed_file = Path((self.root / "seed-file").read_text().strip())
        self.assertTrue(seed_file.is_absolute())
        self.assertFalse(seed_file.parent.exists())
        self.assertNotIn("--seed-hex", SCRIPT.read_text(encoding="utf-8"))

        reused = self.launch("--no-build", "--reuse-run-dir")
        self.assertEqual(reused.returncode, 0, reused.stdout + reused.stderr)
        self.assertIn("canonical multisig account: training-multisig", reused.stdout)

        conflict = self.launch("--no-build", "--reuse-run-dir", CONFLICT="yes")
        self.assertEqual(conflict.returncode, 1, conflict.stdout + conflict.stderr)
        self.assertIn("different signatory policy", conflict.stderr)

    def test_fast_debug_build_and_rejected_config_do_not_start_peers(self) -> None:
        result = self.launch("--fast", "--fast-zero-debug", "--fast-no-incremental",
                             "--profile", "debug", REJECT_CONFIG="peer3.toml")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        build = (self.root / "fast-build").read_text().splitlines()
        self.assertEqual(build[:5], ["--zero-debug", "--no-incremental", "--", "build", "--locked"])
        self.assertNotIn("--release", build)
        self.assertNotIn("start", (self.root / "events").read_text())

    def test_all_peers_need_committed_genesis_before_traffic(self) -> None:
        result = self.launch("--no-build", "--ready-timeout", "1", ZERO_PEER="http://127.0.0.1:29083/status")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("readiness timeout", result.stderr)
        self.assertNotIn("ledger asset mint", (self.root / "events").read_text())
        self.assertFalse((self.root / "build").exists())

    def test_missing_proposal_id_stops_approvals_and_fails_the_run(self) -> None:
        result = self.launch("--no-build", MISSING_ID="yes")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        self.assertIn("missing proposal ID", result.stderr)
        self.assertNotIn("multisig approve", (self.root / "events").read_text())

    def test_ambiguous_proposal_is_never_resubmitted(self) -> None:
        result = self.launch("--no-build", AMBIGUOUS="yes")
        self.assertEqual(result.returncode, 1, result.stdout + result.stderr)
        events = (self.root / "events").read_text()
        self.assertEqual(events.count("multisig propose"), 1)
        self.assertNotIn("multisig approve", events)

    def test_invalid_committee_and_missing_values_fail_before_build(self) -> None:
        for args in [("--peers", "3"), ("--peers", "5"), ("--peers", "34"), ("--runs",), ("--out-dir",)]:
            with self.subTest(args=args):
                self.assertEqual(self.launch(*args).returncode, 2)
                self.assertFalse((self.root / "build").exists())

    def test_script_parses(self) -> None:
        subprocess.run(["bash", "-n", str(SCRIPT)], check=True)

    def test_stop_localnet_uses_guarded_pid_ownership_checks(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")
        self.assertIn("pid_matches_localnet_peer()", text)
        self.assertIn("pid_is_running()", text)
        self.assertIn("command -v ps >/dev/null 2>&1 || return 0", text)
        self.assertIn("stop_localnet()", text)
        self.assertIn('grep -F -- "--config $config_path"', text)
        self.assertIn('kill "$pid" 2>/dev/null || true', text)
        self.assertNotIn("kill -0", text)
        self.assertNotIn('kill -9 "$pid"', text)
        self.assertNotIn("kill -KILL", text)
        self.assertNotIn("&& ./stop.sh", text)
        self.assertNotIn("(cd \"$run_dir\" && ./stop.sh)", text)
        self.assertIn(
            "refusing to remove $run_dir while peer $peer_name pid $pid is still running",
            text,
        )
        self.assertIn(
            "run dir has live or mismatched pidfiles; not regenerating $run_dir",
            text,
        )
        self.assertIn(
            "live pid $pid does not match $config_path",
            text,
        )
        self.assertIn(
            'stop_localnet "$cleanup_run_dir" || true',
            text,
        )


if __name__ == "__main__":
    unittest.main()
