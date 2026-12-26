"""Fail-closed controls for the canonical ARM64 runtime relocation comparison."""

from collections import Counter

import pytest

import parliament_ballot_worker_relocation as audit
from parliament_ballot_measurement import historical_inputs
from parliament_ballot_worker_relocation import reg, replay, thread


@pytest.fixture
def labels():
    functions = (thread.DEALLOC, reg.WAIT, reg.ONCE, reg.REGISTER, reg.GROW, reg.FINISH,
                 replay.GROW_ONE, thread.NEW, thread.UNINIT, thread.READY, thread.LAYOUT)
    addresses = {name: i * 0x1000 for i, name in enumerate(functions, 1)}
    addresses[replay.RUN_DTORS] = addresses[reg.REGISTER] + 0x220
    return addresses


@pytest.fixture
def transfers(labels):
    code = {}
    start = labels[reg.REGISTER]
    words = {start + 0x68: 0x90000000, start + 0x6c: 0x91000000 | (0x220 << 10)}
    native = ("_free", "_malloc", "_realloc", "_posix_memalign", "_dispatch_release",
              "__tlv_atexit", "__Unwind_Resume", "_dispatch_semaphore_create")
    stubs = {0xc000 + 12 * i: name for i, name in enumerate(native)}
    graph = {"frontiers": [], "direct_calls": []}
    for (owner, offset), target in audit.CALLS.items():
        pc = labels[owner] + offset
        if target in labels:
            dst = labels[target]
            graph["direct_calls"].append([pc, dst])
        else:
            dst = 0xc000 + 12 * native.index(target)
            graph["frontiers"].append({"address": pc, "kind": "native_edge", "detail": target})
        op = "b" if target == "_free" else "bl"
        code[pc] = (op, hex(dst))
        words[pc] = (0x14000000 if op == "b" else 0x94000000) | (((dst - pc) // 4) & 0x3ffffff)
    return labels, code, words, stubs, graph


def test_signed_transfers_and_callback(transfers):
    resolved = audit.destinations(*transfers)
    assert Counter(r["kind"] for r in resolved.values()) == {"adrp/add": 1, "b": 2, "bl": 11}
    assert resolved[hex(transfers[0][thread.NEW] + 0x180)]["name"] == "__Unwind_Resume"


@pytest.mark.parametrize("site", audit.CALLS)
def test_matching_disassembly_cannot_redirect_a_branch(transfers, site):
    labels, code, words, _, _ = transfers
    pc = labels[site[0]] + site[1]
    words[pc] += 1
    op, dest = code[pc]
    code[pc] = (op, hex(int(dest, 16) + 4))
    with pytest.raises(ValueError, match="callee"):
        audit.destinations(*transfers)


@pytest.mark.parametrize("case", ["page", "register", "callback", "link", "stub", "frontier", "direct"])
def test_transfer_requires_independent_target_evidence(transfers, case):
    labels, code, words, stubs, graph = transfers
    register = labels[reg.REGISTER]
    if case == "page":
        words[register + 0x68] ^= 1 << 29
    elif case == "register":
        words[register + 0x6c] ^= 1
    elif case == "callback":
        labels[replay.RUN_DTORS] += 4
    elif case == "link":
        pc = labels[thread.UNINIT] + 0x24
        words[pc] ^= 1 << 31
        code[pc] = ("bl", code[pc][1])
    elif case == "stub":
        stubs[int(code[labels[thread.NEW] + 0x180][1], 16)] = "_free"
    elif case == "frontier":
        graph["frontiers"] = [f for f in graph["frontiers"] if f["detail"] != "__Unwind_Resume"]
    else:
        graph["direct_calls"].pop()
    with pytest.raises(ValueError):
        audit.destinations(*transfers)


@pytest.fixture
def windows(labels):
    functions = {pc: {"end": pc + 0x300} for pc in labels.values()}
    new = labels[thread.NEW]
    edges = [[new, new + 0x15c, "seed"], [new + 0x158, new + 0x15c, "continuation"],
             [new + 0x178, labels[thread.UNINIT], "call"]]
    words = {}
    for owner, offset, size in audit.WINDOWS:
        start = labels[owner] + offset
        span = range(start, start + size, 4)
        words.update(dict.fromkeys(span, 0xd503201f))
        edges.extend([pc - 4, pc, "fallthrough"] for pc in span[1:])
    graph = {"edges": edges, "reachable_instructions": list(words), "landing_pad_seeds": [[new, new + 0x15c]]}
    return labels, functions, words, graph


@pytest.mark.parametrize("case", ["reach", "length", "cleanup", "caller", "seed", "alternate", "landing"])
def test_both_images_need_complete_single_entry_windows(windows, case):
    labels, functions, _, graph = windows
    if case == "reach":
        graph["reachable_instructions"].pop()
    elif case == "length":
        functions[labels[thread.NEW]]["end"] = labels[thread.NEW] + 0x180
    elif case == "seed":
        graph["landing_pad_seeds"].clear()
    elif case == "landing":
        graph["landing_pad_seeds"].append([labels[reg.ONCE], labels[reg.ONCE] + 4])
    else:
        target = {"cleanup": labels[thread.NEW] + 0x15c, "caller": labels[thread.UNINIT],
                  "alternate": labels[reg.REGISTER] + 0x10}[case]
        graph["edges"].append([0x100, target, "call"])
    with pytest.raises(ValueError):
        audit.checked_windows(*windows)


@pytest.mark.parametrize("case", ["none", "missing", "extra", "truncated"])
def test_exact_change_inventory_in_both_images(windows, case):
    before, hashes = audit.checked_windows(*windows)
    assert len(before) == 310 and len(hashes) == 9
    after = dict(before)
    for key in (*audit.MOVED, audit.CALLBACK):
        after[key] ^= 0x400
    if case == "none":
        audit.compare(before, after)
        return
    if case == "missing":
        after[audit.CALLBACK] = before[audit.CALLBACK]
    elif case == "extra":
        after[reg.GROW, 0x28] ^= 1
    else:
        del before[reg.ONCE, 0], after[reg.ONCE, 0]
    with pytest.raises(ValueError, match="window differences"):
        audit.compare(before, after)


def test_wrong_image_and_reference_fail_without_output(tmp_path, monkeypatch):
    monkeypatch.setattr(audit.tls, "inspect_worker", lambda *args: {"binary_sha256": "other"})
    with pytest.raises(ValueError, match="identity"):
        audit.inspect(tmp_path, "accel", {"binary_sha256": "expected"}, {}, None)
    (tmp_path / "review").mkdir()
    route = tmp_path / "review/worker-routing.json"
    route.write_bytes(b"{}")
    with pytest.raises(ValueError, match="reference tool changed"):
        audit.report(tmp_path, tmp_path)
    historical_inputs(monkeypatch, tmp_path, audit, runtime=reg)
    with pytest.raises(ValueError, match="reference routing"):
        audit.report(tmp_path, tmp_path)
    monkeypatch.setattr(audit, "PRIOR", route)
    output = tmp_path / "comparison.json"
    assert audit.main(["--reference", str(tmp_path), "--root", str(tmp_path), "--output", str(output)]) == 2
    assert not output.exists()
