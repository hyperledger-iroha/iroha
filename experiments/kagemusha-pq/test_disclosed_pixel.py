"""Host-only tests of the disclosed-history runner. All USB actions are mocked."""

import hashlib
import io
from pathlib import Path
import shlex
import struct
import tempfile
import unittest
from unittest.mock import MagicMock, patch

import disclosed_pixel as runner
import pixel


class RunnerChecks:
    """Exercise the same capture, verification and cleanup guarantees for each profile."""

    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.exe = self.root / f"{self.program_name} test"
        elf = bytearray(64)
        elf[:7] = b"\x7fELF\x02\x01\x01"
        struct.pack_into("<HH", elf, 16, 3, 183)
        self.exe.write_bytes(elf)
        self.device_hash = pixel.sha256(self.exe)
        self.prop = {
            "getprop ro.product.model": "Pixel 6",
            "getprop ro.build.version.sdk": "37",
            "grep '^MemTotal:' /proc/meminfo": "MemTotal: 7787844 kB",
        }
        self.files = {name: bytes([i]) * high
                      for i, (name, (_, high)) in enumerate(runner.BOUNDS.items())}
        self.pulls = []
        self.operations = []
        self.outputs = {}
        self.errors = {}
        self.remote = None
        self.cleanup = []
        self.usb = self.mock("pixel.adb", side_effect=self.adb)
        self.mock("pixel.subprocess.Popen", side_effect=self.program)
        self.mock("pixel.subprocess.run", side_effect=AssertionError("unexpected USB process"))
        self.mock("sys.stdout", new_callable=io.StringIO)
        self.mock("sys.stderr", new_callable=io.StringIO)

    def mock(self, target, **options):
        override = patch(target, **options)
        self.addCleanup(override.stop)
        return override.start()

    def adb(self, operation, *args):
        if operation == "push":
            self.assertEqual(args, (str(self.exe.resolve()), f"{self.remote}/{self.program_name}"))
            return ""
        if operation == "pull":
            name = Path(args[0]).name
            self.assertEqual(args[0], f"{self.remote}/out/{name}")
            self.pulls.append(name)
            Path(args[1]).write_bytes(self.files[name])
            return ""
        self.assertEqual((operation, args[0]), ("shell", "-T"))
        command = args[1]
        if command in self.prop:
            return self.prop[command]
        if "mktemp " in command:
            self.assertIn(f"/data/local/tmp/kagemusha-{self.program_name}-", command)
            self.remote = command.split()[-1][:-8] + "abcdefgh"
            return self.remote
        if "rm -f " in command:
            self.cleanup.append(command)
            self.assertIn(f"test ! -L {self.remote} && cd {self.remote} && test ! -L out", command)
            self.assertTrue(command.endswith(f"rmdir {self.remote}"))
            self.assertCountEqual(command.split("rm -f ")[1].split(" &&")[0].split(),
                                  [self.program_name, *(f"out/{name}" for name in self.files)])
            return ""
        if "stat -c" in command:
            name = Path(command.split()[-1]).name
            self.assertIn(f"test ! -L {self.remote}/out/{name}", command)
            return str(len(self.files[name]))
        if command.startswith("sha256sum "):
            path = command.split()[-1]
            digest = self.device_hash
            if path != f"{self.remote}/{self.program_name}":
                digest = hashlib.sha256(self.files[Path(path).name]).hexdigest()
            return f"{digest}  {path}"
        self.assertTrue(command.startswith(("chmod 700 ", "test -d ")), command)
        return ""

    def program(self, argv, **kwargs):
        self.assertEqual(argv[:-1], ["adb", "-d", "shell", "-T"])
        prefix = f"cd {self.remote} && umask 077 && exec env RAYON_NUM_THREADS=4 "
        prefix += f"RUST_MIN_STACK=16777216 ./{self.program_name} "
        self.assertTrue(argv[-1].startswith(prefix))
        self.assertTrue(argv[-1].endswith(" 2>&1"))
        args = shlex.split(argv[-1][len(prefix):-5])
        self.operations.append(args)
        command = args[0]
        if command == "verify":
            self.assertCountEqual(self.pulls, self.files)
        result = MagicMock()
        child = result.__enter__.return_value
        success = f"{self.native}\nnative evidence\n{command}_ok=true\n"
        child.stdout = io.StringIO(self.outputs.get(command, success))
        child.wait.side_effect = lambda: self.errors.get(command, 0)
        return result

    def invoke(self, *flags):
        self.out = self.root / f"output {self.usb.call_count}"
        return self.entry.main([str(self.exe), str(self.out), *flags])

    def test_three_fresh_processes_pulled_anchors_and_bounded_records(self):
        self.assertEqual(self.invoke(), 0)
        digests = [hashlib.sha256(self.files[n]).hexdigest()
                   for n in ("pins.bin", "scope.bin", "grant.bin")]
        self.assertEqual(self.operations, [["run", "out"], ["verify", "out", *digests], ["stress"]])
        public = self.out / "public"
        self.assertEqual({p.name: p.read_bytes() for p in public.iterdir()}, self.files)
        self.assertEqual(len(self.files), 11)
        log = (self.out / "pixel.log").read_text()
        self.assertIn("Pixel 6 api=37 MemTotal=7787844 kB", log)
        self.assertIn(self.wrapper, log)
        self.assertEqual(log.count(self.native), 3)
        self.assertIn(f"executable_sha256={self.device_hash}", log)
        self.assertEqual(log.count("native evidence\n"), 3)
        self.assertEqual(log.count("verified public/"), 11)
        self.assertTrue(log.endswith("Removed temporary handset files.\nexit_status=0\n"))
        self.assertEqual(len(self.cleanup), 1)

    def test_invalid_binary_existing_directory_or_invalid_model_never_uses_usb(self):
        with self.assertRaises(SystemExit):
            self.invoke("--model", "Pixel 6\n")
        with self.assertRaises(SystemExit):
            self.entry.main([str(self.exe), str(self.root)])
        self.exe.write_bytes(b"host executable")
        with self.assertRaises(SystemExit):
            self.invoke()
        self.usb.assert_not_called()

    def test_bad_device_or_temp_path_never_pushes_or_removes(self):
        for key, bad in zip(self.prop, ("Pixel 6 Pro", "bad", "MemTotal: 0 kB")):
            with self.subTest(key=key), patch.dict(self.prop, {key: bad}):
                self.assertEqual(self.invoke(), 1)
                self.assertIsNone(self.remote)
        with patch("pixel.shell", side_effect=[*self.prop.values(), "/data/local/tmp/../tmp"]):
            self.assertEqual(self.invoke(), 1)
        self.assertEqual(self.cleanup, [])
        self.assertTrue(all(call.args[0] == "shell" for call in self.usb.call_args_list))

    def test_binary_transfer_mismatch_and_cancellation_clean_up(self):
        self.device_hash = "0" * 64
        self.assertEqual(self.invoke(), 1)
        self.assertEqual(self.operations, [])
        self.device_hash = pixel.sha256(self.exe)
        with patch("pixel.stream", side_effect=KeyboardInterrupt):
            self.assertEqual(self.invoke(), 130)
        self.assertEqual(len(self.cleanup), 2)

    def test_exact_lengths_and_strict_frame_cap_before_download(self):
        for name, length in (("pins.bin", 7807), ("scope.bin", 33), ("grant.bin", 36865),
                             ("request2.bin", 0), ("payment1.bin", 10034), ("exit1.bin", 10034)):
            with self.subTest(name=name), patch.dict(self.files, {name: bytes(length)}):
                self.assertEqual(self.invoke(), 1)
                self.assertFalse((self.out / "public").exists())
        self.assertEqual(self.pulls, [])
        self.assertEqual(len(self.cleanup), 6)

    def test_corruption_during_pull_or_verification_rejects_export(self):
        with patch("pixel.sha256", side_effect=[self.device_hash, "0" * 64]):
            self.assertEqual(self.invoke(), 1)
            self.assertFalse((self.out / "public").exists())
            self.assertEqual(self.operations, [["run", "out"]])
        self.pulls.clear()
        original = runner.manifest

        def changed(remote):
            if self.pulls:
                self.files["credit1.bin"] = b"changed"
            return original(remote)

        with patch("disclosed_pixel.manifest", side_effect=changed):
            self.assertEqual(self.invoke(), 1)
        self.assertNotIn(["stress"], self.operations)
        self.assertFalse((self.out / "public").exists())
        self.assertEqual(len(self.cleanup), 2)

    def test_every_marker_and_native_status_are_required_before_publication(self):
        for index, name in enumerate(("run", "verify", "stress")):
            for output, error in (("", 0), (f"{name}_ok=true\n", 9),
                                  (f"{name}_ok=true\n{name}_ok=true\n", 0)):
                with self.subTest(name=name, output=output, error=error):
                    self.pulls.clear()
                    self.operations.clear()
                    self.outputs = {name: f"{self.native}\n{output}"}
                    self.errors = {name: error}
                    self.assertEqual(self.invoke(), 1)
                    self.assertEqual(len(self.operations), index + 1)
                    self.assertEqual(list(self.out.iterdir()), [self.out / "pixel.log"])
                    log = (self.out / "pixel.log").read_text()
                    self.assertIn(f"{name}_exit_status={error}", log)
                    self.assertTrue(log.endswith("exit_status=1\n"))
        self.assertEqual(len(self.cleanup), 9)

    def test_require_exact_profile_in_every_process(self):
        for index, name in enumerate(("run", "verify", "stress")):
            for profile in ("", self.other, self.native.replace("workers=4", "workers=1"),
                            f"{self.native}\n{self.native}"):
                with self.subTest(name=name, profile=profile):
                    self.pulls.clear()
                    self.operations.clear()
                    self.outputs = {name: f"{profile}\n{name}_ok=true\n"}
                    self.assertEqual(self.invoke(), 1)
                    self.assertEqual(len(self.operations), index + 1)
                    self.assertFalse((self.out / "public").exists())
        self.assertEqual(len(self.cleanup), 12)


class DisclosedPixelTests(RunnerChecks, unittest.TestCase):
    entry = runner
    program_name = "disclosed"
    wrapper = "profile=disclosed_history private=false workers=4"
    native = "profile=disclosed_v1 workers=4 private_proof=false"
    other = "profile=event_approvals_v1 workers=4 private_proof=false"


if __name__ == "__main__":
    unittest.main()
