"""Safety and exit status tests for scripts/run_100tps_profile_localnet.sh."""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


REPO_ROOT = Path(__file__).resolve().parents[2]
SCRIPT = REPO_ROOT / "scripts" / "run_100tps_profile_localnet.sh"


class Run100TpsProfileLocalnetSafetyTest(unittest.TestCase):
    def test_script_parses(self) -> None:
        subprocess.run(["bash", "-n", str(SCRIPT)], check=True)

    def test_only_logger_level_is_advertised_and_accepted(self) -> None:
        help_result = subprocess.run(
            ["bash", str(SCRIPT), "--logger-level", "info", "--help"],
            check=True, capture_output=True, text=True,
        )
        self.assertIn("--logger-level", help_result.stdout)
        self.assertNotIn("--rust-log", help_result.stdout)
        result = subprocess.run(
            ["bash", str(SCRIPT), "--rust-log", "info", "--help"],
            check=False, capture_output=True, text=True,
        )
        self.assertEqual(result.returncode, 2)
        self.assertIn("Unknown option: --rust-log", result.stderr)

    def test_load_wait_uses_ps_liveness_without_sigkill(self) -> None:
        text = SCRIPT.read_text(encoding="utf-8")

        self.assertIn("pid_is_running()", text)
        self.assertIn("wait_for_pid_with_timeout()", text)
        self.assertIn("command -v ps >/dev/null 2>&1 || return 0", text)
        self.assertIn('ps -p "$pid" -o pid=', text)
        self.assertIn("while pid_is_running \"$pid\"; do", text)
        self.assertIn('kill -TERM "$pid" 2>/dev/null || true', text)
        self.assertIn(
            "pid ${pid} is still running after TERM; leaving it visible",
            text,
        )
        self.assertNotIn("kill -0", text)
        self.assertNotIn("kill -9", text)
        self.assertNotIn("kill -KILL", text)

    def run_with_stand_ins(
        self, load: str, curl: str, *options: str, clock_step: int = 0
    ) -> tuple[subprocess.CompletedProcess[str], Path]:
        """Run the script with stand-ins for Cargo, the localnet launcher, curl and tx_load.py.

        With a clock step, every reading of the clock in seconds is that much later than the last.
        """
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        root = Path(folder.name)
        scripts, binaries = root / "scripts", root / "bin"
        scripts.mkdir()
        binaries.mkdir()
        shutil.copy2(SCRIPT, scripts / SCRIPT.name)
        launcher = (
            "#!/bin/sh\nset -eu\n"
            "while [ \"$1\" != --out-dir ]; do shift; done\n"
            "mkdir \"$2\"\n"
            "echo 'torii_url = \"http://127.0.0.1:40233/\"' > \"$2/client.toml\"\n"
            "printf '#!/bin/sh\\ntouch stopped\\n' > \"$2/stop.sh\"\n"
            "chmod 700 \"$2/stop.sh\"\n"
        )
        clock = (
            "#!/bin/sh\n"
            f"[ \"$1\" = +%s ] && [ {clock_step} -gt 0 ] || exec /bin/date \"$@\"\n"
            f"now=$(($(cat '{root}/clock' 2>/dev/null || echo 0) + {clock_step}))\n"
            f"echo $now | tee '{root}/clock'\n"
        )
        for path, text in [
            (binaries / "date", clock),
            (scripts / "deploy_localnet.sh", launcher),
            (binaries / "cargo", "#!/bin/sh\nexit 0\n"),
            (binaries / "curl", f"#!/bin/sh\n{curl}\n"),
            # The script gives the load ten seconds before it profiles.
            (binaries / "sleep", "#!/bin/sh\nexec /bin/sleep 0.05\n"),
        ]:
            path.write_text(text, encoding="utf-8")
            path.chmod(0o700)
        (scripts / "tx_load.py").write_text(load, encoding="utf-8")
        result = subprocess.run(
            ["bash", str(scripts / SCRIPT.name), "--out-base", str(root / "network"),
             "--artifact-base", str(root / "artifacts"), "--target-dir", str(root / "target"), *options],
            env={**os.environ, "PATH": f"{binaries}{os.pathsep}{os.environ['PATH']}",
                 "PYTHON_BIN": sys.executable, "IROHA_DIR": str(root)},
            capture_output=True, text=True, timeout=60, check=False,
        )
        return result, root

    def test_success_needs_a_finished_load_and_a_profile(self) -> None:
        result, root = self.run_with_stand_ins("print('done')\n", "echo profile")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(list(root.glob("artifacts/*/pprof_peer0.pb.gz"))), 2)
        for mode in ("permissioned", "npos"):
            self.assertTrue((root / f"network-{mode}" / "stopped").exists())

    def test_failed_load_fails_the_run_and_stops_the_network(self) -> None:
        result, root = self.run_with_stand_ins("raise SystemExit(73)\n", "echo profile")
        self.assertEqual(result.returncode, 1)
        self.assertIn("tx_load failed for permissioned (status 73)", result.stderr)
        self.assertTrue((root / "network-permissioned" / "stopped").exists())
        self.assertFalse((root / "network-npos").exists())

    def test_load_that_outlives_its_limit_fails_the_run(self) -> None:
        result, _ = self.run_with_stand_ins(
            "import time\ntime.sleep(300)\n", "echo profile",
            "--mode", "npos", clock_step=1_000)
        self.assertEqual(result.returncode, 1)
        self.assertIn("tx_load failed for npos (status 124)", result.stderr)

    def test_missing_profile_fails_the_run(self) -> None:
        for curl in ("exit 22", "exit 0"):
            with self.subTest(curl=curl):
                result, root = self.run_with_stand_ins("print('done')\n", curl, "--mode", "permissioned")
                self.assertEqual(result.returncode, 1)
                self.assertIn("no pprof profile was captured", result.stderr)
                self.assertEqual(list(root.glob("artifacts/*/pprof_peer0.pb.gz")), [])


if __name__ == "__main__":
    unittest.main()
