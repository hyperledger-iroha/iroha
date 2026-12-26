# Copyright 2026 Hyperledger Iroha Contributors
# SPDX-License-Identifier: Apache-2.0

"""Command output and state persistence for norito-dump."""

import io
import json
import sys
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

from norito import cli, relay_registry
from norito.header import NoritoHeader


def run_cli(*args: str) -> str:
    output = io.StringIO()
    with patch.object(sys, "argv", ["norito-dump", *args]), redirect_stdout(output):
        cli.main()
    return output.getvalue()


class CliTests(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.path = Path(directory.name) / "registry.json"

    def registry(self, *args: str) -> dict:
        text = run_cli("relay-registry", "--state", str(self.path), *args)
        result = json.loads(text)
        self.assertEqual(text, json.dumps(result, indent=2) + "\n")
        return result

    def test_registry_commands_persist_changes_between_invocations(self):
        with patch.object(relay_registry, "_now", return_value=123.0):
            registered = self.registry("register", "r", "operator", "--advertised-mbps", "5")
            self.assertEqual(registered["registered_at"], 123.0)
            funded = self.registry(
                "fund-session", "s", "r", "--asset-id", "a", "--budget", "20",
                "--expected-chunks", "4",
            )
            self.assertEqual(funded["per_chunk_reward"], 5.0)
            report = self.registry("report", "s", "--delivered", "2", "--missed", "0")
            self.assertEqual(report["pending_rewards"], {"a": 9.0})
            self.assertEqual(self.registry("rank", "--limit", "1")["rankings"][0]["relay_id"], "r")
            claimed = self.registry("claim", "r", "--asset-id", "a")
            self.assertAlmostEqual(claimed["claimed_amount"], 8.82)
            self.assertEqual(self.registry("show")["records"]["r"]["pending_rewards"], {"a": 0.0})

    def test_registry_writes_after_successful_mutation_before_formatting(self):
        self.assertEqual(self.registry("show"), {"records": {}, "sessions": {}})
        self.assertEqual(self.registry("rank"), {"rankings": []})
        with self.assertRaisesRegex(ValueError, "relay r not registered"):
            self.registry("claim", "r", "--asset-id", "a")
        self.assertFalse(self.path.exists())
        self.registry("register", "r", "operator", "--advertised-mbps", "5")
        with self.assertRaisesRegex(ValueError, "expected_chunks must be positive"):
            self.registry(
                "fund-session", "s", "r", "--asset-id", "a", "--budget", "20",
                "--expected-chunks", "0",
            )
        self.assertEqual(self.registry("show")["sessions"]["s"]["expected_chunks"], 0)

    def test_telemetry_outputs_json_and_inspect_outputs_plain_text(self):
        self.path.write_text('{"stream_id":"a","quant_table":"q","bitrate_bps":12}\n')
        report = json.loads(run_cli("telemetry", "analyze", str(self.path)))
        self.assertEqual(report["summary"]["samples"], 1)
        header = NoritoHeader(schema_hash=bytes(16), payload_length=0, checksum=0, flags=0)
        self.path.write_bytes(header.encode())
        output = run_cli("inspect", str(self.path))
        self.assertTrue(output.startswith("Norito payload header:\n"))
        self.assertTrue(output.endswith("  flags: 0x00\n"))
