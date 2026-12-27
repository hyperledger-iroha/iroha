# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Telemetry report decisions at sample, bitrate and quality boundaries."""

import unittest

from norito.telemetry_analysis import TelemetryAnalyzer


class TelemetryReportTests(unittest.TestCase):
    def test_recommendations_preserve_quality_priority_and_thresholds(self):
        # Bitrate is 105 bps. A target of 100 is exactly at the default 5% tolerance.
        cases = [
            (2, 100, 80, "insufficient-data", 0.0, False),
            (1, None, 95, "monitor", 0.0, False),
            (1, 0, 80, "loosen", 0.0, True),
            (1, 100, 92, "hold", 0.0, False),
            (1, 70, 95, "tighten", 50.0, True),
            (1, 70, 80, "loosen", 50.0, True),
            (1, 120, 80, "loosen", 12.5, True),
        ]
        for minimum, target, vmaf, action, delta, regression in cases:
            with self.subTest(minimum=minimum, target=target, vmaf=vmaf):
                analyzer = TelemetryAnalyzer(min_samples=minimum)
                analyzer.ingest_dict(
                    {
                        "stream_id": "stream",
                        "quant_table": "q",
                        "bitrate_bps": 105,
                        "target_bitrate_bps": target,
                        "vmaf": vmaf,
                    }
                )
                report = analyzer.build_report()
                (entry,) = report["series"]
                recommendation = entry["recommendation"]
                self.assertEqual(recommendation["action"], action)
                self.assertEqual(recommendation["delta_percent"], delta)
                self.assertTrue(recommendation["reason"])
                if target == 120:
                    self.assertEqual(
                        recommendation["reason"],
                        "average bitrate 105 bps under target 120 bps; "
                        "1 samples fell below VMAF floor 92.0",
                    )
                self.assertIs(entry["regression"], regression)
                self.assertEqual(report["summary"]["regressions"], int(regression))
