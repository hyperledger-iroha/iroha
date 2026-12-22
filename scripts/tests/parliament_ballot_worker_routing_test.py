"""Inert ARM64 allocator control graphs, guard mutations and timed-image bindings."""

from collections import Counter
import hashlib
import json
from pathlib import Path
import struct

import pytest

import parliament_ballot_worker_routing as routing


@pytest.mark.parametrize("family", ["canonical", "charged"])
def test_private_symbol_storage_and_zero_fill_are_required(monkeypatch, family):
    canonical = family == "canonical"
    symbol = "__RNvNtCs123_24canonical_resource_probe9workspace6ACTIVE.0" if canonical else "__MergedGlobals"
    metadata = {"symbols": [(symbol, 14, 1, 0, 0x1008, 0, 0)],
                "sections": [("__DATA", "__common" if canonical else "__bss", 0x1000, 32, 0, True)]}
    monkeypatch.setattr(routing.tls, "macho", lambda _: metadata)
    assert routing.flag_location(b"", family) == (symbol, 0x1008)
    metadata["symbols"] *= 2
    with pytest.raises(ValueError, match="ambiguous"):
        routing.flag_location(b"", family)
    metadata["symbols"].pop()
    metadata["sections"][0] = (*metadata["sections"][0][:-1], False)
    with pytest.raises(ValueError, match="storage"):
        routing.flag_location(b"", family)
    metadata["symbols"][0] = (symbol, 15, 1, 0, 0x1008, 0, 0)
    with pytest.raises(ValueError, match="nonlocal"):
        routing.flag_location(b"", family)


def test_backward_page_resolution_requires_exact_register_and_byte():
    pair = {0x2000: 0xf0ffffe8, 0x2004: 0x91040108}
    routing.check_address(pair, 0x2000, 8, 0x1100)
    with pytest.raises(ValueError, match="pair"):
        routing.check_address(pair, 0x2000, 9, 0x1100)
    with pytest.raises(ValueError, match="byte"):
        routing.check_address(pair, 0x2000, 8, 0x1101)


def test_merged_charge_fields_exclude_only_reviewed_disjoint_eight_byte_stores():
    code = {0: ("adrp", "x21, 0x1000"), 4: ("add", "x21, x21, #0x800"),
            8: ("str", "xzr, [x21, #0x10]"), 12: ("str", "xzr, [x21, #0x8]"),
            16: ("stlrb", "wzr, [x21]"), 20: ("ret", "")}
    words = {8: 0xf9000abf, 12: 0xf90006bf, 16: 0x089ffebf}
    graph = {pc: ([] if pc == 20 else [pc + 4]) for pc in code}
    args = (code, words, graph, 0, 0x1800, "resource_contract::workspace::run")
    assert routing.checked_accesses(*args)[0]["value"] == 0
    words[12] = 0xf90002bf
    with pytest.raises(ValueError, match="flag-derived"):
        routing.checked_accesses(*args)
    words[12] = 0xf90006bf
    code[12] = ("str", "xzr, [x21, #0x1]")
    with pytest.raises(ValueError, match="flag-derived"):
        routing.checked_accesses(*args)


@pytest.fixture
def image():
    """Build a byte-level worker, supervisor and routed allocator without any real executable."""
    start, run, routed, verify = 0x1000, 0x1040, 0x1060, 0x1080
    stop, malloc, align = 0x1100, 0x110c, 0x1118
    exits = {stop: "__exit", malloc: "_malloc", align: "_posix_memalign"}
    text = bytearray(struct.pack("<I", 0xd503201f) * 64)
    code = {pc: ("nop", "") for pc in range(start, start + len(text), 4)}

    def emit(pc, op, args, word):
        code[pc] = op, args
        struct.pack_into("<I", text, pc - start, word)

    def call(pc, target):
        emit(pc, "bl", hex(target), 0x94000000 | (((target - pc) // 4) & 0x3ffffff))

    for pc, reg in ((start, 26), (start + 8, 26), (start + 16, 26), (run, 8), (routed, 8)):
        emit(pc, "adrp", f"x{reg}, 0x1000", 0x90000000 | reg)
        emit(pc + 4, "add", f"x{reg}, x{reg}, #0x800", 0x91200000 | reg << 5 | reg)
    emit(0x1018, "mov", "w27, #0x1", 0x5280003b)
    emit(0x1028, "stlrb", "w27, [x26]", 0x089fff5b)
    call(0x102c, verify)
    emit(0x1030, "stlrb", "wzr, [x26]", 0x089fff5f)
    emit(0x1048, "stlrb", "wzr, [x8]", 0x089ffd1f)
    emit(0x1068, "ldaprb", "w8, [x8]", 0x38bfc108)
    emit(0x106c, "cbz", "w8, 0x1074", 0x34000048)
    call(0x1070, stop)
    call(0x1074, malloc)
    call(0x1078, align)
    call(verify, routed)
    call(0x1084, 0x1090)
    call(0x1088, 0x10c0)
    call(0x1090, malloc)
    call(0x10c0, align)
    for pc in (0x1034, 0x104c, 0x107c, 0x108c, 0x1094, 0x10a0, 0x10b0, 0x10c4, 0x10d0):
        emit(pc, "ret", "", 0xd65f03c0)
    prefix = "canonical_resource_probe::workspace::"
    labels = {prefix + "worker": start, prefix + "run": run, routing.ROUTED: routed,
              routing.VERIFIER["canonical"]: verify}
    labels.update(zip((*routing.FAILURES, *routing.RUNTIME), range(0x1090, 0x10e0, 16), strict=True))
    functions = {pc: {"name": name, "end": end} for (name, pc), end in
                 zip(labels.items(), [*list(labels.values())[1:], 0x1100], strict=True)}
    return (code, text, start, functions, exits, {}, start, verify, "canonical", 0x1800), labels


def test_dominating_guard_and_conditioned_native_site_partition(image):
    args, labels = image
    contract = routing.inspect_activation(*args)
    assert contract["worker_activation"] == "0x1028" and contract["verification_call"] == "0x102c"
    assert contract["guards"][routing.ROUTED]["requires_no_normal_return"] == {"0x1070": "__exit"}
    audit = routing.native_inventory(*args[:6], args[7], labels, contract, verifier=True)
    for row in audit.values():
        assert row["unrestricted_sites"] == {"_malloc": 2, "_posix_memalign": 2}
        cuts = row["conditional_allocation"]
        assert (cuts["unrestricted"], cuts["ordinary_guarded"], cuts["remaining_if_active"],
                cuts["remaining_if_active_outside_failure_entries"]) == (4, 2, 2, 1)
        first, second = cuts["remaining_sites_if_active"]
        assert first["requires_failure_entry"] and not second["requires_failure_entry"]
        assert second["required_runtime_entries_outside_failures"] == [routing.RUNTIME[0]]
    contract["known_writers"].append(hex(args[7]))
    with pytest.raises(ValueError, match="known flag writer"):
        routing.native_inventory(*args[:6], args[7], labels, contract, verifier=True)


@pytest.mark.parametrize("mutation", ["adrp", "origin", "activate", "clear", "acquire", "consume", "exit",
                                      "before-activation", "bypass-load", "callee", "pad", "removed"])
def test_misrouting_is_rejected(image, mutation):
    args, _ = image
    code, text, _, _, stubs, tables = args[:6]
    if mutation in ("adrp", "origin", "activate", "clear", "acquire", "consume"):
        offset = {"adrp": 0, "origin": 0x18, "activate": 0x28, "clear": 0x30,
                  "acquire": 0x68, "consume": 0x6c}[mutation]
        text[offset] ^= 1
    elif mutation == "exit":
        stubs[0x1100] = "_could_return"
    elif mutation in ("before-activation", "bypass-load"):
        pc = 0x1024 if mutation == "before-activation" else 0x1064
        code[pc] = ("cbnz", f"w8, {pc + 8:#x}")
        struct.pack_into("<I", text, pc - 0x1000, 0x35000048)
    elif mutation == "callee":
        stubs[0x110c] = "_calloc"
    elif mutation == "pad":
        tables[0x1060] = {}
    else:
        code[0x1000] = "nop", ""
    with pytest.raises(ValueError):
        routing.inspect_activation(*args)


def test_omitted_termination_condition_keeps_native_sites_reachable(image):
    args, labels = image
    contract = routing.inspect_activation(*args)
    contract["guards"][routing.ROUTED]["requires_no_normal_return"].clear()
    with pytest.raises(ValueError, match="partition"):
        routing.native_inventory(*args[:6], args[7], labels, contract, verifier=True)


def test_no_duplicate_images_or_overwrite(monkeypatch, tmp_path):
    def inspect(root, family, mode, inputs):
        return {"binary_sha256": hashlib.sha256((family + mode).encode()).hexdigest()}

    monkeypatch.setattr(routing, "inspect_worker", inspect)
    dest = tmp_path / "receipt.json"
    args = ["--root", str(tmp_path), "--output", str(dest)]
    assert routing.main(args) == 0
    original = json.loads(dest.read_bytes())
    assert original == routing.report(tmp_path)
    assert routing.main(args) == 1 and original == json.loads(dest.read_bytes())
    monkeypatch.setattr(routing, "inspect_worker", lambda *args: inspect(tmp_path, "x", "y", {}))
    with pytest.raises(ValueError, match="duplicate"):
        routing.report(tmp_path)


def test_refuse_workspace_source_drift(monkeypatch, tmp_path):
    monkeypatch.setattr(routing.tls, "inspect_worker", lambda *args: {})
    path = tmp_path / "workspace.rs"
    path.write_text("changed source")
    monkeypatch.setitem(routing.SOURCES, "canonical", (str(path), "0" * 64))
    with pytest.raises(ValueError, match="reviewed worker source"):
        routing.inspect_worker(tmp_path, "canonical", "accel", {})


def test_retained_native_routing_binds_both_traversals_and_timed_images():
    root = Path(__file__).resolve().parents[2]
    folder = root / "docs/validation/parliament_ballot_resource_bindings_20261222"
    report, exceptional = (routing.tls.strict_json((folder / f"worker-{name}.json").read_text())
                           for name in ("routing", "exceptions"))
    assert report["schema"] == "parliament-arm64-worker-routing-v1" and report["inputs_unchanged"]
    for flag in ("worker_executed", "unconditional_activation", "complete_allocation_coverage",
                 "complete_native_cost_certificate", "complete_workspace_certificate",
                 "profile_qualified", "production_qualified", "independent_review"):
        assert report[flag] is False
    assert report["tool_sha256"] == {
        name: hashlib.sha256((root / "scripts" / name).read_bytes()).hexdigest() for name in routing.TOOLS
    }
    assert report["workers"].keys() == exceptional["workers"].keys()
    for name, row in report["workers"].items():
        previous = exceptional["workers"][name]
        for key in ("binary_sha256", "build_record_sha256", "stack_audit_sha256",
                    "image_binding_sha256", "worker_root", "worker_address"):
            assert row[key] == previous[key]
        family = name.split("/")[0]
        source, expected = routing.SOURCES[family]
        assert row["workspace_sha256"] == expected == hashlib.sha256((root / source).read_bytes()).hexdigest()
        canonical = family == "canonical"
        assert row["merged_byte_inferred"] == (not canonical)
        inventory = row["activation"]
        assert row["worker_address"] == row["entries"][row["worker_root"]]
        assert row["worker_address"] in inventory["known_writers"]
        assert len(inventory["known_writers"]) == 2
        assert [item["value"] for item in inventory["flag_accesses"][row["worker_root"]]
                if item["kind"] == "store"] == [1, 0]
        assert len(inventory["guards"]) == (1 if canonical else 4)
        stops = [v for g in inventory["guards"].values() for v in g["requires_no_normal_return"].values()]
        assert stops == (["__exit"] if canonical else ["resource_contract::workspace::exhausted"])
        for label in ("ordinary", "with_landing_pads"):
            worker, verifier = row["worker"][label], row["verifier"][label]
            assert worker["graph_sha256"] == previous[label]["graph_sha256"]
            assert worker["frontiers"] == previous[label]["frontiers"]
            assert sum(worker["unrestricted_sites"][k] for k in routing.ALLOC) == (6 if canonical else 12)
            assert verifier["unrestricted_sites"]["_free"] == (8 if canonical else 6)
            cuts = verifier["conditional_allocation"]
            assert cuts["unrestricted"] == (6 if canonical else 10)
            assert cuts["ordinary_guarded"] == (2 if canonical else 6)
            assert cuts["remaining_if_active"] == len(cuts["remaining_sites_if_active"]) == 4
            assert cuts["remaining_if_active_outside_failure_entries"] == (4 if canonical else 0)
            runtime = Counter()
            for site in cuts["remaining_sites_if_active"]:
                assert site["requires_failure_entry"] == (not canonical)
                runtime.update(site["required_runtime_entries_outside_failures"])
            assert runtime == (dict.fromkeys(routing.RUNTIME, 2) if canonical else {})
        assert not row["verifier"]["with_landing_pads"]["additional_sites"]
        added = [symbol for _, symbol in row["worker"]["with_landing_pads"]["additional_sites"]]
        assert added == (["_free", "_free"] if canonical else [])
