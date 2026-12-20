"""Offline event-approval parser fixtures. No proof generation or USB access."""

import unittest

import approved_compare
import disclosed_compare
from test_disclosed_compare import CaptureChecks, DIGEST, capture_fixture, replay


WRAPPER = "profile=event_approvals private=false workers=4"
NATIVE = "profile=event_approvals_v1 workers=4 private_proof=false"
LEGS = [(3484, 4562, 5720), (4675, 6909, 8066)]
EXITS = (9191, 8034)
STRESS = [(3485, 4562, 5721), (4675, 6910, 8067)] * 2
SUMMARY = (f"wallets=4 events=20 transfers=4 reserve={2**128-1} retained=4 "
           "payment_peak_bytes=6910 frame_peak_bytes=9192 exit_peak_bytes=9192")


class ApprovedCaptureTests(CaptureChecks, unittest.TestCase):
    entry = approved_compare
    report_lines = (
        "Disclosed history with per-event approvals.",
        "first request_max_bytes=3484 payment_max_bytes=4562 credit_max_bytes=5720 exit_max_bytes=9191",
        "reverse request_max_bytes=4675 payment_max_bytes=6909 credit_max_bytes=8066 exit_max_bytes=8034",
        "stress request_max_bytes=4675 payment_max_bytes=6910 credit_max_bytes=8067 exit_max_bytes=9192",
        "approved_largest_bytes=9192 strictly_below=10034",
        "prepared_median_ratio=0.142857",
        "through_first_ack wall_us=22,22,22",
        "spartan_full wall_us=200,200,200",
    )
    mutations = (
        ("wall_us=150", "wall_us=39"), ("exchange=stress_4", "exchange=stress_3"),
        ("request_bytes=3484", "request_bytes=3479"), ("request_bytes=4675", "request_bytes=3484"),
        ("payment_bytes=6909", "payment_bytes=5785"), ("credit_bytes=8066", "credit_bytes=5818"),
        ("request_bytes=3485", "request_bytes=3484"), ("credit_bytes=8067", "credit_bytes=10034"),
        ("exit_peak_bytes=9192", "exit_peak_bytes=9191"), ("frame_peak_bytes=9192", "frame_peak_bytes=9191"),
        ("payment_peak_bytes=6910", "payment_peak_bytes=6909"), ("events=20", "events=32"),
        ("transfers=4", "transfers=10"), ("retained=4", "retained=10"),
        (WRAPPER, "profile=disclosed_history private=false workers=4"),
        *((f"{op}_begin=true\n{NATIVE}", f"{op}_begin=true\nprofile=disclosed_v1 workers=4 private_proof=false")
          for op in ("run", "verify", "stress")),
    )

    @staticmethod
    def fixture(path, n):
        capture_fixture(path, n, WRAPPER, NATIVE, LEGS, EXITS, STRESS, SUMMARY)

    def test_byte_accounting_for_grant_and_dynamic_events(self):
        self.assertEqual(approved_compare.STUDY.ordinary_cases(), (LEGS, EXITS))
        self.assertEqual(approved_compare.STUDY.stress_cases(), (STRESS, (9192, 8035) * 2))

    def test_profiles_cannot_be_interchanged(self):
        disclosed = self.base / "other"
        replay(disclosed, 1)
        with self.assertRaisesRegex(ValueError, "profile=event_approvals"):
            approved_compare.capture(disclosed, DIGEST)
        with self.assertRaisesRegex(ValueError, "profile=disclosed_history"):
            disclosed_compare.capture(self.run_dir, DIGEST)


if __name__ == "__main__":
    unittest.main()
