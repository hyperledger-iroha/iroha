"""Host-only tests. All adb subprocesses are mocked."""

import hashlib
import io
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import MagicMock, patch

import pixel


class PixelTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.exe = Path(tmp.name) / "pq"
        self.out = Path(tmp.name) / "new"
        elf = bytearray(64)
        elf[:7] = b"\x7fELF\x02\x01\x01"
        struct.pack_into("<HH", elf, 16, 3, 183)
        self.exe.write_bytes(elf)
        self.argv = [str(self.exe), str(self.out), "--pin", "a" * 64]
        self.calls = []
        self.model = "Pixel 6"
        self.memory_kib = 7787844
        self.digest = pixel.sha256(self.exe)
        self.public = b"public output"
        self.patch("pixel.subprocess.run", side_effect=AssertionError("unexpected process"))
        self.patch("pixel.adb", side_effect=self.adb)
        self.popen = self.patch("pixel.subprocess.Popen")
        self.child = self.popen.return_value.__enter__.return_value
        self.child.stdout = io.StringIO("proof progress\n")
        self.child.wait.return_value = 0
        self.patch("sys.stdout", new_callable=io.StringIO)
        self.patch("sys.stderr", new_callable=io.StringIO)

    def patch(self, name, **kwargs):
        mocked = patch(name, **kwargs)
        self.addCleanup(mocked.stop)
        return mocked.start()

    def adb(self, operation, *args):
        self.calls.append((operation, *args))
        if operation == "push" and args[1].endswith("/setup.bin"):
            self.assertEqual(Path(args[0]).read_bytes(), self.setup_data)
        if operation == "push" and args[1].endswith("/columns.bin"):
            self.assertEqual(Path(args[0]).read_bytes(), self.columns_data)
        if operation == "pull":
            Path(args[1]).write_bytes(self.public)
        if operation != "shell":
            return ""
        command = args[-1]
        if command == "getprop ro.product.model":
            return self.model
        if command == "getprop ro.build.version.sdk":
            return "37"
        if command == "grep '^MemTotal:' /proc/meminfo":
            return f"MemTotal: {self.memory_kib} kB"
        if "mktemp " in command:
            self.remote = command.split()[-1][:-8] + "abcd1234"
            return self.remote
        if "stat -c" in command:
            return str(len(self.public))
        if command.startswith("sha256sum "):
            path = command.split()[-1]
            digest = self.digest if path.endswith("/pq") else hashlib.sha256(self.public).hexdigest()
            if path.endswith("/setup.bin"):
                digest = self.setup_usb_digest
            if path.endswith("/columns.bin"):
                digest = self.columns_usb_digest
            return f"{digest}  {path}"
        return ""

    def setup_args(self, data=b"public setup"):
        self.setup_data = data
        path = self.exe.with_name("setup input")
        path.write_bytes(data)
        self.setup_usb_digest = hashlib.sha256(data).hexdigest()
        return ["--setup", str(path), "--setup-sha384", hashlib.sha384(data).hexdigest()]

    def columns_args(self, data=b"public columns"):
        self.columns_data = data
        path = self.exe.with_name("columns input")
        path.write_bytes(data)
        self.columns_usb_digest = hashlib.sha256(data).hexdigest()
        return ["--columns", str(path), "--columns-sha384", hashlib.sha384(data).hexdigest()]

    def assert_cleaned(self):
        commands = [call[-1] for call in self.calls if call[0] == "shell"]
        self.assertTrue(commands[-1].endswith(f"rmdir {self.remote}"))
        self.assertIn(f"cd {self.remote} &&", commands[-1])
        self.assertNotIn("*", commands[-1])
        self.assertFalse(any("get-serialno" in cmd for cmd in commands))

    def test_exact_command_and_public_outputs(self):
        self.assertEqual(pixel.main(self.argv), 0)
        self.assertEqual(self.popen.call_count, 1)
        self.assertNotIn("setup.bin", self.calls[-1][-1])
        cmd = self.popen.call_args.args[0]
        self.assertEqual(cmd[:4], ["adb", "-d", "shell", "-T"])
        self.assertIn("RAYON_NUM_THREADS=4 RUST_MIN_STACK=16777216 ./pq run "
                      + "a" * 64 + " 1 public 2>&1", cmd[-1])
        names = {"pins", "grant", "request1", "payment1", "credit1",
                 "request2", "payment2", "credit2", "exit0", "exit1"}
        pulls = [call[1] for call in self.calls if call[0] == "pull"]
        self.assertCountEqual(pulls, [f"{self.remote}/public/{name}.bin" for name in names])
        log = (self.out / "pixel.log").read_text()
        self.assertIn("proof progress\nprogram_exit_status=0", log)
        self.assertTrue(log.endswith("exit_status=0\n"))
        self.assert_cleaned()

    def test_setup_pair_and_independent_pin_checked_before_usb(self):
        flags = self.setup_args()
        link = self.exe.with_name("symlink")
        link.symlink_to(flags[1])
        for bad in (flags[:2], flags[2:], flags[:-1] + ["0" * 96], flags[:-1] + ["A" * 96],
                    flags[:-1] + ["a" * 95], ["--setup", str(link), *flags[2:]]):
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                pixel.main(self.argv + bad)
        for data in (b"", bytes(512 * 1024 + 1)):
            with self.assertRaises(SystemExit):
                pixel.main(self.argv + self.setup_args(data))
        self.assertFalse(self.out.exists())
        self.assertEqual(self.calls, [])
        self.popen.assert_not_called()

    def test_pinned_setup_runs_fresh_verifier_outside_prover_peak(self):
        flags = self.setup_args(bytes(512 * 1024))
        self.child.stdout = io.StringIO("stage=round wall_us=80 vm_hwm_kib=1024\n")
        verifier = MagicMock()
        verifier.stdout = io.StringIO("stage=verify_public wall_us=33 vm_hwm_kib=8192\n")
        verifier.wait.return_value = 0
        self.popen.return_value.__enter__.side_effect = [self.child, verifier]
        self.assertEqual(pixel.main(self.argv + flags + ["--peak-limit-mib", "1"]), 0)
        commands = [call.args[0][-1] for call in self.popen.call_args_list]
        self.assertEqual(len(commands), 2)
        env = "env RAYON_NUM_THREADS=4 RUST_MIN_STACK=16777216 ./pq "
        suffix = f"public setup.bin {flags[-1]} 2>&1"
        self.assertTrue(commands[0].endswith(f"{env}run {self.argv[-1]} 1 {suffix}"))
        self.assertTrue(commands[1].endswith(f"{env}verify {self.argv[-1]} {suffix}"))
        log = (self.out / "pixel.log").read_text()
        self.assertIn("program_exit_status=0\nverifier_begin=true\nstage=verify_public", log)
        self.assertIn("verifier_exit_status=0", log)
        self.assertIn("process=prover observed_process_vm_hwm_kib=1024", log)
        self.assertCountEqual((p.name for p in self.out.iterdir()), ["pixel.log", "public"])
        self.assertCountEqual((p.name for p in (self.out / "public").iterdir()), pixel.PUBLIC)
        self.assertIn("rm -f pq setup.bin ", self.calls[-1][-1])
        self.assert_cleaned()

    def test_setup_transfer_failure_cleans_without_running(self):
        flags = self.setup_args()
        self.setup_usb_digest = "0" * 64
        self.assertEqual(pixel.main(self.argv + flags), 1)
        self.popen.assert_not_called()
        self.assertIn("rm -f pq setup.bin ", self.calls[-1][-1])
        self.assertEqual(list(self.out.iterdir()), [self.out / "pixel.log"])
        self.assert_cleaned()

    def test_column_pair_is_bounded_pinned_and_requires_setup_before_usb(self):
        setup = self.setup_args()
        flags = self.columns_args()
        link = self.exe.with_name("linked columns")
        link.symlink_to(flags[1])
        for bad in (flags, setup + flags[:2], setup + flags[2:],
                    setup + flags[:-1] + ["0" * 96], setup + flags[:-1] + ["F" * 96],
                    setup + ["--columns", str(link), *flags[2:]]):
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                pixel.main(self.argv + bad)
        self.assertEqual(pixel.MAX_COLUMNS, 64 * 1024 * 1024)
        flags = self.columns_args(b"")
        with self.assertRaises(SystemExit):
            pixel.main(self.argv + setup + flags)
        with Path(flags[1]).open("wb") as f:
            f.truncate(pixel.MAX_COLUMNS + 1)
        with self.assertRaisesRegex(ValueError, "64 MiB"):
            pixel.pinned_columns(flags[1], flags[-1], self.setup_data)
        self.assertFalse(self.out.exists())
        self.assertEqual(self.calls, [])
        self.popen.assert_not_called()

    def test_columns_run_third_process_on_identical_records_and_clean_inputs(self):
        setup = self.setup_args()
        flags = self.columns_args()
        self.assertEqual(pixel.main(self.argv + setup + flags), 0)
        commands = [call.args[0][-1] for call in self.popen.call_args_list]
        self.assertEqual(len(commands), 3)
        self.assertNotIn("columns.bin", commands[0])
        suffix = f"./pq verify {self.argv[-1]} public setup.bin {setup[-1]}"
        self.assertTrue(commands[1].endswith(f"{suffix} 2>&1"))
        self.assertTrue(commands[2].endswith(f"{suffix} columns.bin {flags[-1]} 2>&1"))
        log = (self.out / "pixel.log").read_text()
        self.assertIn(f"verified columns.bin bytes={len(self.columns_data)} sha384={flags[-1]}", log)
        self.assertNotIn("prover_columns=", log)
        self.assertIn("verifier_exit_status=0\ncached_verifier_begin=true\n"
                      "cached_verifier_exit_status=0\nverified public/", log)
        self.assertIn("rm -f pq setup.bin columns.bin ", self.calls[-1][-1])
        self.assert_cleaned()

    def test_prover_columns_requires_both_pinned_inputs_before_usb(self):
        setup, columns = self.setup_args(), self.columns_args()
        for bad in ([], setup, columns, setup + columns[:2], setup + columns[2:],
                    setup[:-1] + ["0" * 96] + columns, setup + columns[:-1] + ["0" * 96]):
            with self.subTest(bad=bad), self.assertRaises(SystemExit):
                pixel.main(self.argv + ["--prover-columns"] + bad)
        self.assertFalse(self.out.exists())
        self.assertEqual(self.calls, [])
        self.popen.assert_not_called()

    def test_prover_columns_reuses_verified_snapshot_and_keeps_both_verifiers(self):
        setup, columns = self.setup_args(), self.columns_args()
        args = self.argv + setup + columns + ["--prover-columns", "--rounds", "3"]
        self.assertEqual(pixel.main(args), 0)
        commands = [call.args[0][-1] for call in self.popen.call_args_list]
        self.assertEqual(len(commands), 3)
        pin = self.argv[-1]
        base = f"public setup.bin {setup[-1]}"
        cached = f"{base} columns.bin {columns[-1]}"
        self.assertTrue(commands[0].endswith(f"./pq run {pin} 3 {cached} 2>&1"))
        self.assertTrue(commands[1].endswith(f"./pq verify {pin} {base} 2>&1"))
        self.assertTrue(commands[2].endswith(f"./pq verify {pin} {cached} 2>&1"))
        transfers = [c for c in self.calls if c[0] == "push" and c[2].endswith("/columns.bin")]
        self.assertEqual(len(transfers), 1)
        log = (self.out / "pixel.log").read_text()
        self.assertIn(f"verified columns.bin bytes={len(self.columns_data)} sha384={columns[-1]}\n"
                      "prover_columns=true\nExecutable verified. Starting local proof run.", log)
        self.assert_cleaned()

    def test_prover_columns_rejection_never_retries_without_cache(self):
        self.child.wait.return_value = 13
        args = self.argv + self.setup_args() + self.columns_args() + ["--prover-columns"]
        self.assertEqual(pixel.main(args), 13)
        self.assertEqual(self.popen.call_count, 1)
        self.assertFalse((self.out / "public").exists())
        self.assert_cleaned()

    def test_column_transfer_mismatch_cleans_without_execution(self):
        args = self.argv + self.setup_args() + self.columns_args()
        self.columns_usb_digest = "0" * 64
        self.assertEqual(pixel.main(args), 1)
        self.popen.assert_not_called()
        self.assertIn("rm -f pq setup.bin columns.bin ", self.calls[-1][-1])
        self.assert_cleaned()

    def test_cached_verifier_failure_is_fatal(self):
        self.child.wait.side_effect = [0, 0, 29]
        self.assertEqual(pixel.main(self.argv + self.setup_args() + self.columns_args()), 29)
        self.assertIn("cached_verifier_exit_status=29", (self.out / "pixel.log").read_text())
        self.assertFalse((self.out / "public").exists())
        self.assert_cleaned()

    def test_changed_records_before_or_after_cached_verification_are_rejected(self):
        for count in (2, 3):
            out = self.out.with_name(f"changed-{count}")
            self.argv[1] = str(out)
            self.popen.reset_mock()
            snapshots = [{"pins.bin": (1, "a")}] * (count - 1) + [{"pins.bin": (1, "b")}]
            with self.subTest(count=count), patch("pixel.public_manifest", side_effect=snapshots):
                self.assertEqual(pixel.main(self.argv + self.setup_args() + self.columns_args()), 1)
            self.assertEqual(self.popen.call_count, count)
            self.assertIn("Public records changed", (out / "pixel.log").read_text())
            self.assertFalse((out / "public").exists())
            self.assert_cleaned()

    def test_failing_prover_skips_verification_and_cleans_setup(self):
        self.child.wait.return_value = 7
        self.assertEqual(pixel.main(self.argv + self.setup_args()), 7)
        self.assertEqual(self.popen.call_count, 1)
        self.assertIn("rm -f pq setup.bin ", self.calls[-1][-1])
        self.assert_cleaned()

    def test_failing_fresh_verifier_does_not_pull_and_cleans_setup(self):
        self.child.wait.side_effect = [0, 23]
        self.assertEqual(pixel.main(self.argv + self.setup_args()), 23)
        self.assertEqual(self.popen.call_count, 2)
        self.assertFalse((self.out / "public").exists())
        log = (self.out / "pixel.log").read_text()
        self.assertIn("verifier_exit_status=23", log)
        self.assertTrue(log.endswith("exit_status=23\n"))
        self.assertIn("rm -f pq setup.bin ", self.calls[-1][-1])
        self.assert_cleaned()

    def test_program_failure_does_not_pull(self):
        self.child.wait.return_value = 17
        self.assertEqual(pixel.main(self.argv + ["--rounds", "10"]), 17)
        self.assertFalse((self.out / "public").exists())
        self.assert_cleaned()

    def test_cancel_still_cleans(self):
        self.child.wait.side_effect = KeyboardInterrupt
        self.assertEqual(pixel.main(self.argv), 130)
        self.assert_cleaned()

    def test_bad_push_digest_never_executes(self):
        self.digest = "0" * 64
        self.assertEqual(pixel.main(self.argv), 1)
        self.popen.assert_not_called()
        self.assert_cleaned()

    def test_corrupt_download_is_removed(self):
        self.patch("pixel.sha256", side_effect=[self.digest, "0" * 64])
        self.assertEqual(pixel.main(self.argv), 1)
        self.assertEqual(list((self.out / "public").iterdir()), [])
        self.assert_cleaned()

    def test_bad_temporary_path_never_reaches_cleanup_or_push(self):
        self.patch("pixel.shell", side_effect=[
            "Pixel 6", "37", "MemTotal: 7787844 kB", "/data/local/tmp/../tmp",
        ])
        self.assertEqual(pixel.main(self.argv), 1)
        self.assertEqual(self.calls, [])
        self.popen.assert_not_called()

    def test_refuses_host_or_unstripped_executable(self):
        elf = bytearray(self.exe.read_bytes() + bytes(64))
        struct.pack_into("<Q", elf, 40, 64)
        struct.pack_into("<HH", elf, 58, 64, 1)
        struct.pack_into("<I", elf, 68, 2)
        for content in (elf, b"not an arm64 binary"):
            self.exe.write_bytes(content)
            with self.assertRaises(SystemExit):
                pixel.main(self.argv)
        self.assertEqual(self.calls, [])

    def test_wrong_phone_never_uses_storage(self):
        self.model = "Pixel 6 Pro"
        self.assertEqual(pixel.main(self.argv), 1)
        self.assertEqual(self.calls, [("shell", "-T", "getprop ro.product.model")])

    def test_selected_model_must_match_exactly(self):
        self.model = "Example 4GB Plus"
        self.assertEqual(pixel.main(self.argv + ["--model", "Example 4GB"]), 1)
        self.assertEqual(self.calls, [("shell", "-T", "getprop ro.product.model")])
        self.assertNotIn(self.model, (self.out / "pixel.log").read_text())

    def test_wrong_memory_class_stops_before_creating_remote_files(self):
        self.memory_kib = 4194305
        self.assertEqual(pixel.main(self.argv + ["--max-mem-kib", "4194304"]), 1)
        self.assertEqual(self.calls, [
            ("shell", "-T", "getprop ro.product.model"),
            ("shell", "-T", "getprop ro.build.version.sdk"),
            ("shell", "-T", "grep '^MemTotal:' /proc/meminfo"),
        ])
        self.popen.assert_not_called()

    def test_handset_and_process_memory_bounds_are_inclusive(self):
        self.model = "Example 4GB"
        self.memory_kib = 4194304
        self.child.stdout = io.StringIO(
            "stage=compile wall_us=130 vm_hwm_kib=10240\n"
            "stage=round wall_us=250 vm_hwm_kib=32768\n"
            "stage=round wall_us=220 vm_hwm_kib=65536\n"
        )
        self.assertEqual(pixel.main(self.argv + [
            "--model", self.model, "--max-mem-kib", "4194304",
            "--peak-limit-mib", "64", "--rounds", "2",
        ]), 0)
        log = (self.out / "pixel.log").read_text()
        self.assertIn("Example 4GB api=37 MemTotal=4194304 kB", log)
        self.assertIn("observed_process_vm_hwm_kib=65536 process_peak_limit_mib=64", log)
        self.assertIn("./pq run " + "a" * 64 + " 2 public", self.popen.call_args.args[0][-1])
        self.assert_cleaned()

    def test_peak_over_budget_keeps_evidence_and_cleans_device(self):
        self.child.stdout = io.StringIO(
            "stage=send wall_us=130 vm_hwm_kib=65537\n"
            "stage=round wall_us=250 vm_hwm_kib=65536\n"
        )
        self.assertEqual(pixel.main(self.argv + ["--peak-limit-mib", "64"]), 1)
        log = (self.out / "pixel.log").read_text()
        self.assertIn("program_exit_status=0", log)
        self.assertIn("observed_process_vm_hwm_kib=65537", log)
        self.assertTrue(log.endswith("exit_status=1\n"))
        self.assertCountEqual((p.name for p in (self.out / "public").iterdir()), pixel.PUBLIC)
        self.assert_cleaned()

    def test_missing_or_invalid_measurement_fails_closed_after_retrieval(self):
        sample = "stage=round wall_us=300 vm_hwm_kib=1000\n"
        for index, partial in enumerate((
            "", sample, sample + sample.replace("1000", "na"),
            sample + sample.replace("1000", "0"), sample + sample.replace("1000", "1GiB"),
            "stage=compile wall_us=20 vm_hwm_kib=na\n" + sample * 2,
        )):
            with self.subTest(index=index):
                out = self.out.with_name(f"case-{index}")
                self.argv[1] = str(out)
                self.child.stdout = io.StringIO(partial)
                self.assertEqual(pixel.main(self.argv + ["--peak-limit-mib", "64", "--rounds", "2"]), 1)
                self.assertCountEqual((p.name for p in (out / "public").iterdir()), pixel.PUBLIC)
                self.assertIn("Missing or invalid process VmHWM", (out / "pixel.log").read_text())
                self.assert_cleaned()

    def test_bad_arguments_and_existing_directory_do_not_touch_usb(self):
        for args in (self.argv[:-1] + ["A" * 64], self.argv + ["--rounds", "0"],
                     self.argv + ["--rounds", "11"], self.argv[:-2],
                     self.argv + ["--model", ""], self.argv + ["--model", "a\nb"],
                     self.argv + ["--max-mem-kib", "0"], self.argv + ["--peak-limit-mib", "-1"]):
            with self.assertRaises(SystemExit):
                pixel.main(args)
        self.out.mkdir()
        with self.assertRaises(SystemExit):
            pixel.main(self.argv)
        self.assertEqual(self.calls, [])


if __name__ == "__main__":
    unittest.main()
