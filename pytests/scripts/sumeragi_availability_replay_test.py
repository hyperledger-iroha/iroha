"""Adversarial observation controls for the native-to-Lean signed availability replay."""

import importlib
from pathlib import Path
import subprocess

import pytest


@pytest.fixture
def runner(monkeypatch):
    root = Path(__file__).resolve().parents[2]
    monkeypatch.syspath_prepend(str(root / "scripts/formal"))
    return importlib.import_module("sumeragi_availability_replay")


@pytest.mark.parametrize(
    ("args", "expected", "generate"),
    [
        ([], ["ACQUISITION", "ROW_PAIRS"], True),
        (["--capture", "saved.trace"], ["ACQUISITION"], False),
        (["--pair-capture", "saved.trace"], ["ROW_PAIRS"], False),
    ],
)
def test_cli_selects_captures(runner, monkeypatch, args, expected, generate):
    observed = []

    def record(path, *, generate, case=runner.ACQUISITION):
        observed.append((path, generate, case))

    monkeypatch.setattr(runner, "replay", record)
    monkeypatch.setattr("sys.argv", ["replay", *args])
    runner.main()
    assert [(fresh, case) for _, fresh, case in observed] == [
        (generate, getattr(runner, name)) for name in expected
    ]
    paths = [path for path, _, _ in observed]
    if generate:
        assert len(set(paths)) == 2
        assert paths[0].parent == paths[1].parent
    else:
        assert paths == [Path("saved.trace")]


def test_generation_preserves_existing_trace(runner, tmp_path, monkeypatch):
    capture = tmp_path / "existing.trace"
    capture.write_bytes(b"previous run\n")
    monkeypatch.setattr(subprocess, "run", lambda *a, **kw: pytest.fail("unexpected subprocess"))
    with pytest.raises(FileExistsError):
        runner.replay(capture, generate=True)
    assert capture.read_bytes() == b"previous run\n"


def test_empty_exact_selection_fails_before_lean(runner, tmp_path, monkeypatch):
    calls = []
    monkeypatch.setattr(subprocess, "run", lambda args, **kw: calls.append(args))
    with pytest.raises(SystemExit, match="Missing signed availability capture"):
        runner.replay(tmp_path / "missing.trace", generate=True)
    assert len(calls) == 1
    assert calls[0][0] == "cargo"
    assert calls[0][-3:] == [runner.ACQUISITION.test, "--", "--exact"]


def test_corrupt_captures_rejected(runner, tmp_path):
    """Replay a fresh native execution, then perturb its inputs and reported outcomes."""
    original = tmp_path / "original.trace"
    runner.replay(original, generate=True)
    source = original.read_text(encoding="ascii")
    lines = source.splitlines()
    assert source.endswith("\n")

    def edit(prefix, field, value):
        """Replace a single observed field at the given call."""
        matches = [i for i, line in enumerate(lines) if line.startswith(prefix)]
        assert len(matches) == 1, (prefix, matches)
        index = matches[0]
        words = lines[index].split()
        before = words[field]
        words[field] = str(value)
        assert words[field] != before
        return "\n".join([*lines[:index], " ".join(words), *lines[index + 1 :]]) + "\n"

    def flip_opening(index, byte):
        """Alter the signed-row opening and every corresponding offered byte together."""
        changed = []
        opened = offered = 0
        for line in lines:
            words = line.split()
            if words[:2] == ["expected", str(index)]:
                words[2 + byte] = str(int(words[2 + byte]) ^ 1)
                opened += 1
            elif words[:2] == ["push", str(index)]:
                words[7 + byte] = str(int(words[7 + byte]) ^ 1)
                offered += 1
            changed.append(" ".join(words))
        assert opened == 1 and offered > 0
        return "\n".join(changed) + "\n"

    # The later incomplete poll already has four distinct rows overall: one in
    # the first stripe and three in the second. A global row threshold is unsound.
    short_poll = next(i for i, line in enumerate(lines) if line.startswith("poll 1 incomplete 4 "))
    early = lines[short_poll].replace("incomplete", "delivered") + " " + lines[1].split(" ", 1)[1]
    delivered = lines[-1].split()
    assert delivered[:3] == ["poll", "1", "delivered"]
    assert lines[1].split()[0] == "payload"
    mutations = {
        "missing-terminal-poll": "\n".join(lines[:-1]) + "\n",
        "trailing-event": source + lines[short_poll] + "\n",
        "missing-line-terminator": source[:-1],
        "malformed-byte": edit("push 5 1 duplicate ", 7, "256"),
        "metadata-counted-as-custody": edit("prepared ", 1, 1),
        "duplicate-accepted": edit("push 5 1 duplicate ", 3, "accepted"),
        "duplicate-inflates-count": edit("push 5 1 duplicate ", 4, 2),
        "out-of-order-row-advances-frontier": edit("push 5 1 accepted ", 5, 1),
        "refusal-becomes-admission": edit("push 1 0 refused ", 3, "accepted"),
        "lost-rows-after-refusal": edit("push 1 0 refused ", 4, 0),
        "premature-delivery": "\n".join([*lines[:short_poll], early, *lines[short_poll + 1 :]]) + "\n",
        "early-cache-completion": edit("poll 1 incomplete 4 ", 4, 2),
        "refused-poll-claims-completion": edit("poll 0 refused ", 2, "delivered"),
        "withheld-coordinate": edit("push 1 1 accepted ", 1, 2),
        "forged-parity": flip_opening(5, 0),
        "nonzero-terminal-padding": flip_opening(4, 1),
        "wrong-delivered-byte": edit("poll 1 delivered ", 6, int(delivered[6]) ^ 1),
        "truncated-body": "\n".join([*lines[:-1], " ".join(delivered[:-1])]) + "\n",
    }
    # Both the short row and the bit-flipped row must be rejected before counting.
    bad_rows = [line for line in lines if line.startswith("push 0 1 invalid ")]
    assert len(bad_rows) == 2
    for line in bad_rows:
        offered_bytes = len(line.split()) - 7
        mutations[f"invalid-{offered_bytes}-byte-row-accepted"] = source.replace(
            line + "\n", line.replace(" invalid ", " accepted ") + "\n", 1
        )
    bitflip = bad_rows[0]
    mutations["malformed-offer-replaces-bitflip"] = source.replace(
        bitflip + "\n", " ".join(bitflip.split()[:8]) + "\n", 1
    )
    paths = []
    for name, content in mutations.items():
        assert content != source, name
        path = tmp_path / f"{name}.trace"
        path.write_text(content, encoding="ascii")
        paths.append(path)
    subprocess.run(
        ["lake", "env", "lean", "--run", "tools/AvailabilityReplayControls.lean", original, *paths],
        cwd=runner.LEAN,
        check=True,
    )


def test_all_row_pairs_and_corrupted_captures(runner, tmp_path):
    """Exercise all nine native recoveries and isolate errors in coverage, rows and delivery."""
    original = tmp_path / "pairs.trace"
    runner.replay(original, generate=True, case=runner.ROW_PAIRS)
    lines = original.read_text(encoding="ascii").splitlines(keepends=True)
    cases = [i for i, line in enumerate(lines) if line.startswith("case ")]
    assert [lines[i] for i in cases] == [f"case {a} {b}\n" for a in range(3) for b in range(3)]

    def replace_line(i, replacement):
        assert replacement != lines[i]
        return [*lines[:i], replacement, *lines[i + 1:]]

    def flip_last_byte(line):
        prefix, value = line.rstrip("\n").rsplit(" ", 1)
        return f"{prefix} {int(value) ^ 1}\n"

    # In case (1, 1) each stripe recovers its second data row from its first and its parity.
    first, next_case = cases[4:6]
    assert lines[first] == "case 1 1\n"
    poll = next(i for i in range(first, next_case) if lines[i].startswith("poll 1 incomplete "))
    parity = next(i for i in range(first, next_case) if lines[i].startswith("push 5 "))
    delivery = next_case - 1
    assert lines[delivery].startswith("poll 1 delivered ")
    # In case (2, 2) the terminal second data row carries the fixture's padding.
    padded = next(i for i in range(cases[-1], len(lines)) if lines[i].startswith("push 4 "))
    assert lines[padded].endswith(" 0\n")
    changes = {
        "missing-pattern": lines[:first] + lines[next_case:],
        "duplicate-pattern": replace_line(first, lines[next_case]),
        "repeated-coordinate": replace_line(parity, lines[parity].replace("push 5 ", "push 3 ", 1)),
        "changed-parity": replace_line(parity, flip_last_byte(lines[parity])),
        "nonzero-padding": replace_line(padded, flip_last_byte(lines[padded])),
        "premature-delivery": replace_line(poll, lines[poll].replace("incomplete", "delivered")),
        "false-readiness-count": replace_line(poll, lines[poll].replace(" 3 0 1\n", " 3 2 1\n")),
        "changed-payload": replace_line(delivery, flip_last_byte(lines[delivery])),
    }
    paths = []
    for name, changed in changes.items():
        path = tmp_path / f"{name}.trace"
        path.write_text("".join(changed), encoding="ascii")
        paths.append(path)
    subprocess.run(
        ["lake", "env", "lean", "--run", "tools/AvailabilityPairControls.lean", original, *paths],
        cwd=runner.LEAN, check=True,
    )
