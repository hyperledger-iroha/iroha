"""Tests for account settlement timing across certified applications and validator boots."""

import json
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "scripts"))
from private_settlement_account_timing import (
    AppliedBlock, ValidatorBoot, account_settlement_intervals, read_campaign_intervals,
)


class AccountTimingTests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.blocks = [AppliedBlock("global", h, f"block{h}", f"result{h}") for h in range(2, 7)]
        self.boots = []
        for i in range(16):
            stdout = Path(self.directory.name) / f"{i}.log"
            boot = ValidatorBoot(f"validator-{i}", i + 1, stdout)
            self.boots.append(boot)
            stdout.write_text("".join(self.line(boot, b, i * 10000 + b.height * 10) for b in self.blocks))

    @staticmethod
    def line(boot, block, tick):
        fields = dict(message="sumeragi block applied", process_id=boot.pid, **vars(block))
        cut = dict(message="native State balances published", process_id=boot.pid, height=block.height,
                   block=block.block, result=block.result, clock="host_monotonic", visibility_lower_ns=tick, visibility_upper_ns=tick+1)
        return json.dumps({"fields": cut}) + "\n" + json.dumps({"fields": fields}) + "\n"

    def measure(self):
        return account_settlement_intervals(self.boots, self.blocks[:2], self.blocks[2], self.blocks[3:])

    def test_all_clocks_cover_first_debit_through_final_credit(self):
        rows = self.measure()
        self.assertEqual(len(rows), 16)
        self.assertTrue(all(r == {
            "first_to_last_debit": {"lower_ns": 9, "upper_ns": 11},
            "last_debit_to_private_application": {"lower_ns": 9, "upper_ns": 11},
            "private_application_to_last_credit": {"lower_ns": 19, "upper_ns": 21},
            "first_debit_to_last_credit": {"lower_ns": 39, "upper_ns": 41},
        } for r in rows.values()))
        joined = account_settlement_intervals(self.boots, self.blocks[:1], self.blocks[2], self.blocks[2:3])
        self.assertEqual(joined[self.boots[0].validator]["private_application_to_last_credit"], {"lower_ns": 0, "upper_ns": 0})

    def test_host_clock_includes_inter_validator_propagation(self):
        result = account_settlement_intervals(self.boots, self.blocks[:2], self.blocks[2],
                                             self.blocks[3:], same_host=True)
        self.assertEqual(result["all_validators"]["first_debit_to_last_credit"],
                         {"lower_ns": 150039, "upper_ns": 150041})
        path = self.boots[2].stdout
        path.write_text(path.read_text().replace("host_monotonic", "local_clock"))
        with self.assertRaises(ValueError):
            account_settlement_intervals(self.boots, self.blocks[:2], self.blocks[2],
                                        self.blocks[3:], same_host=True)

    def test_manifest_resolves_validator_logs_relative_to_campaign(self):
        path = Path(self.directory.name) / "blocks.json"
        path.write_text(json.dumps({
            "boots": [{"validator": b.validator, "pid": b.pid, "stdout": b.stdout.name} for b in self.boots],
            "funded": [vars(b) for b in self.blocks[:2]],
            "settled": vars(self.blocks[2]),
            "redeemed": [vars(b) for b in self.blocks[3:]],
        }))
        self.assertEqual(read_campaign_intervals(path), self.measure())

    def test_missing_duplicate_wrong_block_restart_or_clock_refused(self):
        boot = self.boots[-1]
        good = boot.stdout.read_text().splitlines(keepends=True)
        replacements = (
            good[:-1], good + good[-1:], [*good[:-1], good[-1].replace("block6", "block7")],
            [*good[:-1], good[-1].replace('"process_id": 16', '"process_id": 17')],
            [*good[:-1], self.line(boot, self.blocks[-1], 0)],
        )
        for rows in replacements:
            with self.subTest(rows=rows), self.assertRaises(ValueError):
                boot.stdout.write_text("".join(rows))
                self.measure()

    def test_missing_validator_and_duplicate_validator_refused(self):
        with self.assertRaises(ValueError):
            account_settlement_intervals(self.boots[:-1], self.blocks[:1], self.blocks[1], self.blocks[2:])
        self.boots[-1] = self.boots[0]
        with self.assertRaises(ValueError):
            self.measure()
