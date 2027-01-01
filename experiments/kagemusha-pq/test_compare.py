"""Local validation tests for the evidence reader. No device or benchmark runs."""

from contextlib import redirect_stdout
import hashlib
from io import StringIO
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import compare


class CompareTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.run = Path(tmp.name)
        self.path = self.run / "pixel.log"
        self.args = SimpleNamespace(run=self.run, model="Test model", report_only=False,
                                    require_envelope=False, peak_limit_mib=768, pin="a" * 64,
                                    prover_columns=False)

    def test_memory_and_device_mismatch_are_refused_before_other_files(self):
        for ram in (3145728, 4194305, 7787844):
            self.path.write_text(f"Test model api=37 MemTotal={ram} kB\n")
            with self.assertRaisesRegex(ValueError, "physical 4 GB"):
                compare.pq(self.args)
        self.path.write_text("Test model api=37 MemTotal: 7787844 kB\nworkers=4\n")
        for model, profile in (("Test", (37, 7787844)), ("Test model", (36, 7787844)),
                               ("Test model", (37, 3750000))):
            with self.assertRaisesRegex(ValueError, "record 1"):
                compare.spartan(self.path, model, profile)
        self.path.write_text("Test model api=37 MemTotal: 7787844 kB\nworkers=8\n")
        with self.assertRaisesRegex(ValueError, "workers=4"):
            compare.spartan(self.path, "Test model", (37, 7787844))

    def test_export_digest_names_and_first_round_lengths_are_independent(self):
        folder = self.run / "public"
        folder.mkdir()
        lines = []
        for name in compare.pixel.PUBLIC:
            path = folder / name
            path.write_bytes(name.encode())
            lines.append(f"verified public/{name} bytes={len(name)} sha256={compare.pixel.sha256(path)}")
        self.path.write_text("\n".join(lines))
        # Only the first two legs have retained exports.
        frames = [(12, 12, 11)] * 2 + [(12, 9, 16), (12, 17, 22)]
        compare.exports(compare.Log(self.path), folder, frames)
        with self.assertRaisesRegex(ValueError, "length differs"):
            compare.exports(compare.Log(self.path), folder, [(11, 12, 11), frames[1]])
        (folder / "payment1.bin").write_bytes(b"x" * 12)
        with self.assertRaisesRegex(ValueError, "payment1"):
            compare.exports(compare.Log(self.path), folder, frames)
        (folder / "unlisted").touch()
        with self.assertRaisesRegex(ValueError, "ten exported"):
            compare.exports(compare.Log(self.path), folder, frames)

    def test_round_requires_both_legs_replay_and_nested_times(self):
        def stage(name, us=1):
            return f"stage={name} wall_us={us} vm_hwm_kib=123"

        lines = ["round=1"]
        lines.extend(stage(s) for s in "issue verify_grant bootstrap_0 bootstrap_1 load".split())
        for leg in (1, 2):
            lines.extend(stage(s) for s in "request send receive acknowledge".split())
            lines.append("request_bytes=1 payment_bytes=2 credit_bytes=3")
            lines.append(stage(f"leg_{leg}", 4 + leg))
        lines.extend(stage(s) for s in "redeem_0 redeem_1 settle_0 settle_1".split())
        lines.extend((compare.REPLAY, stage("round", 20)))
        text = "\n".join(lines)
        self.path.write_text(text)
        self.assertEqual(compare.pq_round(compare.Log(self.path), 1)[0], 5)
        for old, new in (("replay_rejected=true", "replay_rejected=false"),
                         ("leg_2", "leg_1"), ("wall_us=5 ", "wall_us=3 "),
                         ("vm_hwm_kib=123", "vm_hwm_kib=na"), ("round=1", "round=2")):
            self.path.write_text(text.replace(old, new))
            with self.assertRaises(ValueError):
                compare.pq_round(compare.Log(self.path), 1)

    def test_fresh_processes_require_distinct_grants_and_retain_worst_peak(self):
        self.args.spartan = [self.path] * 3
        self.args.additional_run = [self.path]
        with self.assertRaisesRegex(ValueError, "3 to 10"):
            compare.fresh_processes(self.args)
        self.args.additional_run.append(self.path)
        profile = (37, 3700000)
        samples = [(profile, compare.Measurements([t], 100, [(1, 2, 3)] * 2,
                                                  geometry=(32768, 159848))) for t in (5, 14, 12)]
        runs = [data for _, data in samples]
        runs[1].cached_peak = 769 * 2**20
        control = compare.Measurements([15, 16, 13], 100, [(2, 3, 4)] * 3)
        with patch("compare.pq", side_effect=samples), patch("compare.pixel.sha256", return_value="same"):
            with self.assertRaisesRegex(ValueError, "Repeated PQ"):
                compare.fresh_processes(self.args)
        with patch("compare.pq", side_effect=samples), patch("compare.pixel.sha256", side_effect="abc"), \
                patch("compare.controls", return_value=control), redirect_stdout(StringIO()) as captured:
            self.assertEqual(compare.compare(self.args), 1)
            self.assertIn("PQ first_exchange_us=5,14,12", captured.getvalue())
            self.assertIn("memory=FAIL", captured.getvalue())
        for bad in [((38, 3700000), runs[1]), (profile, control)]:
            with patch("compare.pq", side_effect=[samples[0], bad]), patch("compare.pixel.sha256", return_value="a"):
                with self.assertRaisesRegex(ValueError, "profile changed"):
                    compare.fresh_processes(self.args)

    def test_repeated_or_unqualified_spartan_control_is_refused(self):
        self.args.spartan = [self.path] * 3
        run = (100, 200, (1, 2, 3), ("hash",), True)
        with patch("compare.spartan", return_value=run), self.assertRaisesRegex(ValueError, "Repeated"):
            compare.controls(self.args, (37, 3700000))
        for hashes, workers in (((), True), (("hash",), False), (("changed",), True)):
            rows = [run, (101, *run[1:]), (102, *run[1:3], hashes, workers)]
            with patch("compare.spartan", side_effect=rows), self.assertRaises(ValueError):
                compare.controls(self.args, (37, 3700000))

    def paired_log(self):
        args = self.args
        args.executable = self.run / "exe"
        args.setup = self.run / "setup"
        args.columns = self.run / "columns"
        args.setup.write_bytes(b"approved setup")
        args.columns.write_bytes(b"public columns")
        args.setup_sha384 = hashlib.sha384(args.setup.read_bytes()).hexdigest()
        args.columns_sha384 = hashlib.sha384(args.columns.read_bytes()).hexdigest()
        identity = f"pin={args.pin} rows=32768 proof_bytes=175016 workers=4 gates=[]"
        verified = f"verified columns.bin bytes=14 sha384={args.columns_sha384}"
        lines = [
            "Test model api=37 MemTotal=3810000 kB", "executable_sha256=abc rounds=3",
            f"verified setup.bin bytes=14 sha384={args.setup_sha384}", verified,
            "Executable verified. Starting local proof run.",
            "stage=open_setup wall_us=1 vm_hwm_kib=15",
            "stage=build_prover wall_us=2 vm_hwm_kib=18", identity,
            "program_exit_status=0",
        ]
        for label in ("verifier", "cached_verifier"):
            lines.extend([f"{label}_begin=true", "stage=open_setup wall_us=3 vm_hwm_kib=10"])
            if label == "cached_verifier":
                lines.append("stage=install_columns wall_us=4 vm_hwm_kib=33")
            lines.extend([identity, "stage=settle_0 wall_us=1 vm_hwm_kib=12",
                          "stage=settle_1 wall_us=1 vm_hwm_kib=14", compare.REPLAY,
                          "verified_leg=1", "verified_leg=2", "stage=verify_public wall_us=5 vm_hwm_kib=22",
                          f"{label}_exit_status=0"])
        lines.extend(["process=prover observed_process_vm_hwm_kib=18 process_peak_limit_mib=1",
                      "Removed temporary handset files.", "exit_status=0"])
        return "\n".join(lines), verified

    def test_prover_columns_must_match_the_pinned_mode_in_every_process(self):
        args = self.args
        data, verified = self.paired_log()
        cached = data.replace(verified, verified + "\nprover_columns=true")
        with patch("compare.pixel.executable_digest", return_value="abc"), \
                patch("compare.pq_round", return_value=(20, [(1, 2, 3)] * 2)), patch("compare.exports"):
            self.path.write_text(cached)
            with self.assertRaisesRegex(ValueError, "Executable"):
                compare.pq(args)
            args.prover_columns = True
            self.assertEqual(compare.pq(args)[1].prepare_us, 3)
            self.path.write_text(data)
            with self.assertRaisesRegex(ValueError, "prover_columns=true"):
                compare.pq(args)
            self.path.write_text(cached.replace("rounds=3", "rounds=1"))
            other = self.run / "other"
            other.mkdir()
            (other / "pixel.log").write_text(data.replace("rounds=3", "rounds=1"))
            args.additional_run = [other, other]
            args.spartan = [self.path] * 3
            with patch("compare.pixel.sha256", return_value="a"), self.assertRaisesRegex(
                    ValueError, "prover_columns=true"):
                compare.fresh_processes(args)
            self.path.write_text(cached)
            args.columns.write_bytes(b"other columns")
            with self.assertRaisesRegex(ValueError, "SHA-384 mismatch"):
                compare.pq(args)
            args.columns = args.columns_sha384 = None
            with self.assertRaisesRegex(ValueError, "--prover-columns requires"):
                compare.pq(args)

    def test_paired_verifier_logs_match_input_files_and_isolate_process_peaks(self):
        args = self.args
        data, verified = self.paired_log()
        with patch("compare.pixel.executable_digest", return_value="abc"), \
                patch("compare.pq_round", return_value=(20, [(1, 2, 3)] * 2)), patch("compare.exports"):
            self.path.write_text(data)
            with self.assertRaisesRegex(ValueError, "one round"):
                compare.pq(args, fresh=True)
            self.path.write_text(data.replace("rounds=3", "rounds=1"))
            with self.assertRaisesRegex(ValueError, "3 to 10"):
                compare.pq(args)
            self.assertEqual(compare.pq(args, fresh=True)[1].times, [20])
            self.path.write_text(data)
            _, result = compare.pq(args)
            self.assertEqual((result.peak, result.verifier_peak, result.cached_peak),
                             (18*1024, 22*1024, 33*1024))
            self.assertEqual((result.cached_open_us, result.install_us, result.cached_audit_us), (3, 4, 5))
            for old, new in ((verified, verified.replace("bytes=14", "bytes=15")),
                             ("cached_verifier_begin=true", "verifier_begin=true"),
                             ("stage=install_columns", "stage=open_setup"),
                             ("cached_verifier_exit_status=0", "cached_verifier_exit_status=1"),
                             ("vm_hwm_kib=33", "vm_hwm_kib=na"),
                             ("wall_us=5 ", "wall_us=1 ")):
                self.path.write_text(data.replace(old, new))
                with self.subTest(old=old), self.assertRaises(ValueError):
                    compare.pq(args)
            self.path.write_text(data)
            args.columns.write_bytes(b"other columns")
            with self.assertRaisesRegex(ValueError, "SHA-384 mismatch"):
                compare.pq(args)
            args.columns = None
            with self.assertRaisesRegex(ValueError, "supplied together"):
                compare.pq(args)
            args.columns_sha384 = None
            with self.assertRaises(ValueError):
                compare.pq(args)
            uncached = data[:data.index("cached_verifier_begin")] + data[data.index("process=prover"):]
            self.path.write_text(uncached.replace(verified + "\n", ""))
            self.assertEqual(compare.pq(args)[1].cached_peak, 0)

    def test_handoff_charges_companions_and_preserves_leg_totals(self):
        # Byte counts only. Each envelope independently reaches 10,033
        # including its own framing but the maxima occur in different legs.
        frames = [(5837, 7884, 9948), (5836, 7885, 9949)]
        with redirect_stdout(StringIO()) as log:
            self.assertEqual(compare.handoff_budget(frames), (0, 0, 0))
        self.assertIn("exchange_bytes=23670 scope=signed_records", log.getvalue())
        self.assertIn("role=payment signed_bytes=7885 overhead_bytes=2148 "
                      "message_bytes=10033 signed_limit=7885 margin_bytes=0", log.getvalue())
        with redirect_stdout(StringIO()):
            self.assertEqual(compare.handoff_budget([(5838, 7886, 9950)]), (-1, -1, -1))
            self.assertEqual(compare.handoff_budget([(9932, 9123, 9949)], account=1, payer=810),
                             (0, 0, 0))

    def test_handoff_rejects_missing_or_out_of_range_sizes(self):
        for frames in ([], [(1, 2)], [(1, 2, 3, 4)], [(1, 0, 3)], [(1, True, 3)],
                       [(1, 2, compare.pixel.MAX_PUBLIC + 1)]):
            with self.assertRaises(ValueError):
                compare.handoff_budget(frames)
        for options in (dict(account=0), dict(account=4097), dict(payer=0), dict(payer=2049)):
            with self.assertRaises(ValueError):
                compare.handoff_budget([(1, 2, 3)], **options)

    def test_distinct_thresholds_use_medians_and_maxima(self):
        # Arithmetic boundaries only. The CLI requires complete retained evidence.
        control = compare.Measurements([10, 11, 12], 123, [(1, 2, 3)] * 3)
        frames = [
            (1, 9000, 7000), (1, 9500, 7600),
            (1, 9100, 6900), (1, compare.CAP + 1, 7550),
            (1, 8990, 7200), (1, compare.CAP, 7800),
        ]
        pq = compare.Measurements([11, 10, 90], 768 * 2**20, frames)
        with patch("compare.pq", return_value=((37, 3700000), pq)), \
                patch("compare.controls", return_value=control), redirect_stdout(StringIO()) as log:
            self.assertEqual(compare.compare(self.args), 0)
            self.assertIn("overage_bytes=1 envelope=FAIL", log.getvalue())
            self.assertIn("PQ leg_1 payment_bytes=9000,9100,8990 min=8990 median=9000 max=9100", log.getvalue())
            self.assertIn("PQ leg_2 payment_bytes=9500,10035,10034 min=9500 median=10034 max=10035", log.getvalue())
            self.assertIn("PQ leg_2 total_bytes=17101,17586,17835", log.getvalue())
            self.assertIn("projected_ipm1 role=payment signed_bytes=10035", log.getvalue())
            self.assertIn("target_max=10033 overage_bytes=2 payment=FAIL", log.getvalue())
            self.args.require_envelope = True
            self.assertEqual(compare.compare(self.args), 1)
            frames[3] = (1, 10033, 10034)
            self.assertEqual(compare.compare(self.args), 1)
            self.assertIn("overage_bytes=0 envelope=PASS", log.getvalue())
            self.assertIn("target_max=10033 overage_bytes=1 payment=FAIL", log.getvalue())
            frames[5] = (1, 10033, 7800)
            self.assertEqual(compare.compare(self.args), 0)
            self.assertIn("target_max=10033 overage_bytes=0 payment=PASS", log.getvalue())
            frames[0] = (1, 10034, 7000)
            self.assertEqual(compare.compare(self.args), 1)
            self.args.require_envelope = False
            pq.peak += 1
            self.assertEqual(compare.compare(self.args), 1)
            pq.peak -= 1
            pq.verifier_peak = pq.peak + 1
            self.assertEqual(compare.compare(self.args), 1)
            self.assertIn("process_budget_mib=768 memory=FAIL", log.getvalue())
            pq.verifier_peak -= 1
            pq.prepare_us, pq.verify_open_us, pq.audit_us = 54, 6, 103
            self.assertEqual(compare.compare(self.args), 0)
            self.assertIn("PQ prover preparation_us=54", log.getvalue())
            self.assertIn("open_setup_us=6 verify_public_us=103", log.getvalue())
            pq.cached_peak = pq.peak + 1
            pq.cached_open_us, pq.install_us, pq.cached_audit_us = 2, 50, 105
            self.assertEqual(compare.compare(self.args), 1)
            pq.cached_peak -= 1
            self.assertEqual(compare.compare(self.args), 0)
            self.assertIn("PQ cached verifier max_vm_hwm_mib=768.000 open_setup_us=2 "
                          "install_columns_us=50 verify_public_us=105 total_us=157", log.getvalue())
            pq.times[1] = 12
            self.assertEqual(compare.compare(self.args), 1)


if __name__ == "__main__":
    unittest.main()
