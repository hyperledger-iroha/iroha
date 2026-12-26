"""Boundary and storage tests for the nonvoting observer's host adapter."""

import argparse
import copy
import io
import json
from pathlib import Path
import struct
import sys

import pytest

ROOT = Path(__file__).resolve().parents[2]
NODE = ROOT.parent / "iroha-makoto/bins/iroha3_peer"
if not (NODE / "sync.py").is_file():
    pytest.skip("needs a sibling iroha-makoto checkout", allow_module_level=True)
sys.path.insert(0, str(NODE))
import sync


@pytest.fixture
def anchor():
    manifest = json.loads((ROOT / "fixtures/core/first_release_history/manifest.json").read_bytes())
    return manifest["observer_checkpoint"]


def test_checkpoint_checks_order_and_interval(anchor):
    checkpoint = sync.Checkpoint(anchor)
    start = checkpoint.bootstrap(checkpoint.tip)
    assert start.startswith(bytes.fromhex(anchor["instance"]))
    last = anchor["epochs"][-1]["last"]
    with pytest.raises(ValueError, match="height"):
        checkpoint.bootstrap(sync.Tip(last, bytes(32), bytes(32)))
    for change in ("gap", "repeat", "swap"):
        invalid = copy.deepcopy(anchor)
        period = invalid["epochs"][0]
        if change == "gap":
            period["first"] += 1
        elif change == "repeat":
            period["roster"][1] = period["roster"][0]
        else:
            period["roster"].reverse()
        with pytest.raises(ValueError):
            sync.Checkpoint(invalid)


def test_checkpoint_rejects_invalid_hex_and_unsigned_values():
    assert sync.fixed("ff", 1) == b"\xff"
    for text in ("0", "zz", "  ", 0):
        with pytest.raises(ValueError):
            sync.fixed(text, 1)
    assert sync.uint(255, 8) == 255
    for number in (-1, 256, True):
        with pytest.raises(ValueError):
            sync.uint(number, 8)


def test_frame_limits_and_partial_reads():
    for size in (40, 65535):
        assert sync.read_frame(io.BytesIO(sync.pack(bytes(size)))) == bytes(size)
    for size in (39, 65536):
        with pytest.raises(ValueError):
            sync.read_frame(io.BytesIO(struct.pack("<I", size)))
    for data in (b"", struct.pack("<I", 40) + bytes(39)):
        with pytest.raises(EOFError):
            sync.read_frame(io.BytesIO(data))


def test_publish_is_exclusive_and_recovery_refuses_gaps(tmp_path, anchor):
    checkpoint = sync.Checkpoint(anchor)
    tip = sync.Tip(checkpoint.tip.height + 2, bytes(32), bytes(32))
    sync.publish(tmp_path, tip, b"frames", b"body")
    with pytest.raises(FileExistsError):
        sync.publish(tmp_path, tip, b"other", b"data")
    files = list(tmp_path.iterdir())
    assert len(files) == 1 and files[0].read_bytes() == b"framesbody"
    with pytest.raises(ValueError, match="gap"):
        sync.recover(tmp_path, None, checkpoint)

def test_follow_uses_last_trusted_height(tmp_path, anchor, monkeypatch):
    config = tmp_path / "checkpoint.json"
    config.write_text(json.dumps(anchor))
    options = argparse.Namespace(checkpoint=config, store=tmp_path / "store", binary=None,
                                 through=None, transport=["--", "offline"], follow=False)
    with pytest.raises(ValueError, match="--through"):
        sync.run(options)
    tip = sync.Tip(anchor["epochs"][-1]["last"], bytes(32), bytes(32))
    monkeypatch.setattr(sync, "recover", lambda *_: tip)
    options.follow = True
    assert sync.run(options) == tip
