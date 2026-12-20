"""Parser fixtures only. No handset, native program or proof generation."""

from contextlib import redirect_stdout
from io import StringIO
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import compare
import disclosed_compare as dc
import pixel


DIGEST = "a" * 64
PROFILE = "profile=disclosed_v1 workers=4 private_proof=false"
STRESS_BYTES = [(4562, 5721), (5786, 6945), (7010, 8169), (8234, 8267), (8332, 8365),
                (8430, 8463), (8528, 8561), (8626, 8659), (8724, 8757), (8593, 8724)]


def replay(path, n):
    capture_fixture(
        path, n, "profile=disclosed_history private=false workers=4", PROFILE,
        [(3479, 4562, 5720), (3479, 5785, 5818)], (5819, 5786),
        [(3479, *pair) for pair in STRESS_BYTES],
        f"wallets=4 events=32 transfers=10 reserve={2**128-1} retained=10 "
        "payment_peak_bytes=8724 frame_peak_bytes=8758 exit_peak_bytes=8758",
    )


def capture_fixture(path, n, wrapper, profile, legs, exits, stress, summary):
    """Write a parser fixture using explicit expectations independent of the size model."""
    public = path / "public"
    public.mkdir(parents=True)

    def stage(name, t):
        return f"stage={name} wall_us={t} vm_hwm_kib=32768"

    def exchange(name, request, payment, credit):
        return [stage(name, 8 + n),
                f"exchange={name} request_us=1 send_us=2 receive_us=3 acknowledge_us=2 "
                f"request_bytes={request} payment_bytes={payment} credit_bytes={credit}"]

    lines = ["Pixel 6 api=37 MemTotal=7787844 kB",
             wrapper, f"executable_sha256={DIGEST}",
             "run_begin=true", profile, stage("prepare", 10), *exchange("leg_1", *legs[0]),
             stage("through_first_ack", 22), *exchange("leg_2", *legs[1]),
             compare.REPLAY, stage("all_money", 40), "run_ok=true", "run_exit_status=0"]
    sizes = (7808, 32, 33332, *legs[0], *legs[1], *exits)
    for i, (name, size) in enumerate(zip(dc.BOUNDS, sizes)):
        p = public / name
        p.write_bytes(bytes([i + n * 16]) * size)
        lines.append(f"verified public/{name} bytes={size} sha256={pixel.sha256(p)}")
    lines.extend(["verify_begin=true", profile, "verified_leg=1", "verified_leg=2", compare.REPLAY,
                  stage("verify_public", 16), "verify_ok=true", "verify_exit_status=0",
                  "stress_begin=true", profile])
    for i, pair in enumerate(stress, 1):
        lines.extend(exchange(f"stress_{i}", *pair))
    lines.extend([summary, stage("stress", 150), "stress_ok=true", "stress_exit_status=0",
                  "Removed temporary handset files.", "exit_status=0"])
    (path / "pixel.log").write_text("\n".join(lines))


def control(path, n):
    lines = ["Pixel 6 api=37 MemTotal: 7787844 kB", "workers=4"]
    lines.extend(f"verified {name} sha256={DIGEST}" for name in compare.CONTROL_INPUTS)
    lines.extend(["running 1 test", "test native::device_fixture::tests::export_spartan_pq_exchange "
                  "... spartan_first_leg approvals=software_fixture proof_entropy=os wallets=2"])
    for name in compare.INSTALL + compare.EXCHANGE + ["total"]:
        if name == "encode_credit_status":
            lines.append("Spartan CreditStatus Credited: canonical 8664 B, IPM1 8748 B, "
                         "folded pair 9226 -> 8309 B, explicit siblings 1, canonical cap 10000 B")
        us = 200 if name == "total" else 5 + n
        line = f"spartan_first_leg stage={name} wall_us={us} process_vm_hwm_bytes=40960"
        if name in ("bootstrap_payer", "bootstrap_receiver", "load", "send", "receive"):
            line += " prepare_us=1 software_receipt_us=1 finalize_us=1"
        lines.append(line)
    lines.append("spartan_first_leg credited=true request_bytes=1448 payment_bytes=10295 status_bytes=8748")
    for name, size in zip(("request.bin", "payment.bin", "credit-status.bin", "invalid-credit-status.bin",
                           "payer.credential", "receiver.credential"), (1448, 10295, 8748, 8748, 596, 596)):
        lines.append(f"public Spartan original {name}: {size} B")
    lines.extend(["ok", "test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 2 filtered out; "
                  "finished in 1.00s", "Temporary device files removed."])
    path.write_text("\n".join(lines))


class CaptureChecks:
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.base = Path(directory.name)
        for i in (1, 2, 3):
            self.fixture(self.base / f"replay-{i}", i)
            control(self.base / f"spartan-{i}.log", i)
        self.run_dir = self.base / "replay-2"
        executable = patch.object(pixel, "executable_digest", return_value=DIGEST)
        executable.start()
        self.addCleanup(executable.stop)

    def test_three_pairs_with_independent_stress_peaks(self):
        with redirect_stdout(StringIO()) as out:
            self.assertEqual(self.entry.main([str(self.base), "binary"]), 0)
        for expected in ("leg_1 wall_us=9,10,11 median_us=10", "spartan_prepared wall_us=60,70,80",
                         "physical 4 GB qualification", *self.report_lines):
            self.assertIn(expected, out.getvalue())

    def test_incomplete_altered_and_contradictory_stages(self):
        log = self.run_dir / "pixel.log"
        original = log.read_text()
        for before, after in (("Pixel 6", "Pixel 7"), (DIGEST, "b" * 64), ("workers=4", "workers=1"),
                              ("private_proof=false", "private_proof=true"), ("leg_1 wall_us=10", "leg_1 wall_us=7"),
                              ("wall_us=22", "wall_us=19"), ("wall_us=40", "wall_us=26"),
                              ("32768", "na"), ("32768", "524289"),
                              ("verified_leg=2", "verified_leg=1"), ("payout_1=5", "payout_1=6"),
                              ("run_ok=true", ""), ("verify_exit_status=0", "verify_exit_status=1"),
                              *self.mutations,
                              ("Removed temporary handset files.", ""), ("exit_status=0", "exit_status=2")):
            with self.subTest(before=before):
                self.assertIn(before, original)
                log.write_text(original.replace(before, after, 1))
                with self.assertRaises(ValueError):
                    self.entry.capture(self.run_dir, DIGEST)

    def test_same_length_receipt_substitution_and_truncated_exit(self):
        for name, change in (("credit1.bin", lambda b: b[:-1] + b"\xff"), ("exit1.bin", lambda b: b[:-1])):
            path = self.run_dir / "public" / name
            original = path.read_bytes()
            path.write_bytes(change(original))
            with self.assertRaisesRegex(ValueError, path.stem):
                self.entry.capture(self.run_dir, DIGEST)
            path.write_bytes(original)

    def test_repeated_grant_or_unmatched_control(self):
        bad = self.base / "spartan-1.log"
        for source, dest in (("api=37", "api=38"), ("7787844", "7787845"),
                             ("workers=4", "workers=2"), (DIGEST, "c" * 64)):
            control(bad, 1)
            bad.write_text(bad.read_text().replace(source, dest))
            with self.assertRaises(ValueError):
                self.entry.report(self.base, "binary")
        control(bad, 3)
        with self.assertRaisesRegex(ValueError, "Repeated Spartan"):
            self.entry.report(self.base, "binary")
        control(bad, 1)
        original = self.base / "replay-1" / "public" / "grant.bin"
        grant = self.run_dir / "public" / "grant.bin"
        log = self.run_dir / "pixel.log"
        log.write_text(log.read_text().replace(pixel.sha256(grant), pixel.sha256(original)))
        grant.write_bytes(original.read_bytes())
        with self.assertRaisesRegex(ValueError, "Repeated grant"):
            self.entry.report(self.base, "binary")


class DisclosedCaptureTests(CaptureChecks, unittest.TestCase):
    entry = dc
    fixture = staticmethod(replay)
    report_lines = ("exit_max_bytes=8758", "payment_max_bytes=8724",
                    "disclosed_largest_bytes=8758 strictly_below=10034")
    mutations = (("wall_us=150", "wall_us=99"), ("exchange=stress_9", "exchange=stress_8"),
                 ("credit_bytes=8757", "credit_bytes=10034"), ("exit_peak_bytes=8758", "exit_peak_bytes=8757"),
                 ("retained=10", "retained=9"))


if __name__ == "__main__":
    unittest.main()
