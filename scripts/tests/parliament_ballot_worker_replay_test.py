"""Controls for the integrated worker evidence and its strict time verdict."""

from collections import defaultdict
from hashlib import sha256
import struct

import pytest

import parliament_ballot_worker_replay as replay
from parliament_ballot_measurement import historical_inputs, measured_tool_digest


@pytest.fixture
def timing():
    return replay.tls.strict_json((replay.FOLDER / "timing.json").read_text())


def test_same_positions_do_not_override_new_misses(timing):
    result = replay.elapsed(timing)
    assert result["previous_14_maximum_ns"] == 106_972_958
    assert result["observations"] == 1426 and result["misses"] == 4 and not result["strict_time_pass"]
    assert [v["misses"] for v in result["groups"].values()] == [3, 0, 0, 1, 0, 0, 1]
    # Boundary values in a separate timing series still count as misses.
    timing["charged"]["times_ns"][0] = replay.LIMIT_NS
    timing["misses"] += 1
    assert replay.elapsed(timing)["groups"]["charged"]["misses"] == 1


@pytest.mark.parametrize("case", ["omit", "subset", "index", "launch", "limit", "discard", "pass",
                                  "replace", "missing", "duplicate", "zero", "label", "maximum"])
def test_timing_refuses_partial_or_inconsistent_comparison(timing, case):
    if case == "omit":
        timing["runs"].pop()
    elif case == "subset":
        timing["runs"][0]["cases"]["vote3"]["cold_input_valid"].pop()
    elif case == "index":
        timing["positions"][0][3] = -1
    elif case == "launch":
        timing["canonical"]["supervised_ns"]["misses"] = 0
    elif case == "limit":
        timing["limit_exclusive_ns"] += 1
    elif case == "discard":
        timing["runs"][0]["misses"].pop()
    elif case == "pass":
        timing["strict_time_pass"] = True
    elif case == "replace":
        timing["canonical_cases"][0][1] = timing["canonical_cases"][0][2] + 1
    elif case == "missing":
        timing["charged"]["times_ns"].pop()
    elif case == "duplicate":
        timing["positions"][1] = timing["positions"][0]
    elif case == "zero":
        timing["charged"]["times_ns"][0] = 0
    elif case == "label":
        timing["canonical_cases"][0][0] = "missing"
    else:
        timing["runs"][0]["maximum_ns"] -= 1
    with pytest.raises(ValueError):
        replay.elapsed(timing)


@pytest.mark.parametrize("change", ["none", "old-offset", "duplicate", "vector", "state", "gap", "guard"])
def test_relocated_slot_with_empty_destructor_list(monkeypatch, change):
    data = bytearray(0x200)
    for i, offset in enumerate([0x88, 0xf8, 0x118]):
        struct.pack_into("<Q", data, 16 + i * 24, offset)
    data[0x80 + 0x88 + 0x48] = 1
    struct.pack_into("<4Q", data, 0x80 + 0xf8, 0, 0, 8, 0)
    symbols = [
        ("__RNvNCNKNvNtNtCs123_6norito4core14decode_attempt8OBSERVER0023___RUST_STD_INTERNAL_VAL", 15, 1, 0, 0x1000),
        ("__RNvNtNtNtNtCs123_3std3sys12thread_local11destructors4list5DTORS", 14, 1, 0, 0x1018),
        ("__RNvNvNtNtNtNtCs123_3std3sys12thread_local5guard5apple6enable10REGISTERED", 14, 1, 0, 0x1030),
    ]
    monkeypatch.setattr(replay.tls, "macho", lambda _: {"symbols": symbols})
    sections = {("__DATA", "__thread_data"): {"offset": 0x80, "size": 0x118, "address": 0x2000},
                ("__DATA", "__thread_bss"): {"address": 0x2118, "size": 6208, "zerofill": True},
                ("__DATA", "__thread_vars"): {"offset": 0, "size": 72, "address": 0x1000}}
    if change == "none":
        assert replay.descriptors(data, {"sections": sections}) == {
            "observer": 0x1000, "list": 0x1018, "registered": 0x1030}
        return
    if change == "old-offset":
        data[16] = 0x50
    elif change == "duplicate":
        symbols.append(symbols[0])
    elif change == "gap":
        sections["__DATA", "__thread_bss"]["address"] += 8
    elif change == "guard":
        sections["__DATA", "__thread_bss"]["zerofill"] = False
    else:
        data[0x80 + (0xf8 if change == "vector" else 0xd0)] ^= 1
    with pytest.raises(ValueError):
        replay.descriptors(data, {"sections": sections})


@pytest.mark.parametrize("change", ["none", "callback", "wait", "grow", "extra", "native", "pad", "entry", "byte"])
def test_relocated_runtime_destinations(monkeypatch, change):
    reg = replay.registration
    labels = {reg.ONCE: 0x1000, reg.REGISTER: 0x1100, reg.WAIT: 0x1200, reg.GROW: 0x1300,
              replay.GROW_ONE: 0x1400, replay.RUN_DTORS: 0x1500}
    functions = {pc: {"end": pc + 0x100} for pc in labels.values()}
    pred = defaultdict(set, {0x1200: {0x1048, 0x10c4}, 0x1300: {0x11c4}, 0x1400: {0x11e4}})
    landing = set()
    words = {0x1168: 0x90000000, 0x116c: 0x91000000 | (0x500 << 10)}
    native = {0x1174: "__tlv_atexit"}
    data = bytearray(0x200)
    monkeypatch.setattr(reg, "WINDOWS", {})
    monkeypatch.setattr(replay, "REGISTER", {"accel": sha256(data[0x100:0x1ec]).hexdigest()})
    monkeypatch.setattr(replay, "ONCE", sha256(data[:0xe0]).hexdigest())
    args = ("accel", labels, functions, data, 0x1000, pred, landing, words, native)
    if change == "none":
        assert replay.windows(*args)[reg.ONCE] == replay.ONCE
        return
    if change == "callback":
        labels[replay.RUN_DTORS] += 4
    elif change in ("wait", "grow", "extra"):
        pred[{"wait": 0x1200, "grow": 0x1300, "extra": 0x1400}[change]].pop()
    elif change == "native":
        native.clear()
    elif change == "pad":
        landing.add(0x1134)
    elif change == "entry":
        pred[0x1048].add(0x2100)
    else:
        data[0x100] = 1
    with pytest.raises(ValueError):
        replay.windows(*args)


def test_runtime_refuses_different_worker(tmp_path, monkeypatch):
    monkeypatch.setattr(replay.routing, "match_source", lambda *args: None)
    monkeypatch.setattr(replay.tls, "read_bound", lambda *args: b"other")
    with pytest.raises(ValueError, match="canonical image"):
        replay.runtime(tmp_path, "accel", {"binary_sha256": "missing"}, {})


def test_report_rejects_mixed_or_changed_evidence(tmp_path, monkeypatch):
    with pytest.raises(ValueError, match="source changed"):
        replay.report(tmp_path)
    historical_inputs(monkeypatch, tmp_path, replay, runtime=replay.registration)
    monkeypatch.setattr(replay, "CHECKS", {"routing": (replay.routing, "changed")})
    monkeypatch.setattr(replay.routing, "report", lambda root: {})
    with pytest.raises(ValueError, match="routing"):
        replay.report(tmp_path)
    monkeypatch.setattr(replay, "TIMING", "changed")
    with pytest.raises(ValueError, match="measurement"):
        replay.report(tmp_path)


def test_cli_keeps_failures_and_refuses_to_overwrite(tmp_path, monkeypatch):
    dest = tmp_path / "result.json"
    args = ["--root", str(tmp_path), "--output", str(dest)]
    monkeypatch.setattr(replay, "report", lambda root: {"elapsed": {"strict_time_pass": False}})
    assert replay.main(args) == 1
    original = dest.read_bytes()
    monkeypatch.setattr(replay, "report", lambda root: {"elapsed": {"strict_time_pass": True}})
    assert replay.main(args) == 2 and dest.read_bytes() == original
    assert replay.main([*args[:-1], str(tmp_path / "different.json")]) == 0


def test_measured_workers_and_compiled_path_evidence_are_bound(timing):
    receipt = replay.tls.strict_json((replay.FOLDER / "worker-replay.json").read_text())
    peaks = (replay.FOLDER / "charged-peaks.json").read_bytes()
    assert sha256(peaks).hexdigest() == timing["charged_peaks_sha256"]
    assert receipt["timing_sha256"] == replay.TIMING == sha256((replay.FOLDER / "timing.json").read_bytes()).hexdigest()
    assert receipt["elapsed"] == replay.elapsed(timing)
    assert receipt["head"] == timing["head"] and receipt["inputs_unchanged"]
    assert receipt["component_sha256"] == {k: v[1] for k, v in replay.CHECKS.items()}
    for name, expected in receipt["tool_sha256"].items():
        assert measured_tool_digest(name) == expected
    for flag in ("production_qualified", "profile_qualified", "complete_native_cost_certificate",
                 "complete_workspace_certificate", "worker_executed", "independent_review"):
        assert receipt[flag] is False
    for mode in replay.tls.MODES:
        worker = receipt["workers"]["canonical/" + mode]
        assert {item["binary_sha256"] for item in worker.values()} == {timing["builds"][mode]["build"]["worker_sha256"]}
        assert len(worker["release"]["guarded_sites"]) == 14
        assert len(worker["release"]["system_drops_outside_guard"]) == 2
        runtime = worker["runtime"]
        assert runtime["template_bytes"] == 6488 and runtime["ordinary_conditional_max"]["list_requested_bytes"] == 64
        assert runtime["thread"]["per_constructor_reaching_arc_allocation"]["malloc_requested_bytes"] == 56
        charged = receipt["workers"]["charged/" + mode]
        assert charged["dispatch"]["binary_sha256"] == (
            replay.tls.strict_json(peaks.decode())["workers"][mode]["charged_binary_sha256"])
