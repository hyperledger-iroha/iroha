"""Host-only USB runner tests. All device operations are mocked."""

import unittest

import approved_pixel
from test_disclosed_pixel import RunnerChecks


class ApprovedPixelTests(RunnerChecks, unittest.TestCase):
    entry = approved_pixel
    program_name = "approved"
    wrapper = "profile=event_approvals private=false workers=4"
    native = "profile=event_approvals_v1 workers=4 private_proof=false"
    other = "profile=disclosed_v1 workers=4 private_proof=false"


if __name__ == "__main__":
    unittest.main()
