"""Check the standalone pprof report with small in-memory CPU profiles."""

import gzip
import io
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

from scripts import pprof_top as pprof


class PprofTopTests(unittest.TestCase):
    def test_plain_and_gzip_reports_include_missing_leaf_in_total(self):
        # The first stack repeats the leaf and inlines its caller. The second
        # has a missing leaf and the same caller. Only CPU values count.
        data = bytes.fromhex(
            "0a 02 0801  0a 04 0802 1003 "  # sample types
            "12 0c 0a03 010201 1201 01 1202 ac02 "  # 300 ns
            "12 08 0a02 6302 1202 0164 "  # 100 ns
            "12 06 0a01 01 1201 01 "  # no CPU value
            "22 0a 0801 2202 0807 2202 0808  22 06 0802 2202 0808 "
            "2a 04 0807 1004  2a 04 0808 1005"
        )
        for label in (b"", b"count", b"cpu", b"ns", b"child", b"parent"):
            data += bytes([0x32, len(label)]) + label

        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "profile.pb"
            for payload in (data, gzip.compress(data)):
                path.write_bytes(payload)
                with redirect_stdout(io.StringIO()) as output:
                    self.assertEqual(pprof.main([str(path), "--top", "2"]), 0)
                self.assertEqual(
                    output.getvalue(),
                    "Value: idx=1 type='cpu' unit='ns'\nTotal: 400 (0.000s)\n"
                    "\nTop 2 flat\n         300   75.00%  child\n"
                    "\nTop 2 cumulative\n         400  100.00%  parent\n"
                    "         300   75.00%  child\n",
                )

    def test_scalar_fields_use_last_varint_and_skip_other_wire_types(self):
        data = bytes.fromhex("0801 110000000000000000 1d00000000 0802 0a01ff 1003")
        self.assertEqual(pprof.parse_function(data), pprof.Function(2, 3))
        self.assertEqual(pprof.parse_line(data), pprof.Line(2))
        self.assertEqual(pprof.parse_value_type(data), pprof.ValueType(2, 3))

    def test_empty_profile_and_unresolved_functions_keep_first_seen_ties(self):
        profile = pprof.parse_profile(b"")
        self.assertEqual(profile.strings, [""])
        self.assertEqual(pprof.compute_hotspots(profile, 3), pprof.Hotspots(0, 0, [], []))
        profile.locations[1] = pprof.Location(1, [pprof.Line(5), pprof.Line(3)])
        profile.samples = [pprof.Sample([1], [10]), pprof.Sample([1], [0])]
        rows = [("<fn:5>", 10)]
        self.assertEqual(pprof.compute_hotspots(profile, 1), pprof.Hotspots(0, 10, rows, rows))

    def test_malformed_fields_keep_specific_errors(self):
        for raw, message in (
            ("00", "invalid field number 0"),
            ("0b", "unsupported wire type: 3"),
            ("09 01", "unexpected EOF while skipping 64-bit field"),
            ("0d 01", "unexpected EOF while skipping 32-bit field"),
            ("0a 02 01", "unexpected EOF while reading length-delimited field"),
            ("12 03 0a01 80", "unexpected EOF while reading varint"),
            ("80" * 11, "varint too long"),
        ):
            with self.subTest(raw=raw), self.assertRaises(pprof.ProtoError) as error:
                pprof.parse_profile(bytes.fromhex(raw))
            self.assertEqual(str(error.exception), message)
