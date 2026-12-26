"""Regression checks for the captured ARM64 provider call paths."""

import json
import struct

import pytest

import parliament_ballot_worker_dispatch as audit
from parliament_ballot_measurement import measured_tool_digest


@pytest.mark.parametrize("mode", ["accel", "portable"])
def test_measured_images_cover_both_graphs_and_every_successor(mode):
    raw = (audit.FOLDER / "worker-dispatch.json").read_bytes()
    assert audit.digest(raw) == "5996effe6f3239b26b1d44c0ec8a2103186bf7b22a60571e62bea6fa581e2c9d"
    receipt = json.loads(raw)
    assert receipt["inputs_unchanged"]
    for flag in ("worker_executed", "complete_native_cost_certificate", "complete_workspace_certificate",
                 "actual_dispatch_verified", "independent_review", "production_qualified"):
        assert receipt[flag] is False
    assert set(receipt["tool_sha256"]) == set(audit.TOOLS)
    for name, sha in receipt["tool_sha256"].items():
        assert measured_tool_digest(name) == sha
    timing = (audit.FOLDER / "timing.json").read_bytes()
    assert receipt["timing_sha256"] == audit.TIMING == audit.digest(timing)
    sources = {}
    for part in ("provider", "expansion", "routing"):
        data = (audit.FOLDER / f"worker-{part}.json").read_bytes()
        assert audit.digest(data) == json.loads(timing)["workers_sha256"][part]
        sources[part] = json.loads(data)["workers"]
    assert len(receipt["workers"]) == 4
    for family in ("charged", "canonical"):
        key = family + "/" + mode
        case = receipt["workers"][key]
        assert all(workers[key]["binary_sha256"] == case["binary_sha256"] for workers in sources.values())
        for scope in ("worker", "verifier"):
            assert case["graph_sha256"][scope] == sources["routing"][key][scope]["with_landing_pads"]["graph_sha256"]
        provider = sources["provider"][key]
        assert case["indirect_fill_sites"] == provider["indirect_fill_sites"]
        assert case["provider_table"] == provider["provider_table"]
        assert case["encrypt_target"] == provider["entries"][mode]
        assert case["callers"].keys() == {"fold", "leaf", "node"}
        for name, row in case["callers"].items():
            assert row["normalized_sha256"] == audit.WINDOWS[name][mode]
            visits = row["caller_instructions_through_fill_call"]
            expected = {hex(int(row["constructor_call"], 16) + path[-1][1]):
                        sum((hi - lo) // 4 + 1 for lo, hi in path) for path in audit.handoffs(mode, name)}
            assert visits == expected
            assert sorted(visits.values()) == {"fold": [26], "node": [26 if mode == "accel" else 23],
                                               "leaf": [27, 30, 33]}[name]


@pytest.mark.parametrize("change", ["none", "constructor", "load", "store", "branch", "argument", "fill", "join"])
def test_checked_fold_rejects_modified_pair_or_alternate_entry(change):
    # Canonical accelerated caller, beginning four instructions before BL.
    raw = bytes.fromhex(
        "a8e301d1e92b40f92001008be1030aaae5200094a88358f8a9e301d12081c03ca003973c298141f8"
        "a90318f81f0500b1c1290054a92377a9e94700f9e85300f9e81b40f9bf0208eb212a0054a8e301d1"
        "a04302d1e13740f9e22f40b9e30316aae40315aa03220094")
    pc = 0x1000175f8
    words = {pc + i * 4 - 16: w for i, (w,) in enumerate(struct.iter_unpack("<I", raw))}
    pred = {q: {q - 4} for q in words}
    args = ("accel", "fold", pc, words, pred, 0x10001f98c, 0x10001fe58)
    if change == "none":
        assert audit.checked_caller(*args)["caller_instructions_through_fill_call"] == {"0x10001764c": 26}
        return
    if change == "join":
        pred[pc + 4].add(pc - 4)
    else:
        words[pc + {"constructor": 0, "load": 12, "store": 16, "branch": 32, "argument": 64, "fill": 84}[change]] ^= 1
    with pytest.raises(ValueError, match="changed|alternate"):
        audit.checked_caller(*args)


@pytest.mark.parametrize("change", ["none", "ctor", "caller", "target", "loop", "landing", "spill", "register"])
def test_call_inventory_and_loop_entries_fail_closed(monkeypatch, change):
    ctor, fill = 0x1000, 0x2000
    edges = [[pc, ctor, "call"] for pc in (4, 8, 12)] + [[pc, fill, "call"] for pc in (20, 24, 28, 32, 36)]
    edges += [[fill + 4 * x, fill + 4 * (x + 1), "step"] for x in range(85)]
    edges += [[fill + 4 * x, fill + 4 * y, "join"] for x, y in [(59, 26), (24, 60), (80, 74), (69, 81)]]
    graph = {"edges": edges, "landing_pad_seeds": [],
             "frontiers": [{"kind": "indirect_call", "address": fill + i * 4, "detail": reg}
                           for i, reg in [(56, "x26"), (85, "x8")]]}

    def caller(mode, name, *args):
        calls = {"fold": (20,), "leaf": (24, 28, 32), "node": (36,)}
        return {"caller_instructions_through_fill_call": {hex(i): 1 for i in calls[name]}}

    monkeypatch.setattr(audit, "checked_caller", caller)
    if change == "none":
        assert len(audit.check_graph("accel", graph, {}, ctor, fill)) == 3
        return
    if change == "ctor":
        edges.append([5, ctor, "extra"])
    elif change == "caller":
        edges.pop(3)
    elif change == "target":
        edges[3][0] = 40
    elif change == "loop":
        edges.pop()
    elif change == "landing":
        graph["landing_pad_seeds"].append([fill, fill + 4])
    elif change == "spill":
        edges.append([fill, fill + 81 * 4, "extra"])
    else:
        graph["frontiers"][1]["detail"] = "x26"
    with pytest.raises(ValueError, match="changed|alternate"):
        audit.check_graph("accel", graph, {}, ctor, fill)


def test_missing_worker_and_changed_receipt_refuse_publication(tmp_path, monkeypatch):
    with pytest.raises(ValueError, match="unknown"):
        audit.handoffs("other", "node")
    with pytest.raises((OSError, ValueError)):
        audit.report(tmp_path)
    with pytest.raises((OSError, ValueError)):
        audit.inspect(tmp_path, "charged", "accel",
                      {part: {"workers": {"charged/accel": {}}} for part in ("routing", "expansion", "provider")}, {})
    monkeypatch.setattr(audit, "FOLDER", tmp_path)
    (tmp_path / "timing.json").write_bytes(b"{}")
    output = tmp_path / "receipt"
    args = ["--root", str(tmp_path), "--output", str(output)]
    assert audit.main(args) == 1 and not output.exists()
    monkeypatch.setattr(audit, "report", lambda root: {"production_qualified": False})
    assert audit.main(args) == 0
    assert json.loads(output.read_bytes()) == {"production_qualified": False}
    assert audit.main(args) == 1
