"""Control flow, stack use and refusals of the executable model."""

import struct
import subprocess

import pytest

from parliament_ballot_image_double import TEXT, Image
from parliament_ballot_worker_tls_test import image as tls_image
import parliament_ballot_worker_image as model


def at(index):
    return TEXT + 4 * index


def test_blocks_edges_and_calls_of_a_conditional_function():
    image = Image({
        "main": ["sub sp, sp, #0x20", "stp x29, x30, [sp, #0x10]", "cbz x0, {main+5}", "bl {leaf}", "b {main+6}",
                 "bl {_malloc}", "add sp, sp, #0x20", "ret"],
        "leaf": ["ret"],
    })
    main = image.functions[TEXT]
    assert sorted(main.blocks) == [at(0), at(3), at(5), at(6)]
    assert main.edges == {at(0): {at(5), at(3)}, at(3): {at(6)}, at(5): {at(6)}, at(6): set()}
    assert main.calls == [(at(3), image.at["leaf"], "call"), (at(5), 0x100009010, "call")]
    assert main.frame == main.largest_step == 0x20
    assert image.callers() == {image.at["leaf"]: [(TEXT, at(3))]}
    assert image.callees(main) == {image.at["leaf"]}
    assert image.block_of(at(4)) == (main, at(3))
    assert model.repeated(main) == dict.fromkeys(main.blocks, 0)


def test_nested_loops_have_their_own_depth():
    image = Image({"loops": ["mov x0, #1", "mov x1, #1", "nop", "cbnz x1, {loops+2}", "cbnz x0, {loops+1}", "ret"]})
    function = image.functions[TEXT]
    assert model.repeated(function) == {at(0): 0, at(1): 1, at(2): 2, at(4): 1, at(5): 0}


def test_a_loop_entered_by_a_landing_pad_is_still_a_loop():
    image = Image({"pads": ["bl {pads}", "ret", "nop", "cbnz x0, {pads+2}", "ret"]}, pads={"pads": [3]})
    function = image.functions[TEXT]
    assert model.repeated(function)[at(3)] == 1
    assert model.reachable(function, function.pads) == {at(3), at(2), at(4)}


def test_jump_table_reads_targets_up_to_the_first_foreign_one():
    # Entries are word offsets from the ADR base. The last one leaves the function.
    body = ["adrp x9, 0x10000a000", "add x9, x9, #0x0", "adr x10, {match+6}", "ldrb w11, [x9, x8]",
            "add x10, x10, x11, lsl #2", "br x10", "ret", "ret", "ret"]
    image = Image({"match": body}, data=bytes([0, 2, 1, 99, 0]))
    function = image.functions[TEXT]
    assert function.edges[at(0)] == {at(6), at(7), at(8)} and not function.indirect
    unknown = [*body[:3], "nop", *body[4:]]
    with pytest.raises(ValueError, match="unknown computed branch"):
        Image({"match": unknown}, data=bytes(5))
    with pytest.raises(ValueError, match="unknown jump table"):
        Image({"match": body}, data=bytes([99]))


def test_indirect_tail_call_is_kept_as_an_indirect_edge():
    image = Image({"forward": ["br x3"], "through": ["blr x8", "ret"]}, pointers=("through",))
    assert image.functions[TEXT].indirect == [TEXT]
    assert image.functions[at(1)].indirect == [at(1)]
    assert image.taken == {at(1)}


@pytest.mark.parametrize("instruction,message", [
    ("sub sp, sp, x9", "variable stack frame"), ("mov sp, x9", "unsupported stack write"),
    ("and sp, x9, #0xfffffffffffffff0", "unsupported stack write"),
    ("str x0, [sp, x1]!", "unsupported stack update"), ("retaa", "unsupported branch"),
    ("braa x1, x2", "unsupported branch"),
])
def test_unsupported_stack_and_branch_forms_are_refused(instruction, message):
    with pytest.raises(ValueError, match=message):
        Image({"odd": [instruction, "ret"]})


def test_every_stack_decrement_counts_and_frame_pointer_restore_is_allowed():
    image = Image({"large": ["stp x29, x30, [sp, #-0x20]!", "sub sp, sp, #0x2, lsl #12", "mov sp, x29",
                             "ldp x29, x30, [sp], #0x20", "ret"]})
    function = image.functions[TEXT]
    assert function.frame == 0x2020 and function.largest_step == 0x2000


def test_calls_must_stay_inside_the_analyzed_code():
    with pytest.raises(ValueError, match="call outside the text"):
        Image({"lost": ["bl 0x100008000", "ret"]})


def test_materialized_addresses_and_function_lookup():
    image = Image({
        "one": ["adrp x0, {target:page}", "add x0, x0, {target:low}", "ret"], "two": ["adr x1, {target}", "ret"],
        "target": ["ret"],
    })
    found = image.materialized(image.at["target"])
    assert [(function.name, address) for function, address in found] == [("one", at(1)), ("two", at(3))]
    assert image.taken == {image.at["target"]}
    with pytest.raises(ValueError, match="outside the text"):
        image.function_at(TEXT - 4)


def test_page_addresses_survive_joins_and_backward_edges():
    image = Image({"one": ["adrp x0, {target:page}", "cbz x1, {one+3}", "adrp x0, 0x100008000",
                           "add x0, x0, {target:low}", "ret"],
                   "two": ["b {two+3}", "add x0, x0, {target:low}", "ret",
                           "adrp x0, {target:page}", "b {two+1}"],
                   "overwritten": ["adrp x0, {target:page}", "adrp x0, 0x100008000",
                                   "add x0, x0, {target:low}", "ret"], "target": ["ret"]})
    target = image.at["target"]
    assert target in image.taken and target not in image.objects
    assert [(f.name, site) for f, site in image.materialized(target)] == [("one", at(3)), ("two", at(6))]
    assert 0x100008000 + (target & 0xfff) in image.references


def test_components_are_returned_callees_first():
    graph = {1: {2}, 2: {3, 1}, 3: {4}, 4: set(), 5: {5}}
    assert [sorted(group) for group in model.components(graph)] == [[4], [3], [1, 2], [5]]


def test_operand_splitting_and_fixups():
    assert model.split("x0, [sp, #0x10], lsl #2") == ["x0", "[sp, #0x10]", "lsl #2"]
    assert model.split("") == [] and model.split("{v0.16b, v1.16b}, x1") == ["{v0.16b, v1.16b}", "x1"]
    assert model.number("#0x20") == 32
    text = """worker [arm64]:
    -imports:
        _malloc (from libSystem.B.dylib)
        _free (from libSystem.B.dylib) [weak-import]
    -fixups:
        segment      section          address                 type   target
        __DATA_CONST __const          0x100010000              rebase 0x100004000
        __DATA_CONST __got            0x100010008              bind   libSystem.B.dylib/_malloc
        __DATA_CONST __got            0x100010010              weak-bind  libSystem.B.dylib/_free [weak-import]
"""
    sections = {("__DATA_CONST", "__const"): dict(address=0x100010000, size=8, zerofill=False),
                ("__DATA_CONST", "__got"): dict(address=0x100010008, size=16, zerofill=False)}
    assert model.Image._fixups(text, sections) == ({0x100004000}, {"_malloc", "_free"}, set())
    with pytest.raises(ValueError, match="no relocations"):
        model.Image._fixups("", sections)
    for invalid in (text.replace("0x100010008", "0x100010018"), text.replace("weak-bind", "unknown-bind"),
                    text.replace("-fixups:", "_open (from libSystem)\n-fixups:"),
                    text.replace("_malloc (from", "_other (from"), text.replace("libSystem", "other"),
                    text.replace("0x100010010", "0x100010008"), text.replace("rebase", "rebased"),
                    text.replace("__const", "__missing"), text + "ignored trailing record\n"):
        with pytest.raises(ValueError):
            model.Image._fixups(invalid, sections)


def test_each_thread_descriptor_requires_its_own_bootstrap_and_template_offset():
    data = tls_image("canonical_resource_probe")
    sections = model.eh.parse_macho(data)["sections"]
    sections["__DATA", "__la_symbol_ptr"] = dict(address=0x100001030, size=8, flags=7, zerofill=False)
    text = """worker [arm64]:
    -imports:
        __tlv_bootstrap (from libSystem)
        _free (from libSystem)
    -fixups:
        segment section address type target
        __DATA __thread_vars 0x100001000 bind libSystem/__tlv_bootstrap
        __DATA __la_symbol_ptr 0x100001030 rebase 0x100000400
        __DATA __la_symbol_ptr 0x100001030 lazy-bind libSystem/_free
"""
    _, _, bindings = model.Image._fixups(text, sections)
    assert bindings == {0x100001000}
    value = model.thread_storage(data, sections, bindings)
    assert value["template_bytes"] == 24 and value["template_offsets"] == [0]
    assert value["descriptor_bytes_separate"] == 24 and value["descriptor_count"] == 1
    assert value["initialized_sha256"] == model.digest(b"\x01" + bytes(7))
    for invalid in (text.replace(" bind ", " weak-bind "), text.replace("lazy-bind", "bind"),
                    text.replace("__thread_vars", "__thread_data"),
                    text.replace("__DATA __la_symbol_ptr 0x100001030 rebase 0x100000400", "")):
        with pytest.raises(ValueError):
            model.Image._fixups(invalid, sections)
    for bad in (set(), {0x100001008}, bindings | {0x100001010}):
        with pytest.raises(ValueError):
            model.thread_storage(data, sections, bad)
    for i in range(3):
        damaged = bytearray(data)
        struct.pack_into("<Q", damaged, 0x1000 + 8 * i, 24)
        with pytest.raises(ValueError, match="descriptor"):
            model.thread_storage(damaged, sections, bindings)
    for kind, edit in (("__thread_bss", dict(address=0x100001018)), ("__thread_bss", dict(offset=16)),
                       ("__thread_data", dict(flags=0x15)), ("__thread_vars", dict(size=16))):
        key = "__DATA", kind
        with pytest.raises(ValueError):
            model.thread_storage(data, {**sections, key: {**sections[key], **edit}}, bindings)


def test_constant_ranges_are_recognized_by_words_that_are_no_code():
    image = Image({"code": ["ret"], "table": ["udf #0", "ret"]})
    assert not image._is_constant(at(1), at(3))
    image.code[at(1)] = ("<unknown>", "")
    assert image._is_constant(at(1), at(3))
    image.code[at(1)] = ("b", "0x1")
    assert image._is_constant(at(1), at(3))


def test_command_line_refuses_a_file_that_is_no_executable(tmp_path):
    other = tmp_path / "text"
    other.write_text("not a program")
    with pytest.raises((ValueError, OSError, subprocess.CalledProcessError)):
        model.main([str(other)])
