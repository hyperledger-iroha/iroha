"""Regression tests for the Android lab calendar exporter using local ICS text."""

import json
import tempfile
import unittest
from pathlib import Path

from scripts import android_device_lab_export as lab


class CalendarExportTests(unittest.TestCase):
    def test_weekly_outputs_share_event_order_and_keep_original_properties(self):
        # ISO week 1 of 2025 spans 2024-12-30 through 2025-01-05.
        header = "BEGIN:VCALENDAR\nVERSION:2.0\n"
        first = (
            "BEGIN:VEVENT\nDTSTART:20250105T230000Z\nDTEND:20250106T010000Z\n"
            "SUMMARY:Phone\\, lab\n\t session\nX-DEVICE:α\nEND:VEVENT\n"
        )
        second = (
            "BEGIN:VEVENT\nDTSTART;VALUE=DATE:20241229\nDTEND;VALUE=DATE:20241231\n"
            "UID:second\nEND:VEVENT\n"
        )
        before = "BEGIN:VEVENT\nDTSTART:20241229\nDTEND:20241230\nEND:VEVENT\n"
        after = "BEGIN:VEVENT\nDTSTART:20250106\nDTEND:20250107\nEND:VEVENT\n"
        footer = "END:VCALENDAR\n"
        text = header + before + first + second + after + footer
        with tempfile.TemporaryDirectory() as tmp:
            result = lab.export_calendar_week(text, 2025, 1, Path(tmp), None, "Lab")
            expected = header + first.replace("\n\t", "") + second + footer + "\n"
            self.assertEqual(result.ics_path.read_bytes(), expected.replace("\n", "\r\n").encode())
            data = json.loads(result.json_path.read_bytes())
            self.assertEqual(data["event_count"], 2)
            self.assertEqual(data["events"][0]["summary"], "Phone, lab session")
            self.assertEqual(data["events"][1]["uid"], "second")
            self.assertEqual(data["events"][1]["start"], "2024-12-29T00:00:00+00:00")

    def test_unfinished_event_is_ignored_and_missing_end_defaults_to_start(self):
        header, events, footer = lab.parse_calendar(
            "BEGIN:VCALENDAR\rBEGIN:VEVENT\rDTSTART:20250301\rEND:VEVENT\r"
            "X-LAB:note\rBEGIN:VEVENT\rDTSTART:invalid"
        )
        self.assertEqual(header, ["BEGIN:VCALENDAR"])
        self.assertEqual(footer, ["X-LAB:note"])
        self.assertEqual(len(events), 1)
        self.assertEqual(events[0].start, events[0].end)

    def test_invalid_fold_and_completed_event_dates_are_rejected(self):
        with self.assertRaisesRegex(ValueError, "folded line without a parent"):
            lab.parse_calendar(" folded")
        with self.assertRaisesRegex(ValueError, "Unsupported datetime token: invalid"):
            lab.parse_calendar("BEGIN:VEVENT\nDTSTART:invalid\nEND:VEVENT")
