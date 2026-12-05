"""Check the read-only Kura bridge independently of the Makoto compiler."""

import importlib.util
from io import BytesIO
from pathlib import Path
from types import SimpleNamespace

import pytest


ROOT = Path(__file__).resolve().parents[2]
FOLLOW = ROOT.parent / "iroha-makoto/bins/iroha3_shadow/follow.py"
if not FOLLOW.is_file():
    pytest.skip("needs a sibling iroha-makoto checkout", allow_module_level=True)
SPEC = importlib.util.spec_from_file_location("shadow_follow", FOLLOW)
follow = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(follow)


def test_marker_size_and_regular_files(tmp_path):
    path = tmp_path / "blocks.count.norito"
    for size in (0, 1025):
        path.write_bytes(bytes(size))
        with pytest.raises(ValueError, match="marker size"):
            follow.marker_bytes(tmp_path)
    path.write_bytes(bytes(1024))
    assert len(follow.marker_bytes(tmp_path)) == 1024
    alias = tmp_path / "alias"
    alias.symlink_to(path)
    with pytest.raises(OSError):
        follow.open_regular(alias)


def test_exact_reads_are_bounded_and_leave_cursor_unchanged(tmp_path):
    path = tmp_path / "blocks.data"
    path.write_bytes(b"x" + bytes(65537))
    with follow.open_regular(path) as stream:
        assert list(map(len, follow.chunks(stream, 1, 65537))) == [65536, 1]
        assert stream.tell() == 0
        with pytest.raises(ValueError, match="short journal"):
            list(follow.chunks(stream, 2, 65537))


def test_file_requests_use_exact_ranges_and_do_not_write(tmp_path):
    files = {"blocks.index": b"i" * 32, "blocks.hashes": b"h" * 64, "blocks.data": b"x" + b"d" * 42}
    for name, data in files.items():
        (tmp_path / name).write_bytes(data)
    lines = b"index 1\ndata 1 42\ntip 1" + b" 104" * 32 + b"\n"
    child = SimpleNamespace(stdin=BytesIO(), stdout=BytesIO(lines))
    assert follow.observe(child, tmp_path, b"abc", (0, bytes(32))) == (1, b"h" * 32)
    assert child.stdin.getvalue() == b"\x03\x00abc" + b"i" * 16 + b"h" * 32 + b"d" * 42
    assert all((tmp_path / name).read_bytes() == data for name, data in files.items())


def test_refuses_nonsequential_or_changed_history(tmp_path):
    child = SimpleNamespace(stdin=BytesIO(), stdout=BytesIO(b"index 2\n"))
    with pytest.raises(ValueError, match="nonsequential"):
        follow.observe(child, tmp_path, b"x", (0, bytes(32)))
    (tmp_path / "blocks.hashes").write_bytes(b"a" * 32)
    with pytest.raises(ValueError, match="previously observed"):
        follow.observe(child, tmp_path, b"x", (1, b"b" * 32))


def test_bad_pin_refused_before_opening_store_or_process(tmp_path):
    with pytest.raises(ValueError, match="genesis"):
        follow.follow(["missing"], tmp_path, bytes(32), False)


def test_unexpected_closed_pipe_is_never_a_success():
    import sys

    with pytest.raises(ValueError, match="input closed"):
        with follow.process([sys.executable, "-c", "pass"], bytes([1]) * 32) as child:
            assert child.wait(timeout=10) == 0
            child.stdin.flush()


def test_follow_polls_only_changed_markers(tmp_path, monkeypatch, capsys):
    from contextlib import nullcontext

    markers = iter([b"first", b"first", b"second"])
    calls = []
    monkeypatch.setattr(follow, "process", lambda *args: nullcontext(object()))
    monkeypatch.setattr(follow, "marker_bytes", lambda store: next(markers))
    monkeypatch.setattr(follow.time, "sleep", lambda delay: None)

    def observe(child, store, marker, previous):
        calls.append((marker, previous[0]))
        return previous[0] + 1, bytes([1]) * 32

    monkeypatch.setattr(follow, "observe", observe)
    with pytest.raises(StopIteration):
        follow.follow([], tmp_path, bytes([1]) * 32, True)
    assert calls == [(b"first", 0), (b"second", 1)]
    assert capsys.readouterr().out.count("observed_header") == 2


def test_live_comparison_requires_progress_pinned_genesis_and_matching_tips():
    spec = importlib.util.spec_from_file_location(
        "check_validators", ROOT / "tests/interop/makoto/check_validators.py"
    )
    runner = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(runner)
    tips = [(i, bytes([i]) * 32) for i in (1, 2, 3)]
    manifest = {
        "validators": 4,
        "blocks": [{"height": height, "block_hash": digest.hex()} for height, digest in tips],
    }
    pin = tips[0][1]
    runner.compare(manifest, pin, tips)
    # One marker may publish several blocks at once.
    runner.compare(manifest, pin, tips[::2])
    for invalid in ([], tips[-1:], tips[:-1], tips + tips[-1:], [(1, bytes(32)), tips[2]]):
        with pytest.raises(ValueError):
            runner.compare(manifest, pin, invalid)
    with pytest.raises(ValueError):
        runner.compare(manifest, bytes(32), tips)
    with pytest.raises(ValueError):
        runner.compare({**manifest, "validators": 3}, pin, tips)
