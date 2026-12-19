"""Verify the generated Petal coefficients without rerunning camera simulations."""

import tempfile
import unittest
from pathlib import Path

from scripts import petal_weights


class PetalWeightsTest(unittest.TestCase):
    def test_checked_in_readers_match_the_rust_table(self):
        rows = petal_weights.coefficients(None)
        outputs = petal_weights.sources(rows)
        self.assertEqual(len(outputs), 6)
        for path, text in outputs.items():
            with self.subTest(path=path):
                self.assertEqual((petal_weights.ROOT / path).read_text(), text)

    def test_calibration_rows_round_trip_and_reject_incomplete_or_wide_input(self):
        rows = petal_weights.coefficients(None)
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "fit.log"
            lines = [f"KANA [{row}]\n" for row in rows]
            log.write_text("running 1 test\n" + "".join(lines) + "ok\n")
            self.assertEqual(petal_weights.coefficients(log), rows)
            log.write_text("".join(lines[1:]))
            with self.assertRaisesRegex(ValueError, "rows"):
                petal_weights.coefficients(log)
            lines[0] = "KANA [32768, " + lines[0].split(", ", 1)[1]
            log.write_text("".join(lines))
            with self.assertRaisesRegex(ValueError, "16-bit"):
                petal_weights.coefficients(log)

    def test_valid_i16_coefficients_can_still_overflow_a_full_strip(self):
        rows = petal_weights.coefficients(None)
        # Three extreme tap coefficients are safe on one tile but their
        # sum over the 120-tile strip overflows a signed 32-bit accumulator.
        for first in (82, 243):
            with self.subTest(start=first), tempfile.TemporaryDirectory() as directory:
                bad = rows.copy()
                for index in range(first + 105, first + 108):
                    bad[index] = "32767, " + bad[index].split(", ", 1)[1]
                log = Path(directory) / "fit.log"
                log.write_text("".join(f"KANA [{row}]\n" for row in bad))
                with self.assertRaisesRegex(ValueError, "strip sum"):
                    petal_weights.coefficients(log)

    def test_optical_score_and_residual_bounds(self):
        rows = petal_weights.coefficients(None)
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "fit.log"
            for offset in (404, 608):
                bad = rows.copy()
                for index in range(offset + 45, offset + 81):
                    bad[index] = "32767, " + bad[index].split(", ", 1)[1]
                log.write_text("".join(f"KANA [{row}]\n" for row in bad))
                with self.assertRaisesRegex(ValueError, "optical score"):
                    petal_weights.coefficients(log)
            # The final 9-component row is the last light residual profile.
            rows[851] = "-2049, " + rows[851].split(", ", 1)[1]
            log.write_text("".join(f"KANA [{row}]\n" for row in rows))
            with self.assertRaisesRegex(ValueError, "residual profile"):
                petal_weights.coefficients(log)

    def test_recalibration_bounds_cover_both_packed_fields_and_polarities(self):
        rows = petal_weights.coefficients(None)
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "fit.log"
            for offset in (852, 869):
                for field in (0, 1):
                    with self.subTest(offset=offset, field=field):
                        bad = rows.copy()
                        weights = bad[offset].split(", ")
                        weights[field] = "-32768"
                        bad[offset] = ", ".join(weights)
                        log.write_text("".join(f"KANA [{row}]\n" for row in bad))
                        with self.assertRaisesRegex(ValueError, "recalibrated score"):
                            petal_weights.coefficients(log)
