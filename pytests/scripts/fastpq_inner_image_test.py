"""Check the complete q77 bodies, including the code after each first RET.

Supply FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE to replay the compiled images.
The transfer audit reads arm64 words directly, without a disassembler.
"""

from collections import Counter
from dataclasses import replace
import importlib
import os
from pathlib import Path
import struct

import pytest


# Words, RET index, calls, calls after RET, calls through stubs, B, TBNZ, B.cond, BRK.
AUDIT = {
    "closure": (128, 124, 18, 2, 9, 8, 2, 0, 0),
    "decoded": (69, 65, 11, 2, 4, 6, 1, 0, 0),
    "bound": (1353, 1126, 159, 28, 56, 171, 18, 9, 1),
}


@pytest.fixture(scope="module")
def inner():
    with pytest.MonkeyPatch.context() as patch:
        patch.syspath_prepend(str(Path(__file__).resolve().parents[2] / "scripts/formal"))
        yield importlib.import_module("fastpq_inner_image")


@pytest.fixture(scope="module")
def images(inner):
    obj = os.getenv("FASTPQ_TEST_RLIB")
    bundle = os.getenv("FASTPQ_TEST_BUNDLE")
    if not obj or not bundle:
        pytest.skip("set FASTPQ_TEST_RLIB and FASTPQ_TEST_BUNDLE")
    return inner.native.object_bytes(Path(obj).resolve()), Path(bundle).read_bytes()


def signed(raw, width):
    modulus = 1 << width
    encoded = raw % modulus
    return encoded if encoded < modulus // 2 else encoded - modulus


def transfer(word):
    """Identify the A64 transfer family independently of the projection."""
    high = word >> 24
    if high in range(0x14, 0x18):
        return "b", signed(word, 26)
    if high in range(0x94, 0x98):
        return "bl", signed(word, 26)
    if high in (0x36, 0x37, 0xB6, 0xB7):
        # The captured tests are all TBNZ W8, #0, target.
        assert word & 0xFFF8001F == 0x37000008
        return "tbnz", signed(word >> 5, 14)
    if high == 0x54:
        assert word & 31 in (0, 1, 3)
        return "cond", signed(word >> 5, 19)
    if word == 0xD65F03C0:
        return "ret", None
    if word == 0xD4200020:
        return "brk", None
    if high in (0x34, 0x35, 0xB4, 0xB5) or high in range(0xD4, 0xD8):
        # Reject unreviewed CBZ/CBNZ, register branches, exceptions and system words.
        raise ValueError(f"unreviewed control instruction {word:#x}")
    return "data", None


@pytest.mark.parametrize("word", [0x34000008, 0xB5000008, 0xD61F0200, 0xD63F0200, 0xD4000001])
def test_unrecognized_transfers_are_not_data(inner, word):
    with pytest.raises(ValueError):
        transfer(word)
    with pytest.raises(ValueError):
        inner.projection(100, word)


def test_reject_unknown_branch_conditions(inner):
    for selector in set(range(32)) - {0, 1, 3}:
        with pytest.raises(ValueError, match="unexpected branch condition"):
            inner.projection(15, 0x54000000 | selector)


def test_jump_sign_and_pc(inner):
    for delta in (-(1 << 25), -1, 0, 1, (1 << 25) - 1):
        word = 0x14000000 | (delta & 0x3FFFFFF)
        pc = 1 << 25
        assert transfer(word) == ("b", delta)
        assert inner.projection(pc, word) == f".jump {pc + delta}"


@pytest.mark.parametrize(
    "base,width,name",
    [(0x37000008, 14, "tag16"), (0x54000000, 19, "query"),
     (0x54000001, 19, "fill"), (0x54000003, 19, "carry")],
)
def test_signed_conditional_immediates(inner, base, width, name):
    pc = 1 << (width - 1)
    for delta in (-pc, -1, 0, 1, pc - 1):
        word = base | ((delta % (2 ** width)) << 5)
        assert transfer(word)[1] == delta
        assert inner.displacement(word >> 5, width) == delta
        assert inner.projection(pc, word) == f".{name} {pc + delta}"


@pytest.mark.parametrize("word", [0x37000009, 0x37080008, 0xB7000008, 0x36000008])
def test_only_tbnz_on_low_bit_of_w8_is_projected(inner, word):
    with pytest.raises(ValueError):
        inner.projection(100, word)


def test_page_fields_keep_opcodes_and_registers(inner):
    adrp, add = 0x90000001, 0x91000021
    for rd in (0x9000FFC1, 0xB000FFC1, 0xD000FFC1, 0xF000FFC1):
        assert inner.page_only(adrp, rd)
        assert not inner.page_only(adrp, rd ^ 1)
    assert inner.page_only(add, 0x913FFC21)
    for changed in (add ^ 1, add ^ 32, add ^ (1 << 22), 0x14000001):
        assert not inner.page_only(add, changed)
    assert not inner.page_only(adrp, 0x14000001)


def test_body_capture(inner, images):
    assert inner.render(*images) == inner.TARGET.read_text(encoding="utf-8")
    rows = list(inner.rows(*images))
    assert [row[0] for row in rows] == list(AUDIT)
    assert sum(len(row[3]) for row in rows) * 2 == 3100
    assert sum(row[-1] for row in rows) * 2 == 376
    assert len({label for row in rows for label in row[1]}) == 6


def check_local(words, i, op, delta, mark):
    if op in ("ret", "brk"):
        assert mark == {"ret": ".ret", "brk": ".trap"}[op]
        return
    dest = i + delta
    assert 0 <= dest < len(words)
    if op == "b":
        tag = "jump"
    elif op == "cond":
        tag = {0: "query", 1: "fill", 3: "carry"}[words[i] & 15]
    else:
        assert op == "tbnz"
        tag = {
            0x9A9F1508: "niche",
            0xB9430FE8: "different",
            0x9A9F07E8: "present" if words[i - 2] == 0xF1000108 else "tag16",
        }[words[i - 1]]
    assert mark == f".{tag} {dest}"


def test_all_control_transfers_and_targets(inner, images):
    code, syms, calls = inner.native.text_section(images[0])
    linked = inner.link.linked(images[1])
    for owner, labels, bases, records, marks, count in inner.rows(*images):
        n, ret, bl, late, stubs, jumps, tests, flags, traps = AUDIT[owner]
        assert len(records) == n and count == bl
        table = {int(m[1:].split(",")[0]): m.split(",")[1][:-1] for m in marks}
        assert len(table) == len(marks)
        for k, label in enumerate(labels):
            start, base = syms[label], linked.local[label]
            assert base == bases[k]
            assert min(x for x in syms.values() if x > start) == start + n * 4
            before = struct.unpack_from(f"<{n}I", code, start)
            after = struct.unpack_from(f"<{n}I", linked.text, base - linked.base)
            assert before.index(0xD65F03C0) == ret
            counts = Counter()
            for i, (old, new, record) in enumerate(zip(before, after, records)):
                op, displacement = transfer(old)
                linked_op, distance = transfer(new)
                assert linked_op == op
                counts[op] += 1
                assert (start + 4 * i in calls) == (op == "bl") == record.startswith(".call ")
                if op == "data":
                    assert record.startswith(".same " if old == new else ".page ")
                elif op == "bl":
                    assert old == 0x94000000
                    name = calls[start + i * 4]
                    assert (name in linked.local) != (name in linked.stubs)
                    dest = linked.stubs[name] if name in linked.stubs else linked.local[name]
                    assert base + 4 * (i + distance) == dest
                    assert int(record.split()[1 + k], 16) == new
                    assert int(record.split()[3 + k]) == dest
                    assert (i in table) == (not record.endswith("(.silent)"))
                    counts["stub"] += name in linked.stubs
                    counts["late"] += i > ret
                else:
                    assert old == new
                    check_local(before, i, op, displacement, table[i])
            expected = Counter(
                data=n - bl - jumps - tests - flags - traps - 1,
                ret=1, bl=bl, late=late, stub=stubs, b=jumps, tbnz=tests, cond=flags, brk=traps,
            )
            assert counts == +expected


@pytest.fixture(scope="module")
def parsed(inner, images):
    return inner.native.text_section(images[0]), inner.link.linked(images[1])


@pytest.fixture
def mutable(inner, parsed, monkeypatch):
    """Mutate private copies after parsing so all cases use the same symbol inventory."""
    (text, symbols, calls), linked = parsed
    text, calls = bytearray(text), dict(calls)
    linked = replace(linked, text=bytearray(linked.text), stubs=dict(linked.stubs))
    monkeypatch.setattr(inner.native, "text_section", lambda _: (text, symbols, calls))
    monkeypatch.setattr(inner.link, "linked", lambda _: linked)
    return text, symbols, calls, linked


def test_outside_selected_ranges_is_ignored(inner, images, mutable):
    text, syms, _, linked = mutable
    for owner in AUDIT:
        for kind in inner.KINDS:
            label = inner.body(syms, owner, kind)
            assert syms[label] > 0 and linked.local[label] > linked.base
    text[0] ^= 1
    linked.text[0] ^= 1
    assert inner.render(*images) == inner.TARGET.read_text(encoding="utf-8")


def test_page_relocation_cannot_insert_control_flow(inner, images, mutable):
    _, syms, _, linked = mutable
    for kind in inner.KINDS:
        label = inner.body(syms, "closure", kind)
        for i in (49, 50):
            at = linked.local[label] - linked.base + 4 * i
            original = linked.text[at:at + 4]
            struct.pack_into("<I", linked.text, at, 0x14000001)
            with pytest.raises(ValueError, match="unexpected patched instruction"):
                list(inner.rows(*images))
            linked.text[at:at + 4] = original


def test_external_name_must_resolve_uniquely(inner, images, mutable):
    _, _, _, linked = mutable
    # A different valid stub must still be refused, even with the same BL opcode.
    linked.stubs["_memcpy"] = linked.stubs["__Unwind_Resume"]
    with pytest.raises(ValueError, match="bad linked call"):
        list(inner.rows(*images))
    del linked.stubs["_memcpy"]
    with pytest.raises(ValueError, match="missing target"):
        list(inner.rows(*images))


def test_crossed_inner_relation_or_missing_relocation(inner, images, mutable):
    _, syms, calls, _ = mutable
    left, right = (inner.body(syms, "closure", kind) for kind in inner.KINDS)
    pos = syms[left] + 4 * 108
    calls[pos] = calls[syms[right] + 4 * 108]
    with pytest.raises(ValueError, match="wrong relation|wrong inner function"):
        list(inner.rows(*images))
    del calls[pos]
    with pytest.raises(ValueError, match="missing branch relocation"):
        list(inner.rows(*images))


def test_mutated_targets_including_cleanup_paths(inner, images, mutable):
    text, syms, _, linked = mutable
    for owner, (n, ret, *_) in AUDIT.items():
        for kind in inner.KINDS:
            label = inner.body(syms, owner, kind)
            start = linked.local[label] - linked.base
            words = struct.unpack_from(f"<{n}I", text, syms[label])
            classes = [transfer(w)[0] for w in words]
            targets = [classes.index("b"), classes.index("tbnz"), classes.index("bl")]
            if "cond" in classes:
                targets.append(classes.index("cond"))
            # Select the final call beyond the first return, not only the hot path.
            cleanup = max(i for i in range(ret + 1, n) if classes[i] == "bl")
            for i in [*targets, cleanup]:
                loc = start + 4 * i
                bit = 32 if classes[i] in ("tbnz", "cond") else 1
                linked.text[loc] ^= bit
                with pytest.raises(ValueError, match="bad linked call|unexpected patched instruction"):
                    list(inner.rows(*images))
                linked.text[loc] ^= bit
            text[syms[label] + 4 * cleanup] ^= 1
            with pytest.raises(ValueError, match="object bodies differ"):
                list(inner.rows(*images))
            text[syms[label] + 4 * cleanup] ^= 1


def test_consistent_local_retargeting_changes_capture(inner, images, mutable):
    # Even if both object copies and both linked copies agree, changing a branch
    # after the first RET must change the checked Lean table.
    text, syms, _, linked = mutable
    i = AUDIT["bound"][1] + 1
    for kind in inner.KINDS:
        label = inner.body(syms, "bound", kind)
        for data, pos in ((text, syms[label]), (linked.text, linked.local[label] - linked.base)):
            at = pos + 4 * i
            assert transfer(struct.unpack_from("<I", data, at)[0]) == ("b", 1)
            data[at] ^= 2
    result = inner.render(*images)
    assert f"({i},.jump {i + 3})" in result
    assert result != inner.TARGET.read_text(encoding="utf-8")


@pytest.mark.parametrize("index", [15, 1053])
@pytest.mark.parametrize("linked", [False, True])
def test_report_accessors(inner, mutable, index, linked):
    """A valid caller is insufficient when the out-of-line accessors change."""
    text, symbols, calls, image = mutable
    start = symbols[inner.body(symbols, "bound", inner.KINDS[0])]
    name = calls[start + 4 * index]
    if linked:
        image.text[image.local[name] - image.base] ^= 1
    else:
        text[symbols[name]] ^= 1
    with pytest.raises(ValueError, match="unexpected accessor body"):
        inner.check_helpers(text, symbols, calls, image, start)


@pytest.mark.parametrize("index", [1017, 1029, 1039, 1049, 1058, 1095, 1101])
def test_report_imports(inner, mutable, index):
    text, symbols, calls, image = mutable
    start = symbols[inner.body(symbols, "bound", inner.KINDS[1])]
    calls[start + 4 * index] = "_memcpy" if index < 1095 else calls[start + 4 * 1017]
    with pytest.raises(ValueError, match="wrong (report copy|overflow handler)"):
        inner.check_helpers(text, symbols, calls, image, start)


@pytest.mark.parametrize("index", [895, 960])
@pytest.mark.parametrize("change", ["linked", "source", "relocation", "callee"])
def test_try_bodies(inner, mutable, index, change):
    """The two success tuples must be copied by the pinned Result::branch bodies."""
    text, syms, calls, image = mutable
    start = syms[inner.body(syms, "bound", inner.KINDS[1])]
    name = calls[start + 4 * index]
    if change == "linked":
        image.text[image.local[name] - image.base + 4 * 31] ^= 1
    elif change == "source":
        text[syms[name] + 4 * 34] ^= 1
    elif change == "relocation":
        calls[syms[name] + 4 * 24] = "_memmove"
    else:
        calls[start + 4 * index] = calls[start + 4 * (1855 - index)]
    with pytest.raises(ValueError, match="Try"):
        inner.check_try(text, syms, calls, image, start)


@pytest.mark.parametrize("at", [152, 1192 + 3802820, 1192 + 3803156, 5759064 + 4, 5759128 + 7])
def test_try_object_records(inner, images, at):
    """Mutate section metadata, object text, symbol index or BRANCH26 flags."""
    data = bytearray(images[0])
    data[at] ^= 1
    with pytest.raises(ValueError, match="Try object"):
        inner.check_try_object(data)
