"""Host-only tests. All adb subprocesses are mocked."""

import hashlib
import io
from pathlib import Path
import struct
import tempfile
import unittest
from unittest.mock import patch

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
            return f"{digest}  {path}"
        return ""

    def assert_cleaned(self):
        commands = [call[-1] for call in self.calls if call[0] == "shell"]
        self.assertTrue(commands[-1].endswith(f"rmdir {self.remote}"))
        self.assertIn(f"cd {self.remote} &&", commands[-1])
        self.assertNotIn("*", commands[-1])
        self.assertFalse(any("get-serialno" in cmd for cmd in commands))

    def test_exact_command_and_public_outputs(self):
        self.assertEqual(pixel.main(self.argv), 0)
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
