"""Localnet control and address checks independent of the native binaries."""
from importlib.util import module_from_spec, spec_from_file_location
from io import BytesIO
import sys
from pathlib import Path
from types import SimpleNamespace

import pytest

ROOT = Path(__file__).resolve().parents[2]
DIRECTORY = ROOT / "tests/interop/makoto"
sys.path.insert(0, str(DIRECTORY))
SPEC = spec_from_file_location("validator_network", DIRECTORY / "validator_network.py")
runner = module_from_spec(SPEC)
SPEC.loader.exec_module(runner)


def test_address_matches_kagami_literal():
    assert runner.address(42067) == "addr:127.0.0.1:42067#6151"


@pytest.mark.parametrize("value", [0, 1023, 65527])
def test_port_range_must_fit_unprivileged_listeners(value):
    with pytest.raises(ValueError):
        runner.free_base(value)


def test_waits_for_every_daemon(monkeypatch):
    addresses = []

    def status(url, timeout):
        addresses.append(url)
        return BytesIO(b'{"blocks":3,"peers":3}')

    monkeypatch.setattr(runner, "urlopen", status)
    peers = [SimpleNamespace(poll=lambda: None) for _ in range(4)]
    runner.wait_height(peers, 27001, 3, 1)
    assert addresses == [f"http://127.0.0.1:{27001 + i}/status" for i in range(4)]


def test_exited_validator_is_reported_before_polling_status():
    peers = [SimpleNamespace(poll=lambda: 7, returncode=7)]
    with pytest.raises(RuntimeError, match="validator 0 exited with 7"):
        runner.wait_height(peers, 27001, 2, 1)


@pytest.mark.parametrize("timeout,expected", [(45, 600_000), (1800, 1_800_000), (100_000, 86_400_000)])
def test_signed_workload_ttl_covers_wait_within_genesis_limit(timeout, expected):
    config = "[transaction]\ntime_to_live_ms = 600000\n[other]\nkeep = 17\n"
    assert runner.wire_ttl_config(config, timeout) == config.replace("600000", str(expected))


@pytest.mark.parametrize("timeout,expected", [(60, 600_000), (3600, 3_600_000), (100_000, 86_400_000)])
def test_local_queue_retains_signed_cohort_for_the_same_wait(timeout, expected):
    config = "[queue]\ncapacity = 20000\ntransaction_time_to_live_ms = 600000\n"
    assert runner.wire_ttl_config(config, timeout, validator=True) == config.replace("600000", str(expected))


def test_ambiguous_generated_ttl_is_refused():
    config = "[transaction]\ntime_to_live_ms = 600000\n[other]\ntime_to_live_ms = 50000\n"
    with pytest.raises(ValueError, match="unexpected Kagami"):
        runner.wire_ttl_config(config, 1800)


def test_wire_genesis_preserves_block_and_full_reserve():
    from copy import deepcopy

    cap = 16 * 1024 * 1024
    original = {"transactions": [{"parameters": {
        "sumeragi": {"max_block_bytes": cap},
        "transaction": {"max_tx_bytes": 10_485_760, "max_decompressed_bytes": 10_485_760},
    }}]}
    manifest = deepcopy(original)
    runner.select_wire_transaction_cap(manifest, cap - 65_536)
    assert manifest["transactions"][0]["parameters"] == {
        "sumeragi": {"max_block_bytes": cap},
        "transaction": dict.fromkeys(("max_tx_bytes", "max_decompressed_bytes"), cap - 65_536),
    }
    with pytest.raises(ValueError, match="packing budget"):
        runner.select_wire_transaction_cap(original, cap - 65_535)
    with pytest.raises(ValueError, match="one complete"):
        runner.select_wire_transaction_cap({"transactions": []}, 2048)


@pytest.mark.parametrize("source", ["[nexus.storage]\nvalue=17\n", "[nexus]\n[nexus.storage]\nvalue=17\n"])
def test_exact_block_catalog_contains_distinct_public_policy_aliases(source):
    import tomllib

    config = tomllib.loads(runner.full_block_policy_catalog(source))["nexus"]
    assert config["storage"] == {"value": 17}
    lanes = config["lane_catalog"]
    assert len(lanes) == config["lane_count"] == 513
    assert [lane["index"] for lane in lanes] == list(range(513))
    assert lanes[0]["alias"] == "default"
    assert len({lane["alias"] for lane in lanes}) == 513
    assert all(len(lane["alias"].encode("ascii")) == 128 for lane in lanes[1:])
    with pytest.raises(ValueError, match="already specifies"):
        runner.full_block_policy_catalog("[nexus]\nlane_count=1\n")


def test_exact_frame_uses_certified_large_calibration_and_keeps_reserve():
    import check_native_peer as native

    for overhead in [65_536, 76_581, native.BLOCK_CAP - native.CALIBRATION_FRAME]:
        assert native.calibrated_wire_frame(native.CALIBRATION_FRAME + overhead) + overhead == native.BLOCK_CAP
    for overhead in [972, 65_535, native.BLOCK_CAP]:
        with pytest.raises(ValueError, match="reserve"):
            native.calibrated_wire_frame(native.CALIBRATION_FRAME + overhead)


def test_local_exact_block_preparation_timeout_preserves_other_settings():
    import tomllib

    source = '[sumeragi]\nrole="validator"\n[unrelated]\nvalue=17\n'
    result = tomllib.loads(runner.full_block_producer_config(source))
    assert result == {
        "sumeragi": {"role": "validator", "build_timeout_ms": 45_000,
                     "view_timeout_base_ms": 60_000, "view_timeout_max_ms": 120_000},
        "unrelated": {"value": 17},
    }
    with pytest.raises(ValueError, match="already selects"):
        runner.full_block_producer_config("[sumeragi]\nbuild_timeout_ms=200\n")


def test_live_kura_retries_concurrent_append_only(monkeypatch):
    import check_native_peer as native
    replies = iter([SimpleNamespace(returncode=1, stdout="", stderr='Error: Invalid("held or named source changed")\n'),
                    SimpleNamespace(returncode=0, stdout='{"height":4}', stderr="")])
    monkeypatch.setattr(native.subprocess, "run", lambda *a, **k: next(replies))
    monkeypatch.setattr(native.time, "sleep", lambda _: None)
    assert native.live_kura_tip(["test"], 10) == {"height": 4}


def test_live_kura_propagates_failed_authentication(monkeypatch):
    import check_native_peer as native
    error = SimpleNamespace(returncode=1, stdout='{"height":4}', stderr="invalid certificate")
    monkeypatch.setattr(native.subprocess, "run", lambda *a, **k: error)
    with pytest.raises(RuntimeError, match="invalid certificate"):
        native.live_kura_tip(["test"], 10)

def test_retained_kura_compares_a_reread_of_public_files_only(tmp_path, monkeypatch):
    import check_native_peer as native

    net, store = tmp_path / "net", tmp_path / "source"
    net.mkdir()
    store.mkdir()
    names = {"blocks.count.norito", "blocks.data", "blocks.index", "blocks.hashes"}
    for name in names | {"private-material"}:
        (store / name).write_bytes(name.encode())
    (net / "genesis.signed.nrt").write_bytes(b"signed")
    (net / "genesis.expected_hash").write_text("pin")
    (net / "operator.key").write_bytes(b"private")
    out = tmp_path / "out"
    args = SimpleNamespace(checkpoint="checkpoint", timeout=9)

    def checkpoint(command, timeout):
        assert Path(command[command.index("--store") + 1]).parent == out
        assert timeout == 9
        return b'[{"height": 2}]'

    monkeypatch.setattr(native.subprocess, "check_output", checkpoint)
    native.retain_public_kura(args, net, store, out, 2, {2: [{"height": 2}]})
    assert {p.name for p in out.iterdir()} == {"canonical", "genesis.signed.nrt", "genesis.expected_hash"}
    assert {p.name for p in (out / "canonical").iterdir()} == names
    out = tmp_path / "mismatched"
    with pytest.raises(AssertionError, match="differ"):
        native.retain_public_kura(args, net, store, out, 2, {2: [{"height": 3}]})


def test_capture_exports_only_receipted_public_records(tmp_path):
    import hashlib
    import json
    import check_native_peer as native

    source = tmp_path / "history"
    source.mkdir()
    good = source / f"{2:020d}.sync"
    good.write_bytes(b"verified frames")
    (source / ".pending-makoto").write_bytes(b"uncommitted")
    (source / "observer.key").write_bytes(b"private sentinel")
    checkpoint = tmp_path / "authority.json"
    checkpoint.write_text("{}")
    binary = tmp_path / "peer"
    binary.write_bytes(b"native")
    bundle = tmp_path / "capture"
    original = {"height": 2, "core_hash": "core", "result": "result", "payload_len": 17}
    workload = {"signed_transactions": 1, "transaction_cap_bytes": 512}
    native.capture_public_history(bundle, checkpoint, source, binary, [(2, "core", "result")],
                                  {2: 17}, source_receipts={2: [original] * 4}, workload=workload)
    assert {x.name for x in (bundle / "history").iterdir()} == {good.name}
    comparison = json.loads((bundle / "comparison.json").read_text())
    assert comparison["heights"][0]["proposal_bytes"] == 17
    assert comparison["signed_workload"] == workload
    assert json.loads((bundle / "rust-kura-receipts.json").read_text()) == {
        f"peer{i}": [original] for i in range(4)}
    for line in (bundle / "SHA256SUMS").read_text().splitlines():
        digest, name = line.split("  ", 1)
        assert digest == hashlib.sha256((bundle / name).read_bytes()).hexdigest()
    with pytest.raises(FileExistsError):
        native.capture_public_history(bundle, checkpoint, source, binary, [], {})


@pytest.mark.parametrize("exact_frame,heights", [(None, [8]), (16_696_878, [8, 9])])
def test_continuous_capture_verifies_each_successor(monkeypatch, tmp_path, exact_frame, heights):
    import check_native_peer as native

    history = tmp_path / "history"
    history.mkdir()
    process = SimpleNamespace(returncode=None)
    process.poll = lambda: process.returncode
    process.terminate = lambda: setattr(process, "returncode", 0)
    process.wait = lambda timeout: process.returncode
    monkeypatch.setattr(native.subprocess, "Popen", lambda *a, **k: process)
    monkeypatch.setattr(native.time, "sleep", lambda _: None)
    actual = []

    def advance(controller, height, *, wire_bytes, wire_count):
        actual.append((height, wire_bytes, wire_count))
        (tmp_path / "continuous-history" / f"{height:020}.sync").touch()

    def verify(args, command, net, height, minimum, epoch, sizes, sources):
        size = native.BLOCK_CAP if exact_frame else 2686
        assert epoch == int(height > 8)
        assert minimum == (native.BLOCK_CAP if exact_frame else 0)
        sizes[height] = size
        sources[height] = [{"height": height, "payload_len": size}] * 4
        return (height, "block", "result")

    expected = [(height, "block", "result") for height in heights]
    monkeypatch.setattr(native, "advance", advance)
    monkeypatch.setattr(native, "from_validators", verify)
    monkeypatch.setattr(native, "native", lambda *a: expected)
    sizes, sources = {}, {}
    args = SimpleNamespace(binary="peer", wire_load_bytes=1, timeout=1)
    archive, successors = native.check_continuous(
        args, tmp_path, [], tmp_path, "http://127.0.0.1", "profile", "key", None, 7, 0,
        sizes, sources, exact_frame, boundary=8,
    )
    assert archive == tmp_path / "continuous-history" and successors == expected
    assert list(sources) == list(sizes) == heights
    assert actual == [(height, exact_frame or 2048, 1 if exact_frame else 2) for height in heights]
