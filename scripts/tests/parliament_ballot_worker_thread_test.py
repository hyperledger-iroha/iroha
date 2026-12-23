"""Inert ARM64 windows from the two 537c captures and synthetic graph controls."""

import json
import struct

import pytest

import parliament_ballot_worker_thread as audit


# Little-endian image bytes, never executed. Both modes share relative
# displacements apart from the initialized drop's BL to Rust dealloc.
NEW = (
    "ff4301d1f85f01a9f65702a9f44f03a9fd7b04a9fd030191f50300aa280040f9"
    "1f0500b1c0000054e00301aaec340094f30300aaf40301aa02000014130080d2"
    "0001805201058052bd6a0094f70300aaf60301aa210100b4ff0216ebe29a51fa"
    "22010054e00316aa709c0094f80300aa400200b52a000014f80317aaf70100b5"
    "270000140800b052ff0208eb88040054ff0700f908018052ff2200f1e182889a"
    "e0230091e20316aa819c009480030035f80740f9580300b428008052000d084e"
    "0003803df80700f913d301a9150b00f9000080d2349c0094400100b4001700f9"
    "1fc30039e00318aafd7b44a9f44f43a9f65742a9f85f41a9ff430191c0035fd6"
)
CLEANUP = "08008092080368f81f0500f1c1000054bf3903d5f30300aae0230091ac1a0094e00313aad69b0094"
LAYOUT = ("e80300aa090180521f2000f10080899a093d0091e80308cb2801088a0801018b"
          "0900f0d2290100cb1f0109ebc80000540800088b080500d1e90300cb0101098ac0035fd6")
UNINIT = "000040f91f0400b1000100540820009109008092080169f81f0500f161000054bf3903d568810014c0035fd6"
READY = ("f44fbea9fd7b01a9fd430091130040f9600e40f9c00000b4611240f91f000039"
         "610000b422008052bbe0fd97601640f9e98000947f0600b16001005468220091"
         "09008092080169f81f0500f1c1000054bf3903d5e00313aafd7b41a9f44fc2a8"
         "f2800014fd7b41a9f44fc2a8c0035fd6")


def capture(portable=False):
    """Construct only the local graph facts used by the library."""
    delta = 0x1700 if portable else 0
    new, layout, uninit, ready = (a + delta for a in (0x82128, 0x9cc64, 0x88d50, 0x88eec))
    functions = {pc: {"name": name, "end": pc + size} for pc, name, size in (
        (new, audit.NEW, 0x1b4), (layout, audit.LAYOUT, 0x64), (uninit, audit.UNINIT, 0x2c),
        (ready, audit.READY, 0x88), (0x1200, audit.DEALLOC, 0x180))}
    words, code = {}, {}
    edges = [[new, new + 0x15c, "conservative_table_seed"]]
    for start, data in ((new, NEW), (new + 0x15c, CLEANUP), (layout, LAYOUT), (uninit, UNINIT),
                        (ready, READY.replace("bbe0fd97", "fbdafd97") if portable else READY)):
        for i, (word,) in enumerate(struct.iter_unpack("<I", bytes.fromhex(data))):
            pc = start + 4 * i
            words[pc] = word
            if i:
                edges.append([pc - 4, pc, "local"])
    calls = [[new + 0x48, layout], [new + 0x178, uninit], [ready + 0x28, 0x1200]]
    for pc, target in calls:
        code[pc] = "bl", hex(target)
        edges.append([pc, target, "call"])
    stubs, frontiers = {}, []
    for pc, owner, target, name in (
        (new + 0x68, new, 0xa9350, "_malloc"), (new + 0xa8, new, 0xa93d4, "_posix_memalign"),
        (new + 0xd4, new, 0xa92cc, "_dispatch_semaphore_create"),
        (ready + 0x30, ready, 0xa92c0, "_dispatch_release"),
        (uninit + 0x24, uninit, 0xa9314, "_free"), (ready + 0x60, ready, 0xa9314, "_free"),
    ):
        stubs[target + delta] = name
        code[pc] = "b" if name == "_free" else "bl", hex(target + delta)
        frontiers.append({"address": pc, "detail": name, "kind": "native_edge",
                          "owner_name": functions[owner]["name"]})
    return code, functions, stubs, words, {
        "reachable_instructions": sorted(words), "edges": edges, "landing_pad_seeds": [[new, new + 0x15c]],
        "direct_calls": calls, "frontiers": frontiers,
    }


@pytest.mark.parametrize("portable", [False, True])
def test_per_entry_scope_and_weak_count_guard(portable):
    report = json.loads(json.dumps(audit.inspect(*capture(portable))))
    assert report["per_constructor_reaching_arc_allocation"] == {
        "header_bytes": 16, "payload_bytes": 40, "alignment": 8,
        "malloc_calls": 1, "malloc_requested_bytes": 56, "posix_memalign_calls": 0,
    }
    assert report["uninitialized_free_site"] == ("0x8a474" if portable else "0x88d74")
    assert report["initialized_free_site"] == ("0x8a64c" if portable else "0x88f4c")
    assert report["per_slow_drop_entry"] == {
        "required_previous_weak_count": 1, "max_arc_free_calls": 1, "excluded_pointer": "0xffffffffffffffff"}
    assert len(report["windows_sha256"]) == 5 and report["assumptions"] and report["excluded"]
    for key in ("production_qualified", "independent_review", "complete_native_cost_certificate",
                "complete_workspace_certificate"):
        assert report[key] is False


@pytest.mark.parametrize("pc", [0x82168, 0x8216c, 0x82184, 0x82188, 0x82190, 0x82288,
                                0x9cc80, 0x88d54, 0x88d64, 0x88d70, 0x88f38, 0x88f40, 0x88f4c])
def test_changed_instruction_refuses(pc):
    args = capture()
    args[3][pc] ^= 32
    with pytest.raises(ValueError, match="window changed"):
        audit.inspect(*args)
    if pc in (0x82168, 0x8216c):
        with pytest.raises(ValueError, match="payload layout"):
            audit.arc_layout(args[3], 0x82128)


@pytest.mark.parametrize("change", ["owner", "size", "bypass", "landing", "cleanup", "caller", "callee",
                                    "stub", "target", "missing", "inventory"])
def test_missing_or_altered_graph_fact_refuses(change):
    args = capture()
    code, functions, stubs, _, graph = args
    if change == "owner":
        functions[3] = functions[0x88d50]
    elif change == "size":
        functions[0x88eec]["end"] = 0x88f40
    elif change == "bypass":
        graph["edges"].append([0x1200, 0x88f40, "branch_or_tail"])
    elif change == "landing":
        graph["landing_pad_seeds"].append([0x82128, 0x82190])
    elif change == "cleanup":
        graph["landing_pad_seeds"].clear()
    elif change == "caller":
        graph["edges"].append([0x1200, 0x88d50, "call"])
    elif change == "callee":
        graph["direct_calls"].pop()
    elif change == "stub":
        stubs[0xa9350] = "_realloc"
    elif change == "target":
        code[0x88d74] = "b", "0xa9350"
    elif change == "missing":
        graph["reachable_instructions"].remove(0x88f4c)
    else:
        graph["frontiers"].pop()
    with pytest.raises(ValueError):
        audit.inspect(*args)
