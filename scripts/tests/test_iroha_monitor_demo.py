"""Monitor snapshot tests use only Python's standard library and local test executables."""

from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest
import xml.etree.ElementTree as ET

from scripts.run_iroha_monitor_demo import ROOT, decode_ansi


class DecodeAnsiTests(unittest.TestCase):
    def test_saved_cursor_and_relative_moves(self) -> None:
        data = b"start\x1b[s\x1b[2B\x1b[4DX\x1b[A\x1b[2CY\x1b[u!"
        self.assertEqual(decode_ansi(data, 3, 20), ["start!", "    Y", " X"])

    def test_wide_glyph_overwrites_next_cell_and_clips_at_edge(self) -> None:
        data = "abcdef\rA界Z\x1b[1;6H界".encode()
        self.assertEqual(decode_ansi(data, 1, 6), ["A界 Ze界"])

    def test_erase_from_cursor_preserves_earlier_cells(self) -> None:
        data = b"abcde\x1b[2;1Habcde\x1b[3;1Habcde\x1b[2;3H\x1b[J"
        self.assertEqual(decode_ansi(data, 3, 10), ["abcde", "ab", ""])
        data = b"12345\x1b[2;1Habcdef\x1b[2;3H\x1b[1K\x1b[1;3H\x1b[K"
        self.assertEqual(decode_ansi(data, 3, 10), ["12", "   def", ""])

    def test_snapshot_survives_overwrite_and_final_clear_keeps_last_log(self) -> None:
        data = b"Iroha Monitor\r\nReady\x1b[1;1Hgone"
        self.assertEqual(decode_ansi(data, 2, 20), ["Iroha Monitor", "Ready"])
        data = b"Iroha Monitor\x1b[2Jlog\x1b[2J"
        self.assertEqual(decode_ansi(data, 2, 20), ["log", ""])

    def test_header_snapshot_restored_after_clear(self) -> None:
        transcript = (
            "\x1b[2J\x1b[H"
            "Iroha Monitor\n"
            "Peers 4/4 online\n"
            "\x1b[2J"
        ).encode("utf-8")

        lines = decode_ansi(transcript, rows=6, cols=80)
        joined = "\n".join(lines)
        self.assertIn("Iroha Monitor", joined)
        self.assertIn("Peers 4/4 online", joined)

    def test_header_snapshot_used_after_trailing_logs(self) -> None:
        transcript = (
            "\x1b[2J\x1b[H"
            "Iroha Monitor\n"
            "Peers 4/4 online\n"
            "\x1b[2J\x1b[H"
            "[INFO] rebuilding widgets\n"
        ).encode("utf-8")

        lines = decode_ansi(transcript, rows=6, cols=80)
        joined = "\n".join(lines)
        self.assertIn("Iroha Monitor", joined)
        self.assertNotIn("[INFO] rebuilding widgets", joined)

    def test_fixed_clock_rows_start_at_column_one(self) -> None:
        data = "Peer Mesh\n   A & B\n└───┘\n".encode()
        self.assertEqual(decode_ansi(data, 3, 10), ["Peer Mesh", "   A & B", "└───┘"])


class DemoTests(unittest.TestCase):
    def setUp(self) -> None:
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.root = Path(work.name)
        self.binary = self.root / "test monitor"
        self.wrapper = ROOT / "scripts/iroha_monitor_demo.sh"
        self.out = self.root / "specs/images/iroha_monitor_demo"
        self.binary.write_text(
            """#!/usr/bin/env python3
import sys
args = sys.argv[1:]
view = args[4]
assert args == ["--spawn-lite", "--peers", "4", "--demo-snapshot", view,
                "--cols", "120", "--rows", "48"]
if view == "overview":
    print("Peer Mesh")
    print("Alerts & Activity")
elif view == "pipeline":
    print("Approved/s")
    print("Sample p95 ms")
else:
    sys.exit(1)
print("  <ok>" + "\\n" * 45)
""",
            encoding="utf-8",
        )
        self.binary.chmod(0o755)

    def run_demo(self, binary: Path, *, check: bool = True) -> subprocess.CompletedProcess:
        return subprocess.run(
            [self.wrapper, "--monitor-binary", binary, "--output-dir", self.out],
            cwd=self.root,
            capture_output=True,
            text=True,
            check=check,
        )

    def test_assets_match_executable_output_without_machine_metadata(self) -> None:
        self.run_demo(self.binary)
        assets = {path.name: path.read_bytes() for path in self.out.iterdir()}
        self.assertEqual(len(assets), 6)
        checksums = json.loads(assets["checksums.json"])["files"]
        manifest = json.loads(assets["manifest.json"])
        self.assertEqual(manifest["peers"], 4)
        self.assertNotIn("binary", manifest)
        self.assertEqual(len(checksums), 4)
        for name, digest in checksums.items():
            self.assertEqual(digest, hashlib.sha256(assets[name]).hexdigest())
            self.assertEqual(manifest["assets"][name]["sha256"], digest)
            self.assertEqual(manifest["assets"][name]["size"], len(assets[name]))
        for name in ("scripts/iroha_monitor_demo.sh", "scripts/run_iroha_monitor_demo.py"):
            expected = hashlib.sha256((ROOT / name).read_bytes()).hexdigest()
            self.assertEqual(manifest["generator_sha256"][name], expected)
        raw = assets["iroha_monitor_demo_overview.ans"]
        self.assertEqual(raw, b"Peer Mesh\nAlerts & Activity\n  <ok>" + b"\n" * 46)
        svg = ET.fromstring(assets["iroha_monitor_demo_overview.svg"])
        text = [el.text for el in svg.findall(".//{http://www.w3.org/2000/svg}text")]
        self.assertEqual(text, ["Peer Mesh", "Alerts & Activity", "  <ok>"])
        second = self.root / "other-monitor"
        second.write_bytes(self.binary.read_bytes() + b"# different build\n")
        second.chmod(0o755)
        self.run_demo(second)
        self.assertEqual(assets, {p.name: p.read_bytes() for p in self.out.iterdir()})

    def test_failed_or_incomplete_render_never_replaces_committed_output(self) -> None:
        self.out.mkdir(parents=True)
        existing = self.out / "iroha_monitor_demo_overview.ans"
        existing.write_bytes(b"original")
        source = self.binary.read_text(encoding="utf-8")
        for replacement in ('print("wrong view")', "sys.exit(0)", "sys.exit(2)"):
            with self.subTest(replacement=replacement):
                self.binary.write_text(
                    source.replace('print("Approved/s")', replacement), encoding="utf-8"
                )
                result = self.run_demo(self.binary, check=False)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("Monitor capture failed", result.stderr)
                self.assertEqual(existing.read_bytes(), b"original")
                self.assertEqual(list(self.out.iterdir()), [existing])

    def test_ci_detects_generator_and_asset_drift(self) -> None:
        for name in ("scripts/iroha_monitor_demo.sh", "scripts/run_iroha_monitor_demo.py",
                     "ci/check_iroha_monitor_assets.sh"):
            path = self.root / name
            path.parent.mkdir(exist_ok=True)
            shutil.copy2(ROOT / name, path)
        self.wrapper = self.root / "scripts/iroha_monitor_demo.sh"
        self.run_demo(self.binary)
        doc = self.root / "specs/iroha_monitor.md"
        doc.write_text("iroha_monitor_demo_overview.svg iroha_monitor_demo_pipeline.svg")

        def guard() -> subprocess.CompletedProcess:
            return subprocess.run(
                [self.root / "ci/check_iroha_monitor_assets.sh"],
                env=dict(os.environ, MONITOR_BIN=str(self.binary)),
                cwd=self.root,
                capture_output=True,
                text=True,
            )

        result = guard()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.wrapper.write_bytes(self.wrapper.read_bytes() + b"# source change\n")
        result = guard()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("manifest.json", result.stderr)
        self.run_demo(self.binary)
        asset = self.out / "iroha_monitor_demo_pipeline.svg"
        asset.write_bytes(b"changed")
        result = guard()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(asset.name, result.stderr)
