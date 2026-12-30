"""Article 18 fixture cross-check of the independent Rust replay's printed ledger."""

import hashlib
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from scripts import parliament_funded_ledger as funded


class FundedReplay(unittest.TestCase):
    def setUp(self):
        self.report = {
            "genesis_hash": "4e" * 32,
            "last_context": "35" * 32,
            "tip": 21,
            "last_authenticated_publication": 20,
            "scope": "Reconstructed sample units from certified instructions and outcomes. Separate network fees excluded.",
            "rows": funded.expected_rows(),
        }
        self.pins = [self.report["genesis_hash"], self.report["last_context"]]

    def test_all_certified_postings_and_temporary_locks(self):
        rows = self.report["rows"]
        # Canonical rows from Rust's four-validator --ledger output. Hash
        # excludes the network-specific genesis and context.
        data = json.dumps(rows, sort_keys=True, separators=(",", ":")).encode()
        self.assertEqual(hashlib.sha256(data).hexdigest(),
                         "4a78c8fb88edcba21846988752ed9b6312b745486334cfa6910c8e01e90a930d")
        self.assertEqual([r["height"] for r in rows if r["refusal"]], [10, 13, 20])
        for row in rows:
            self.assertEqual(sum(map(int, row["balances"].values())), 3600)
        self.assertEqual([rows[i]["balances"]["supplier"] for i in (7, 9, 12)], ["400", "900", "1200"])
        self.assertEqual(rows[-1]["balances"]["producer"], "160")
        funded.verify(json.dumps(self.report).encode(), *self.pins)

    def test_same_supply_reassignment_at_any_height_is_refused(self):
        for row in self.report["rows"]:
            balances = row["balances"]
            # Shift one unit only for this checkpoint, then restore it.
            start = balances.copy()
            donor = next(k for k, v in balances.items() if int(v) > 0 and k != "inspector")
            balances[donor] = str(int(balances[donor]) - 1)
            balances["inspector"] = "1"
            with self.assertRaisesRegex(ValueError, f"height {row['height']}$"):
                funded.verify(json.dumps(self.report).encode(), *self.pins)
            balances.update(start)

    def test_exact_heights_roles_refusal_and_terminal_publication(self):
        for edit in (
            lambda r: r["rows"].pop(),
            lambda r: r["rows"].reverse(),
            lambda r: r["rows"][8].update(refusal=None),
            lambda r: r["rows"][10].update(height=12.0),
            lambda r: r["rows"][0]["balances"].update(producer=200),
            lambda r: r["rows"][1]["balances"].update(extra="0"),
            lambda r: r.update(tip=20),
            lambda r: r.update(last_authenticated_publication=21),
            lambda r: r.update(scope="qualified"),
        ):
            candidate = json.loads(json.dumps(self.report))
            edit(candidate)
            with self.assertRaises(ValueError):
                funded.verify(json.dumps(candidate).encode(), *self.pins)

    def test_duplicate_fields_wrong_history_and_size_bound(self):
        raw = json.dumps(self.report).encode()
        for bad in (raw.replace(b'"supplier":', b'"supplier":"0","supplier":', 1),
                    raw.replace(b'"refusal":', b'"refusal":null,"refusal":', 1),
                    raw + b" " * funded.LIMIT, b"[]", b"null", b"{}"):
            with self.assertRaises(ValueError):
                funded.verify(bad, *self.pins)
        for pins in (self.pins[::-1], ["", self.pins[1]], [self.pins[0], "77" * 32]):
            with self.assertRaises(ValueError):
                funded.verify(raw, *pins)

    def test_offline_command_requires_pins(self):
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / "ledger.json"
            path.write_text(json.dumps(self.report))
            command = [sys.executable, "-I", "-B", funded.__file__, str(path)]
            for args, code in (([], 2), (self.pins, 0), (self.pins[::-1], 2)):
                run = subprocess.run([*command, *args], capture_output=True, text=True, check=False)
                self.assertEqual(run.returncode, code, run.stderr)


if __name__ == "__main__":
    unittest.main()
