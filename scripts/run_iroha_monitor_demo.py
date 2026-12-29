#!/usr/bin/env python3
"""Render and verify the fixed-clock overview and pipeline documentation frames.

Requires Python 3 and a built iroha_monitor. MONITOR_BIN or --monitor-binary
selects the executable. Default output is specs/images/iroha_monitor_demo/.
Only the four screenshots and two JSON records in the output directory are replaced.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import unicodedata
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parents[1]
GENERATORS = ("scripts/iroha_monitor_demo.sh", "scripts/run_iroha_monitor_demo.py")
MARKERS = {
    "overview": ("Peer Mesh", "Alerts & Activity"),
    "pipeline": ("Approved/s", "Sample p95 ms"),
}
PEERS = 4


class Screen:
    """Fixed-width terminal rows. Snapshots can share unchanged strings."""

    def __init__(self, rows: int, cols: int) -> None:
        self.rows = rows
        self.cols = cols
        self.blank = " " * cols
        self.clear()

    def clear(self) -> None:
        self.lines = [self.blank] * self.rows
        self.row = 0
        self.col = 0

    def move(self, row: int, col: int) -> None:
        self.row = min(max(row, 0), self.rows - 1)
        self.col = min(max(col, 0), self.cols - 1)

    def write(self, ch: str) -> None:
        if self.row >= self.rows or self.col >= self.cols:
            return
        # A wide glyph blanks the following cell unless it hits the right edge.
        end = min(self.col + max(cell_width(ch), 1), self.cols)
        line = self.lines[self.row]
        self.lines[self.row] = line[:self.col] + ch.ljust(end - self.col) + line[end:]
        self.col = min(end, self.cols - 1)

    def erase_line(self, mode: int) -> None:
        if mode not in (0, 1, 2):
            return
        start = self.col if mode == 0 else 0
        end = self.col + 1 if mode == 1 else self.cols
        line = self.lines[self.row]
        self.lines[self.row] = line[:start] + self.blank[start:end] + line[end:]

    def erase_to_end(self) -> None:
        self.erase_line(0)
        start = self.row + 1
        self.lines[start:] = [self.blank] * (self.rows - start)


def cell_width(ch: str) -> int:
    if ch == "":
        return 0
    if ch == "\n" or ch == "\r":
        return 0
    if unicodedata.east_asian_width(ch) in {"F", "W"}:
        return 2
    return 1


_CURSOR_STEPS = {"A": (-1, 0), "B": (1, 0), "C": (0, 1), "D": (0, -1)}


def decode_ansi(data: bytes, rows: int, cols: int) -> list[str]:
    """Read an LF-delimited snapshot or reconstruct a terminal cursor stream."""
    text = data.decode("utf-8")
    if "\x1b" not in text and "\r" not in text:
        lines = text.splitlines()
        return [line.rstrip() for line in lines[:rows]] + [""] * max(0, rows - len(lines))
    screen = Screen(rows, cols)
    saved_pos: tuple[int, int] | None = None
    last_nonempty: list[str] = []
    header_snapshot: list[str] = []

    def snapshot_if_nonempty() -> bool:
        nonlocal last_nonempty, header_snapshot
        if not any(line.strip() for line in screen.lines):
            return False
        last_nonempty = screen.lines.copy()
        if any("iroha monitor" in line.casefold() for line in last_nonempty):
            header_snapshot = last_nonempty
        return True

    i = 0
    while i < len(text):
        ch = text[i]
        i += 1
        if ch != "\x1b":
            if ch == "\r":
                screen.move(screen.row, 0)
            elif ch == "\n":
                screen.move(screen.row + 1, screen.col)
                snapshot_if_nonempty()
            elif ch == "\t":
                screen.move(screen.row, screen.col + 4)
            else:
                screen.write(ch)
                snapshot_if_nonempty()
            continue

        if i == len(text):
            break
        prefix = text[i]
        i += 1
        if prefix == "]":
            # Operating System Command - skip until BEL or ST.
            while i < len(text) and text[i] not in {"\x07", "\x1b"}:
                i += 1
            if i < len(text) and text[i] == "\x1b":
                i += 1
                if i < len(text) and text[i] == "\\":
                    i += 1
        if prefix != "[":
            continue

        # Control Sequence Introducer: read parameters up to the final command.
        start = i
        while i < len(text) and not (text[i].isalpha() or text[i] in "@`~"):
            i += 1
        if i == len(text):
            break
        params = text[start:i].strip()
        command = text[i]
        i += 1

        if command in {"H", "f"}:
            parts = [part for part in params.split(";") if part]
            row = int(parts[0]) - 1 if parts else 0
            col = int(parts[1]) - 1 if len(parts) > 1 else 0
            screen.move(row, col)
        elif command in _CURSOR_STEPS:
            dr, dc = _CURSOR_STEPS[command]
            delta = int(params or "1")
            screen.move(screen.row + dr * delta, screen.col + dc * delta)
        elif command == "J":
            mode = int(params or "0")
            if mode in (0, 2):
                snapshot_if_nonempty()
                if mode == 2:
                    screen.clear()
                else:
                    screen.erase_to_end()
        elif command == "K":
            snapshot_if_nonempty()
            screen.erase_line(int(params or "0"))
        elif command == "s":
            saved_pos = (screen.row, screen.col)
        elif command == "u" and saved_pos:
            screen.move(*saved_pos)

    # Prefer the last monitor frame over trailing logs. After a final clear,
    # preserve exactly the last non-empty frame, even if it contained only logs.
    visible = snapshot_if_nonempty()
    frame = header_snapshot if visible and header_snapshot else last_nonempty
    return [line.rstrip() for line in frame or screen.lines]


def render_svg(lines: list[str], cols: int) -> bytes:
    """Place each line on the original cell grid, independent of font metrics."""
    padding, cell, line_height = 14, 8, 16
    width = 2 * padding + cell * cols
    height = 2 * padding + line_height * len(lines)
    svg = [
        f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
        f'viewBox="0 0 {width} {height}">',
        '  <rect width="100%" height="100%" fill="#050912" rx="6"/>',
        '  <g font-family="Menlo,Consolas,monospace" font-size="13" '
        'fill="#dde6ef" xml:space="preserve">',
    ]
    for row, line in enumerate(lines):
        if line:
            y = padding + row * line_height + 13
            length = cell * sum(map(cell_width, line))
            svg.append(
                f'    <text x="{padding}" y="{y}" textLength="{length}" '
                f'lengthAdjust="spacingAndGlyphs">{escape(line)}</text>'
            )
    svg.append("  </g>\n</svg>\n")
    return "\n".join(svg).encode("utf-8")


def capture(binary: Path, view: str, cols: int, rows: int) -> tuple[bytes, bytes]:
    """Ask the actual TUI for exactly one frame, with no timing or keyboard input."""
    result = subprocess.run(
        [
            str(binary.resolve()),
            "--spawn-lite", "--peers", str(PEERS), "--demo-snapshot", view,
            "--cols", str(cols), "--rows", str(rows),
        ],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        check=True,
        timeout=30,
    )
    transcript = result.stdout
    lines = decode_ansi(transcript, rows, cols)
    if len(transcript.splitlines()) != rows or any(len(line) > cols for line in lines):
        raise ValueError(f"{view}: expected a single {cols}×{rows} monitor frame")
    joined = "\n".join(lines)
    for marker in MARKERS[view]:
        if marker not in joined:
            raise ValueError(f"{view}: missing {marker!r} in monitor output")
    return transcript, render_svg(lines, cols)


def generate(binary: Path, output_dir: Path, cols: int, rows: int) -> None:
    """Validate both views before replacing any committed output."""
    assets = {}
    for view in MARKERS:
        raw, svg = capture(binary, view, cols, rows)
        assets[f"iroha_monitor_demo_{view}.ans"] = raw
        assets[f"iroha_monitor_demo_{view}.svg"] = svg
    digests = {name: hashlib.sha256(data).hexdigest() for name, data in assets.items()}
    manifest = {
        "mode": "spawn-lite",
        "views": list(MARKERS),
        "peers": PEERS,
        "cols": cols,
        "rows": rows,
        "generator_sha256": {
            name: hashlib.sha256((ROOT / name).read_bytes()).hexdigest()
            for name in GENERATORS
        },
        "assets": {
            name: {"path": name, "sha256": digests[name], "size": len(data)}
            for name, data in assets.items()
        },
    }
    output_dir.mkdir(parents=True, exist_ok=True)
    for name, data in assets.items():
        (output_dir / name).write_bytes(data)
    for name, record in (("manifest.json", manifest), ("checksums.json", {"files": digests})):
        (output_dir / name).write_text(json.dumps(record, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Render the fixed-clock overview and pipeline of four simulated peers.",
        formatter_class=argparse.ArgumentDefaultsHelpFormatter,
    )
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
    parser.add_argument(
        "--monitor-binary", type=Path,
        default=os.environ.get("MONITOR_BIN", target / "debug/iroha_monitor"),
        help="Built monitor executable, overridable with MONITOR_BIN",
    )
    parser.add_argument(
        "--output-dir", type=Path, default=ROOT / "specs/images/iroha_monitor_demo",
        help="Directory for raw frames, SVGs, manifest and checksums",
    )
    parser.add_argument("--cols", type=int, default=120, help="Terminal columns")
    parser.add_argument("--rows", type=int, default=48, help="Terminal rows")
    args = parser.parse_args()
    try:
        generate(args.monitor_binary, args.output_dir, args.cols, args.rows)
    except (OSError, subprocess.SubprocessError, ValueError) as error:
        parser.exit(1, f"Monitor capture failed: {error}\n")
    print(f"Recorded overview and pipeline in {args.output_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
