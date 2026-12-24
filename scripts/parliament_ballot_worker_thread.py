"""Check the System thread Arc paths in the two retained 537c canonical images.

The caller binds the ARM64 capture to the worker, validates branch encodings
and supplies the verifier graph with all landing pads. Results are local to
individual entries. Neither execution counts nor a total memory bound follow.
"""

from __future__ import annotations

from collections import defaultdict
import struct

from parliament_ballot_exception_coverage import digest, direct_target, require


NEW = "<std::thread::thread::Thread>::new"
LAYOUT = "alloc::sync::arcinner_layout_for_value_layout"
INNER = "std::thread::thread::Inner"
UNINIT = f"<alloc::sync::Arc<core::mem::maybe_uninit::MaybeUninit<{INNER}>, std::alloc::System>>::drop_slow"
READY = f"<alloc::sync::Arc<{INNER}, std::alloc::System>>::drop_slow"
DEALLOC = "__rustc::__rust_dealloc"

# Reviewed through each ordinary return, plus the separate strong-count
# cleanup in Thread::new. The BL to Rust dealloc has a different displacement
# in the two images. Resolve the destination independently in both.
WINDOWS = (
    (NEW, 0, 0x100, {"9647e5cb04055c38ae8881b5898b4febe4ef27d02e7ec90f0997bceafea4a3b9"}),
    (NEW, 0x15c, 0x28, {"ead3e7ddafe32f4f04cb04136c1a0917059bee9b8389d9fedf07e9576e1bd70d"}),
    (LAYOUT, 0, 0x44, {"a9ada89af7305c7cf40e71416d1836c5220b496a449857d225fbd8a28ef53aad"}),
    (UNINIT, 0, 0x2c, {"b29a1dad829a74edf47a49faa65fb695018c87d11d5742be0a39d071b46bd051"}),
    (READY, 0, 0x70, {"dd64570bbaf28e1255d916528cf7380ec399361246537455b276d87db39b1d4d",
                      "06c11eba69a9ea72e22ba425c1428342ed5c6899f682a23ecb1014c84d8a9e36"}),
)


def check_windows(labels: dict, functions: dict, words: dict, graph: dict) -> dict:
    """Refuse unchecked bytes, alternate entries and a missing cleanup seed."""
    reached = set(graph["reachable_instructions"])
    landing = {target for _, target in graph["landing_pad_seeds"]}
    pred = defaultdict(set)
    for source, target, _ in graph["edges"]:
        pred[target].add(source)
    require(pred[labels[UNINIT]] == {labels[NEW] + 0x178}
            and [labels[NEW], labels[NEW] + 0x15c] in graph["landing_pad_seeds"],
            "thread cleanup caller or landing pad changed")
    hashes = {}
    for name, offset, size, expected in WINDOWS:
        start = labels[name] + offset
        extent = range(start, start + size, 4)
        require(start + size <= functions[labels[name]]["end"] and reached.issuperset(extent),
                "incomplete thread instruction window")
        require((offset != 0 or start not in landing)
                and all(pc not in landing and pred[pc] and all(p in extent for p in pred[pc])
                        for pc in extent[1:]), "alternate thread window entry")
        sha = digest(b"".join(struct.pack("<I", words[pc]) for pc in extent))
        require(sha in expected, "thread instruction window changed")
        hashes[hex(start)] = sha
    return hashes


def arc_layout(words: dict, entry: int) -> dict:
    """Evaluate the checked layout helper and allocator branch for this payload."""
    # MOVZ W0,#8 and MOVZ W1,#40. The helper aligns the 16-byte
    # strong/weak header for the payload and pads the whole allocation.
    align, payload = ((words[entry + i] >> 5) & 0xffff for i in (0x40, 0x44))
    require((align, payload) == (8, 40), "thread payload layout changed")
    alignment = max(8, align)
    prefix = (align + 15) & -align
    size = (prefix + payload + alignment - 1) & -alignment
    # CBZ at +0x54 takes the empty layout. CMP align,size then CCMP
    # align,#17,#2,LS and B.HS select posix_memalign if align exceeds
    # size or is at least 17. The other arm passes size in X0 to malloc.
    require(size > 0 and alignment <= size and alignment < 17, "unexpected thread allocation arm")
    return {"payload_bytes": payload, "header_bytes": prefix, "alignment": alignment,
            "malloc_calls": 1, "malloc_requested_bytes": size, "posix_memalign_calls": 0}


def inspect(code: dict, functions: dict, stubs: dict, words: dict, graph: dict) -> dict:
    """Join the two verifier System frees to their exact drop and constructor bodies."""
    labels = {}
    for name in (NEW, LAYOUT, UNINIT, READY, DEALLOC):
        entries = [pc for pc, f in functions.items() if f["name"] == name]
        require(len(entries) == 1, "missing or ambiguous thread function")
        labels[name] = entries[0]
    hashes = check_windows(labels, functions, words, graph)
    new, uninit, ready = labels[NEW], labels[UNINIT], labels[READY]
    frees = {uninit + 0x24, ready + 0x60}
    native = {s["address"]: s["detail"] for s in graph["frontiers"] if s["kind"] == "native_edge"}
    require({s["address"] for s in graph["frontiers"] if s["kind"] == "native_edge"
             and s["detail"] == "_free" and s["owner_name"] in {UNINIT, READY}} == frees,
            "thread free inventory changed")
    calls = {new + 0x48: LAYOUT, new + 0x68: "_malloc", new + 0xa8: "_posix_memalign",
             new + 0xd4: "_dispatch_semaphore_create", new + 0x178: UNINIT,
             ready + 0x28: DEALLOC, ready + 0x30: "_dispatch_release",
             uninit + 0x24: "_free", ready + 0x60: "_free"}
    for pc, name in calls.items():
        op, args = code[pc]
        target = pc + 4 * ((words[pc] & 0x1ffffff) - (words[pc] & 0x2000000))
        require(op == ("b" if pc in frees else "bl") and direct_target(args) == target,
                "thread branch and image differ")
        if name in labels:
            require(target == labels[name] and [pc, target] in graph["direct_calls"], "wrong thread callee")
        else:
            require(native.get(pc) == stubs.get(target) == name, "wrong native thread target")
    # Both slow drops load the Arc pointer from [X0]. CMN excludes -1.
    # LDADDL(-1, [pointer+8]) returns the previous weak count. Only one
    # continues through DMB ISHLD to the native tail, with the Arc in X0.
    return {
        "thread_new": hex(new), "arc_layout_helper": hex(labels[LAYOUT]), "windows_sha256": hashes,
        "malloc_site": hex(new + 0x68), "per_constructor_reaching_arc_allocation": arc_layout(words, new),
        "uninitialized_free_site": hex(uninit + 0x24), "initialized_free_site": hex(ready + 0x60),
        "per_slow_drop_entry": {"max_arc_free_calls": 1, "excluded_pointer": "0xffffffffffffffff",
                                "required_previous_weak_count": 1},
        "assumptions": ["Ordinary execution of the checked ARM64 windows with valid Arc state and ABI, "
                        "stable memory and no unmodeled entries or reentry."],
        "excluded": ["Actual control flow, unwind state, invocation counts and pointer provenance",
                     "Thread names, semaphore and allocator costs, other native calls and stack usage"],
        "complete_native_cost_certificate": False, "complete_workspace_certificate": False,
        "independent_review": False, "production_qualified": False,
    }
