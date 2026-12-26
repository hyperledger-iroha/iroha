"""Independent controls for ARM64 Prg release and cleanup correspondence."""

import struct

import pytest

import parliament_ballot_worker_drop as audit
from parliament_ballot_measurement import historical_inputs


ENTRY = 0x100017314
DEALLOC = 0x100001200
RESUME = 0x1000a9200


@pytest.fixture
def wrapper():
    # Original accelerated fold wrapper bytes and call-site table, never executed.
    raw = bytes.fromhex(
        "f657bda9f44f01a9fd7b02a9fd830091f40301aaf30300aa280040f9680000b4"
        "e00313aa00013fd6810640f9e10000b4820a40f9e00313aafd7b42a9f44f41a9"
        "f657c3a8aaa7ff17fd7b42a9f44f41a9f657c3a8c0035fd6f50300aa810640f9"
        "810000b4820a40f9e00313aaa0a7ff97e00315aa9e470294")
    words = {ENTRY + 4 * i: w for i, w in enumerate(struct.unpack("<30I", raw))}
    table = audit.eh.parse_lsda(bytes.fromhex("ffff01082008580028500000"), ENTRY, ENTRY + 120)
    edges = [(ENTRY + 4 * i, ENTRY + 4 * (i + 1), "fallthrough")
             for first, last in ((0, 17), (18, 21), (22, 29)) for i in range(first, last)]
    edges.extend((ENTRY + a, ENTRY + b, "branch") for a, b in ((28, 40), (44, 72), (96, 112)))
    edges.append((ENTRY, ENTRY + 88, "conservative_table_seed"))
    graph = {
        "reachable_instructions": list(words), "landing_pad_seeds": [[ENTRY, ENTRY + 88]], "edges": edges,
        "frontiers": [
            {"address": ENTRY + 36, "kind": "indirect_call", "detail": "x8"},
            {"address": ENTRY + 116, "kind": "native_edge", "detail": "__Unwind_Resume"},
        ],
    }
    return words, table, graph


def test_normal_tail_and_exceptional_call_release_the_same_box(wrapper):
    words, table, graph = wrapper
    assert audit.target(ENTRY + 68, words[ENTRY + 68], False) == DEALLOC
    assert audit.target(ENTRY + 108, words[ENTRY + 108], True) == DEALLOC
    assert audit.target(ENTRY + 116, words[ENTRY + 116], True) == RESUME
    checked = audit.checked_wrapper(ENTRY, words, table, graph, DEALLOC, RESUME)
    assert checked["drop_call"] == hex(ENTRY + 36)
    assert checked["normal_instructions"] == 18
    assert checked["instructions_through_drop_call"] == 10
    assert checked["cleanup_instructions_through_resume_call"] == 8
    assert checked["cleanup_entry"] == hex(ENTRY + 88)


@pytest.mark.parametrize("offset", range(0, 120, 4))
def test_altered_body_including_deallocation_and_unwind_targets_refuses(wrapper, offset):
    words, table, graph = wrapper
    words[ENTRY + offset] ^= 1
    with pytest.raises(ValueError):
        audit.checked_wrapper(ENTRY, words, table, graph, DEALLOC, RESUME)


@pytest.mark.parametrize("offset", (68, 108, 116))
def test_unchanged_target_different_link_bit_refuses(wrapper, offset):
    words, table, graph = wrapper
    words[ENTRY + offset] ^= 0x80000000
    with pytest.raises(ValueError, match="transfer kind"):
        audit.checked_wrapper(ENTRY, words, table, graph, DEALLOC, RESUME)


@pytest.mark.parametrize("change", ["truncated", "handler", "reentrant", "extra", "no_seed",
                                    "missing", "resume", "indirect", "alternate", "entry"])
def test_ambiguous_or_incomplete_cleanup_refuses(wrapper, change):
    words, table, graph = wrapper
    if change == "truncated":
        table["rows"][0]["end"] -= 1
    elif change == "handler":
        table["rows"][0]["rust_action"] = "catch"
    elif change == "reentrant":
        table["rows"][1]["landing_pad"] = ENTRY + 88
    elif change == "extra":
        graph["landing_pad_seeds"].append([ENTRY, ENTRY + 108])
    elif change == "no_seed":
        graph["landing_pad_seeds"].clear()
    elif change == "missing":
        graph["reachable_instructions"].remove(ENTRY + 40)
    elif change == "resume":
        graph["frontiers"][1]["detail"] = "_free"
    elif change == "indirect":
        graph["frontiers"][0]["detail"] = "x9"
    elif change == "alternate":
        graph["edges"].append((ENTRY - 4, ENTRY + 36, "branch"))
    else:
        graph["edges"].append((ENTRY + 68, ENTRY + 88, "branch"))
    with pytest.raises(ValueError):
        audit.checked_wrapper(ENTRY, words, table, graph, DEALLOC, RESUME)


@pytest.fixture
def portable(wrapper):
    # Separate fixture addresses for the four calls sharing one wrapper.
    words, table, graph = wrapper
    functions = {ENTRY: {"name": audit.WRAPPER}, DEALLOC: {"name": audit.DEALLOC}}
    tables = {ENTRY: table}
    callers = {}
    for kind, owner, offsets in (("fold", 0x1000, [64]), ("node", 0x2000, [64]),
                                 ("leaf", 0x3000, [64, 72, 16])):
        owner += ENTRY
        functions[owner] = {"name": kind, "end": owner + 256}
        tables[owner] = {"rows": []}
        sites = {}
        callers[kind] = {"caller_instructions_through_fill_call": sites}
        for i, offset in enumerate(offsets):
            site = owner + 4 * i
            sites[hex(site)] = 0
            tables[owner]["rows"].append({"start": site, "end": site + 4, "landing_pad": owner + offset,
                                          "rust_action": "cleanup", "action_offset": 0})
            graph["landing_pad_seeds"].append([owner, owner + offset])
    for addr, body in (
        (0x1040, [0xaa0003f8, 0xf94047e0, 0xf94053e1]),
        (0x2040, [0xaa0003f5, 0xaa1303e0, 0xaa1403e1]),
        (0x3010, [0xaa0003f3, 0x9100c3e0, 0x94000021, 0x1400000e]),
        (0x3040, [0xaa0003f3, 0x14000004, 0xaa0003f3, 0x9100c3e0, 0x94000012, 0xa94107e0]),
        (0x3060, [0xa94107e0]),
    ):
        words.update({ENTRY + addr + 4 * i: word for i, word in enumerate(body)})
    for pos, size in ((0x309c, 128), (0x3098, 144)):
        functions[ENTRY + pos] = {"name": f"<zeroize::Zeroizing<[u8; {size}]> as core::ops::drop::Drop>::drop"}
    for pos in (0x104c, 0x204c, 0x3058, 0x3064):
        words[ENTRY + pos] = 0x94000000 | ((-pos // 4) & 0x3ffffff)
        graph["edges"].append((ENTRY + pos, ENTRY, "call"))
    return callers, graph, words, functions, {RESUME: audit.RESUME}, tables


def test_five_fill_paths_include_three_shared_leaf_cleanups(portable):
    result = audit.check_graph("portable", *portable)
    routes = result["fill_to_cleanup_call"]
    assert len(routes) == 5 and len(set(routes.values())) == 3
    assert result["ordinary_leaf_call"] == hex(ENTRY + 0x3064)
    assert len(result["direct_calls"]) == 4
    assert audit.fill_cleanup("node", 0, "accel", 0, {0: 0xaa0003f3, 4: 0xa94207e0}, {}) == 8


@pytest.mark.parametrize("change", ["missing", "pair", "size", "range", "seed", "label", "normal"])
def test_missing_wrapper_or_wrong_cleanup_handoff_refuses(portable, change):
    _, graph, words, functions, _, tables = portable
    if change == "missing":
        graph["edges"].pop()
    elif change == "pair":
        words[ENTRY + 0x1048] ^= 1
    elif change == "size":
        functions[ENTRY + 0x309c] = functions[ENTRY + 0x3098]
    elif change == "range":
        tables[ENTRY + 0x3000]["rows"][0]["end"] -= 1
    elif change == "seed":
        graph["landing_pad_seeds"].pop()
    elif change == "label":
        functions[ENTRY + 0x4000] = functions[ENTRY]
    else:
        words[ENTRY + 0x3060] ^= 1
    with pytest.raises(ValueError):
        audit.check_graph("portable", *portable)


def test_wrong_dispatch_and_incomplete_capture_do_not_publish(tmp_path, monkeypatch):
    monkeypatch.setattr(audit.replay.dispatch, "inspect", lambda *args: {"binary_sha256": "wrong"})
    with pytest.raises(ValueError, match="dispatch receipt"):
        audit.inspect(tmp_path, "charged", "accel", {}, {}, {})
    out = tmp_path / "report.json"
    args = ["--root", str(tmp_path), "--output", str(out)]
    assert audit.main(args) == 2 and not out.exists()
    (tmp_path / "review").mkdir()
    (tmp_path / "review/worker-routing.json").write_text("{}")
    with pytest.raises(ValueError, match="prior analysis tool changed"):
        audit.report(tmp_path)
    historical_inputs(monkeypatch, tmp_path, audit)
    with pytest.raises(ValueError, match="component receipt"):
        audit.report(tmp_path)
    monkeypatch.setattr(audit, "PRIOR", tmp_path / "review/worker-routing.json")
    assert audit.main(args) == 2 and not out.exists()


def test_normal_release_ceilings_are_one_box_per_successful_constructor():
    name = "candidate/vote"
    provider = {name: {"drop_byte_stores": 18_367_680, "normal_drop_instructions": 73_508_986}}
    constructors = {name: {"box_requests": 19_133, "box_requested_bytes": 18_367_680, "keys": 19_133}}
    assert audit.release_counts(provider, constructors) == {name: {
        "source_boxes_upper": 19_133, "released_payload_bytes_upper": 18_367_680,
        "ordinary_wrapper_instructions_upper": 344_394,
    }}
    for source in (provider, constructors):
        for field in source[name]:
            source[name][field] -= 1
            with pytest.raises(ValueError, match="construction and release"):
                audit.release_counts(provider, constructors)
            source[name][field] += 1
    with pytest.raises(ValueError, match="different provider cases"):
        audit.release_counts(provider, {})


def test_current_capture_must_reproduce_every_report_and_keep_images_distinct(tmp_path, monkeypatch):
    historical_inputs(monkeypatch, tmp_path, audit)
    folder = tmp_path / "review"
    folder.mkdir()
    calls = []

    def dispatch(root, family, mode, records, inputs, prior):
        assert prior is None and root == tmp_path
        assert set(records) == {"routing", "provider", "expansion"}
        calls.append((family, mode))
        return {"binary_sha256": audit.digest((family + "/" + mode).encode())}

    monkeypatch.setattr(audit, "inspect", dispatch)
    for name in ("routing", "provider", "expansion"):
        audit.tls.save_json(folder / f"worker-{name}.json", {"name": name})
        monkeypatch.setattr(audit.replay.CHECKS[name][0], "report", lambda p, n=name: {"name": n})
    out = tmp_path / "fresh.json"
    args = ["--root", str(tmp_path), "--output", str(out), "--recompute"]
    assert audit.main(args) == 0
    result = audit.tls.strict_json(out.read_text())
    assert result["components_recomputed"] and len(set(calls)) == 4
    assert not result["production_qualified"] and not result["complete_workspace_certificate"]
    assert result["retained_reference"]["elapsed"]["misses"] == 4
    monkeypatch.setattr(audit, "inspect", lambda *args: {"binary_sha256": "same"})
    with pytest.raises(ValueError, match="duplicate worker image"):
        audit.report(tmp_path, recompute=True)
    for name in ("routing", "provider", "expansion"):
        path = folder / f"worker-{name}.json"
        raw = path.read_bytes()
        path.write_bytes(raw + b" ")
        with pytest.raises(ValueError, match="recomputed component receipt differs"):
            audit.report(tmp_path, recompute=True)
        path.write_bytes(raw)
