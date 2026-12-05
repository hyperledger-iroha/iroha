"""Exercise the live follower's child ownership and detached replay."""

from importlib import import_module
import json
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock

import pytest


@pytest.fixture
def rotation(monkeypatch):
    root = Path(__file__).resolve().parents[2]
    monkeypatch.syspath_prepend(str(root / "tests/interop/makoto"))
    return import_module("check_live_rotation")


def test_signed_stream_can_follow_work_beyond_the_final_rotation(rotation):
    assert rotation.ledger_target(64, None) == 193
    assert rotation.ledger_target(64, 193) == 193
    assert rotation.ledger_target(64, 389) == 389
    for height in (192, 1 << 64):
        with pytest.raises(ValueError):
            rotation.ledger_target(64, height)


def test_interrupted_websocket_header_requires_a_server_binary_frame(rotation):
    scan = import_module("cut_stream").binary_frame_size
    header = b"\x82\x7f" + (16_778_216).to_bytes(8, "big")
    assert scan(header) == 16_778_216
    assert scan(b"\x89\x03abc\x8a\x00" + header) == 16_778_216
    for invalid in (header[:-1], b"\x82\xff" + header[2:], b"\x81\x7f" + header[2:],
                    b"\x89\x05x", b"\x82\x03abc"):
        with pytest.raises(ValueError):
            scan(invalid)


def test_relay_excludes_split_upgrade_headers_from_block_byte_count(rotation):
    cut = import_module("cut_stream").CutStream(("127.0.0.1", 1), websocket_upgrade=True)
    prefix = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r"
    assert cut.payload(prefix) == len(prefix)
    assert cut.payload(b"\n\x82\x7f") == 1
    assert cut.payload(b"payload") == 0
    invalid = import_module("cut_stream").CutStream(("127.0.0.1", 1), websocket_upgrade=True)
    with pytest.raises(ValueError, match="refused"):
        invalid.payload(b"HTTP/1.1 403 Forbidden\r\n\r\n")


def test_stream_cut_forwards_one_connection_then_releases_a_partial_frame(rotation):
    import socket

    stream = import_module("cut_stream")
    with socket.socket() as server:
        server.bind(("127.0.0.1", 0))
        server.listen(1)
        server.settimeout(5)
        with stream.CutStream(server.getsockname()) as relay:
            host = rotation.loopback(relay.origin.removeprefix("http://"))
            with socket.create_connection(host, timeout=5) as reader:
                source, _ = server.accept()
                with source:
                    reader.sendall(b"hello")
                    assert source.recv(5, socket.MSG_WAITALL) == b"hello"
                    relay.armed.set()
                    packet = b"\x82\x7f" + (1 << 24).to_bytes(8, "big") + bytes(65536)
                    source.sendall(packet)
                    assert relay.partial.wait(5)
                    assert relay.bytes_after_arm == 65536
                    assert stream.binary_frame_size(relay.prefix) == 1 << 24
                    assert reader.recv(65536, socket.MSG_WAITALL) == packet[:65536]
                    relay.release.set()
                    assert reader.recv(1) == b""
                with pytest.raises(ConnectionRefusedError):
                    socket.create_connection(host, timeout=5)


@pytest.mark.parametrize("interrupted", [False, True])
def test_deadline_and_interrupt_reap_only_the_owned_child(tmp_path, monkeypatch, rotation, interrupted):
    child = Mock()
    child.poll.return_value = None
    spawn = Mock(return_value=child)
    monkeypatch.setattr(rotation.subprocess, "Popen", spawn)
    monkeypatch.setattr(rotation.time, "monotonic", lambda: 10.0)
    if interrupted:
        monkeypatch.setattr(rotation.time, "sleep", Mock(side_effect=KeyboardInterrupt))
    args = SimpleNamespace(work=tmp_path, test_log=tmp_path / "running.log")
    with pytest.raises(KeyboardInterrupt if interrupted else TimeoutError):
        rotation.run_follow(args, 20 if interrupted else 10, ["node"], tmp_path / "follow.log", {})
    assert spawn.call_count == 1
    child.send_signal.assert_called_once_with(rotation.signal.SIGINT)
    child.wait.assert_called_once_with()


def test_bootstrap_retries_partial_journals_only_after_generation_change(tmp_path, monkeypatch, rotation):
    generation = [1]
    monkeypatch.setattr(rotation, "store_generation", lambda _: tuple(generation))
    monkeypatch.setattr(rotation.time, "sleep", lambda _: generation.append(2))
    run = Mock(side_effect=[
        SimpleNamespace(returncode=1, stderr=b'Error: Invalid("exact committed journal lengths")'),
        SimpleNamespace(returncode=0, stdout=b"verified"),
    ])
    monkeypatch.setattr(rotation.subprocess, "run", run)
    proof = rotation.from_kura(rotation.time.monotonic() + 5, tmp_path, ["oracle"], "--last-height", "2")
    assert proof == b"verified"
    assert run.call_count == 2


def test_offline_replay_runs_after_identity_removal(tmp_path, monkeypatch, rotation):
    identity = tmp_path / "identity"
    identity.mkdir()
    key, profile = tmp_path / "observer.key", tmp_path / "peer.profile"
    credentials = [key, profile, tmp_path / "observer.toml", identity / "disposable-key"]
    for file in credentials:
        file.write_bytes(b"test-fixture")
    epoch = 2
    final = epoch * 3 + 1
    proof = []
    text = []
    for height in range(2, final + 1):
        values = bytes([height] * 64)
        text.append("certified " + " ".join(map(str, [height, *values])))
        proof.append(dict(height=height, core_hash=values[:32].hex(), result=values[32:].hex(),
                          epoch=(height - 1) // epoch, seats=7 if 2 * epoch < height <= 3 * epoch else 4))
    log = "\n".join(text)
    index = tmp_path / "blocks.index"
    index.write_bytes(bytes(16 * final))
    archive = tmp_path / "history"
    archive.mkdir()
    monkeypatch.setattr(rotation, "run_follow", lambda *args: (tmp_path / "follow.log").write_text(log))

    def detached(command, **kwargs):
        assert command[1:] == ["replay", tmp_path / "anchor.json", archive]
        assert kwargs["env"]["PATH"] == ""
        assert all(not path.exists() for path in [*credentials, identity])
        assert archive.is_dir()
        return log

    monkeypatch.setattr(rotation.subprocess, "check_output", detached)
    test_log = tmp_path / "rust.log"
    test_log.write_text("test still appending withdrawal blocks")
    monkeypatch.setattr(rotation.time, "monotonic", lambda: 5)
    monkeypatch.setattr(rotation.time, "sleep", lambda _: test_log.write_text("test result: ok. 1 passed\n"))

    def confirmed_closure(*_):
        assert rotation.rust_finished(test_log)
        return json.dumps(proof).encode()

    monkeypatch.setattr(rotation, "from_kura", confirmed_closure)
    args = SimpleNamespace(work=tmp_path, binary="test-native", test_log=test_log)
    rotation.sync(args, 10, index, "http://127.0.0.1:1", tmp_path / "anchor.json",
                  archive, profile, key, ["oracle"], epoch)
    assert json.loads((tmp_path / "rust-receipts.json").read_text()) == proof


def test_fresh_signed_reads_submit_calibrated_successors(tmp_path, monkeypatch, rotation):
    from contextlib import contextmanager

    sources = import_module("check_live_wire_sources")
    controller = object()

    @contextmanager
    def running(args):
        assert args.single_wire_transaction and args.exact_wire_limit
        assert args.wire_load_bytes == sources.TX_BUDGET
        yield controller, {"network": str(tmp_path), "height": 5}

    advance = Mock()
    monkeypatch.setattr(sources, "validators", running)
    monkeypatch.setattr(sources, "advance", advance)

    def readers(args, private, dst, unavailable, produce):
        assert (args.network, args.full_height, args.through) == (tmp_path, [7, 8, 9], 10)
        assert unavailable == "refused-source"
        records = {6: [{"payload_len": sources.CALIBRATION_FRAME + 90_000}]}
        for height in range(2, 11):
            produce(height, records if height > 6 else {})

    monkeypatch.setattr(sources, "check", readers)
    sources.fresh(SimpleNamespace(), tmp_path / "private", tmp_path / "evidence", "refused-source")
    expected = [sources.CALIBRATION_FRAME] + [sources.BLOCK_CAP - 90_000] * 3 + [4096]
    assert [(c.args, c.kwargs) for c in advance.call_args_list] == [
        ((controller, height), {"wire_bytes": size, "wire_count": 1})
        for height, size in enumerate(expected, start=6)
    ]
