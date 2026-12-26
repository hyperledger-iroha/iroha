"""Inert guard, TLS, graph and evidence binding controls for the two canonical images."""

from collections import defaultdict
import hashlib
import json
import struct

import pytest

import parliament_ballot_worker_registration as audit
from parliament_ballot_measurement import historical_inputs, measured_digest, measured_tool_digest


@pytest.mark.parametrize("change", ["none", "list-cap", "list-len", "state", "symbol", "descriptor", "guard"])
def test_initial_eager_state_and_empty_vector(monkeypatch, change):
    records = bytearray(0x200)
    for i, offset in enumerate((0x50, 0xf8, 0x118)):
        struct.pack_into("<Q", records, 24 * i + 16, offset)
    records[0x80 + 0x50 + 0x48] = 1
    struct.pack_into("<4Q", records, 0x80 + 0xf8, 0, 0, 8, 0)
    symbols = [
        ("__RNvNCNKNvNtNtCs123_6norito4core14decode_attempt8OBSERVER0023___RUST_STD_INTERNAL_VAL", 15, 1, 0, 0x1000),
        ("__RNvNtNtNtNtCs123_3std3sys12thread_local11destructors4list5DTORS", 14, 1, 0, 0x1018),
        ("__RNvNvNtNtNtNtCs123_3std3sys12thread_local5guard5apple6enable10REGISTERED", 14, 1, 0, 0x1030),
    ]
    monkeypatch.setattr(audit.tls, "macho", lambda _: {"symbols": symbols})
    sections = {("__DATA", "__thread_data"): {"offset": 0x80, "size": 0x118},
                ("__DATA", "__thread_bss"): {"size": 1},
                ("__DATA", "__thread_vars"): {"offset": 0, "size": 72, "address": 0x1000}}
    if change == "none":
        assert audit.descriptors(records, {"sections": sections}) == {
            "list": 0x1018, "registered": 0x1030, "observer": 0x1000}
        return
    if change == "symbol":
        symbols.append(symbols[0])
    elif change == "guard":
        sections["__DATA", "__thread_bss"]["size"] = 0
    else:
        records[{"list-cap": 0x180, "list-len": 0x190, "state": 0x118, "descriptor": 16}[change]] ^= 1
    with pytest.raises(ValueError):
        audit.descriptors(records, {"sections": sections})


@pytest.fixture
def trace():
    """Four call sites share a single TLS slot and destructor, with two wait branches."""
    once, register, destroy, grow, finish, wait = 0x1200, 0x1300, 0x1400, 0x1500, 0x1600, 0x1700
    labels = {audit.WAIT: wait, audit.ONCE: once, audit.REGISTER: register, audit.DESTROY: destroy,
              audit.GROW: grow, audit.FINISH: finish}
    desc = {"observer": 0x1800, "list": 0x1850, "registered": 0x1870}
    pred = defaultdict(set, {wait: {once + 0x48, once + 0xc4}, grow: {register + 0xc4}, finish: {grow + 0x40}})
    native = {finish + 0x44: "_realloc", finish + 0x58: "_malloc", register + 0x74: "__tlv_atexit"}
    words = {destroy + 8: 0x52800048, destroy + 12: 0x39012008, grow + 0x28: 0x5280008a,
             finish + 0x10: 0xd37cec74}

    def pair(at, reg, target):
        words[at] = 0x90000000 | reg
        words[at + 4] = 0x91000000 | ((target & 0xfff) << 10) | (reg << 5) | reg

    pair(register + 0x20, 0, desc["list"])
    pair(register + 0x48, 0, desc["registered"])
    for i in range(4):
        site = 0x1050 + 0x60 * i
        test = site - 0x30
        saved = 19 if i == 3 else 25
        pred[register].add(site)
        pred[site - 20].add(test)
        for lo, hi in ((test - 20, test), (site - 20, site + 8)):
            for addr in range(lo + 4, hi + 1, 4):
                pred[addr].add(addr - 4)
        pair(test - 20, 0, desc["observer"])
        pair(site - 12, 1, destroy)
        words.update({test - 12: 0xf9400008, test - 8: 0xd63f0100, test - 4: 0x39412008,
                      test: 0x350000e8, site - 20: 0x7100051f, site - 16: 0x54000101,
                      site - 4: 0xaa0003e0 | saved, site: 0x94000000 | ((register - site) // 4),
                      site + 4: 0xaa0003e0 | (saved << 16), site + 8: 0x3901201f | (saved << 5)})
    return words, labels, desc, pred, native, set()


def test_shared_eager_slot_needs_one_first_growth(trace):
    result = audit.runtime_bound(*trace)
    assert len(result["registration_calls_and_state_tests"]) == 4
    assert result["ordinary_conditional_max"] == {
        "observer_registrations": 1, "destructor_capacity": 4, "list_malloc_calls": 1,
        "list_requested_bytes": 64, "list_realloc_calls": 0, "list_guard_tlv_atexit_calls": 1,
        "once_wait_calls": 0, "thread_new_via_wait": 0,
    }


@pytest.mark.parametrize("offset", [-68, -64, -60, -56, -52, -48, -20, -16, -12, -8, -4, 0, 4, 8])
def test_altered_guard_accessor_or_reset_refuses(trace, offset):
    trace[0][0x1050 + offset] ^= 0x80000000 if offset == 0 else 1
    with pytest.raises(ValueError):
        audit.runtime_bound(*trace)


@pytest.mark.parametrize("offset", [-68, -52, -20, -4, 0, 8])
def test_registration_guard_refuses_landing_pad_entry(trace, offset):
    trace[-1].add(0x1050 + offset)
    with pytest.raises(ValueError, match="landing pad"):
        audit.runtime_bound(*trace)


@pytest.mark.parametrize("change", ["wait", "entry", "missing", "guard", "compare", "list", "destroy",
                                    "grow", "stride", "register", "native", "extra"])
def test_inconsistent_runtime_graph_refuses(trace, change):
    words, labels, desc, pred, native, _ = trace
    if change == "wait":
        pred[labels[audit.WAIT]].add(0x1000)
    elif change == "entry":
        pred[0x104c].add(0x1000)
    elif change == "missing":
        pred[labels[audit.REGISTER]].remove(0x1050)
    elif change == "guard":
        desc["registered"] += 8
    elif change == "compare":
        pred[0x1050 - 20].clear()
    elif change == "list":
        desc["list"] += 8
    elif change == "destroy":
        words[labels[audit.DESTROY] + 12] ^= 1
    elif change == "grow":
        words[labels[audit.GROW] + 0x28] ^= 0x80
    elif change == "stride":
        words[labels[audit.FINISH] + 0x10] ^= 0x10000
    elif change == "register":
        native[labels[audit.REGISTER] + 0x74] = "_other"
    elif change == "native":
        native[labels[audit.FINISH] + 0x58] = "_realloc"
    else:
        pred[labels[audit.FINISH]].add(0x1000)
    with pytest.raises(ValueError):
        audit.runtime_bound(*trace)


def test_runtime_window_rejects_mid_block_edges_or_landing_pads(monkeypatch):
    data = bytes(0x100)
    monkeypatch.setattr(audit, "WINDOWS", {})
    monkeypatch.setattr(audit, "REGISTER_SHA256", {"accel": hashlib.sha256(data[:0xec]).hexdigest()})
    incoming = defaultdict(set)
    args = ("accel", {audit.REGISTER: 0}, {0: {"end": 0x100}}, data, 0, incoming)
    assert audit.checked_windows(*args, set()) == {audit.REGISTER: audit.REGISTER_SHA256["accel"]}
    with pytest.raises(ValueError, match="alternate"):
        audit.checked_windows(*args, {0x18})
    incoming[0x10].add(0xf0)
    with pytest.raises(ValueError, match="alternate"):
        audit.checked_windows(*args, set())
    with pytest.raises(ValueError, match="window"):
        audit.checked_windows(*args[:3], b"!" + data[1:], *args[4:], set())


def test_projection_rejects_graph_or_partition_substitution():
    labels = {name: hex(i) for i, name in enumerate((audit.routing.VERIFIER["canonical"],
                                                    *audit.routing.FAILURES, *audit.routing.RUNTIME))}
    graph = {"reachable_instructions": [0, 1, 9, 10, 11, 12], "reachable_functions": [0, 1],
             "edges": [[0, i, "call"] for i in (1, 9, 10, 11, 12)],
             "frontiers": [{"address": i, "kind": "native_edge", "detail": "_malloc", "owner_name": "stub"}
                           for i in (9, 10, 11, 12)]}
    parsed = {name: int(value, 16) for name, value in labels.items()}
    inventory = {"known_writers": [], "guards": {}}
    projected = audit.routing.conditional_sites(graph, parsed, 0, inventory)
    expected = {"graph_sha256": hashlib.sha256(json.dumps(graph, sort_keys=True, separators=(",", ":")).encode()).hexdigest(),
                "conditional_allocation": projected}
    binding = {"entries": labels, "activation": inventory, "verifier": {"with_landing_pads": expected}}
    pred, nodes = audit.projected_graph(graph, binding)
    assert nodes == {0, 9, 10, 11, 12} and pred[9] == {0}
    expected["conditional_allocation"] = {}
    with pytest.raises(ValueError, match="partition"):
        audit.projected_graph(graph, binding)
    graph["edges"].append([9, 1, "call"])
    with pytest.raises(ValueError, match="graph"):
        audit.projected_graph(graph, binding)


def test_cross_campaign_binding_refuses(monkeypatch, tmp_path):
    monkeypatch.setattr(audit.tls, "inspect_worker", lambda *args: {"worker_address": "0x1000"})
    monkeypatch.setattr(audit.routing, "match_source", lambda *args: None)
    with pytest.raises(ValueError, match="canonical worker"):
        audit.inspect_worker(tmp_path, "accel", {"worker_address": "0x1100"}, {})


def test_cli_fresh_receipt_and_prior_binding(monkeypatch, tmp_path):
    dest = tmp_path / "output.json"
    args = ["--root", str(tmp_path), "--output", str(dest)]
    monkeypatch.setattr(audit, "inspect_worker", lambda root, mode, binding, inputs: {"binary_sha256": mode})
    with pytest.raises(ValueError, match="canonical source changed"):
        audit.report(tmp_path)
    assert audit.main(args) == 1 and not dest.exists()
    historical_inputs(monkeypatch, tmp_path, audit, runtime=audit)
    assert audit.main(args) == 0
    assert audit.main(args) == 1 and json.loads(dest.read_bytes()) == audit.report(tmp_path)
    monkeypatch.setattr(audit, "PRIOR", dest)
    with pytest.raises(ValueError, match="routing receipt"):
        audit.report(tmp_path)


def test_installed_receipt_uses_the_same_canonical_tls_and_verifier_inputs():
    folder = audit.PRIOR.parent
    report, tls, routing = (audit.tls.strict_json((folder / f"worker-{name}.json").read_text())
                            for name in ("registration", "tls", "routing"))
    assert report["schema"] == "parliament-arm64-worker-registration-v1" and report["inputs_unchanged"]
    assert report["routing_sha256"] == hashlib.sha256(audit.PRIOR.read_bytes()).hexdigest()
    assert report["tool_sha256"] == {name: measured_tool_digest(name) for name in audit.TOOLS}
    assert report["source_sha256"] == audit.SOURCES == {path: measured_digest(path) for path in audit.SOURCES}
    for flag in ("complete_workspace_certificate", "complete_native_cost_certificate",
                 "unconditional_runtime_bound", "independent_review", "production_qualified",
                 "profile_qualified", "worker_executed"):
        assert report[flag] is False
    assert set(report["workers"]) == {"accel", "portable"}
    for mode, row in report["workers"].items():
        image = "canonical/" + mode
        prior, memory = routing["workers"][image], tls["workers"][image]
        for key in ("binary_sha256", "build_record_sha256", "image_binding_sha256",
                    "worker_address", "worker_root", "stack_audit_sha256"):
            assert row[key] == prior[key] == memory[key]
        assert row["template_bytes"] == memory["template_bytes"] == 6488
        assert row["verifier_graph_sha256"] == prior["verifier"]["with_landing_pads"]["graph_sha256"]
        assert len(row["registration_calls_and_state_tests"]) == 4 and len(row["wait_callers"]) == 2
        assert row["runtime_windows_sha256"][audit.REGISTER] == audit.REGISTER_SHA256[mode]
        bounds = row["ordinary_conditional_max"]
        assert bounds["list_malloc_calls"] == bounds["observer_registrations"] == 1
        assert bounds["once_wait_calls"] == bounds["list_realloc_calls"] == 0
        assert bounds["list_requested_bytes"] == 64
        assert row["unrestricted_native_sites"]["_malloc"] == 3
        assert row["native_sites_outside_failure_entries"]["_realloc"] == 1
