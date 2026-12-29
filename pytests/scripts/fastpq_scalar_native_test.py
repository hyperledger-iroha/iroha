"""Check the Graviola verifier, its retained and live Mach-O files and reassembled kernels."""

from dataclasses import replace
import hashlib
import importlib
from pathlib import Path
import struct
import subprocess
import sys
from unittest.mock import Mock

import pytest

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture
def scalar(monkeypatch):
    monkeypatch.syspath_prepend(str(ROOT / "scripts/formal"))
    return importlib.import_module("fastpq_scalar_native")


@pytest.fixture
def data(scalar):
    return scalar.capture(*(p.read_text(encoding="utf-8") for p in (scalar.LINK, scalar.WIDE, scalar.AFFINE)))


def test_retained(scalar, data):
    scalar.check(data)
    assert len(data.sparse()) == 560
    assert [i for i, pair in enumerate(zip(data.original, data.linked, strict=True))
            if pair[0] != pair[1]] == [13, 14]
    assert struct.unpack("<4Q", data.constant) == (
        0x5812631A5CF5D3ED, 0x14DEF9DEA2F79CD6, 0, 0x1000000000000000
    )
    # Decode the instructions independently of the patcher.
    adrp, add = data.linked[13:15]
    pages = ((adrp >> 29) & 3) | (((adrp >> 5) & 0x7FFFF) << 2)
    base = ((data.entry + 52) >> 12) + pages
    assert (base << 12) + ((add >> 10) & 4095) == data.target == 0x1015905D0


@pytest.mark.parametrize(
    ("before", "after"),
    [
        ("def source :=", "def entry :="),
        ("0x5940", "0x5940\n  + 4"),
        ("0x100e941fc", "0x100e941fe"),
        ("0x1015905d0", "0x1015905d8"),
        ("0x90000003", "0x90000004"),
        ("0x91000063", "0x91000083"),
        ("0x900037e3", "0x900037c3"),
        ("0x91174063", "0x91178063"),
        ("0xb402d060", "0xb402d040"),
        ("0xa9bb67fa,", ""),
        ("0x5974", "0x5970"),
        ("0x5978", "0x5974"),
        ("0x4c000014", "0x4d000014"),
        ("0x3d000014", "0x3d000015"),
        ("0x3d000014", "0x3c000014"),
        ("237,211,245", "236,211,245"),
        ("237,211,245", "237,211,245,0"),
        ("25,0,0,0,200", "25,0,0,0,120"),
        ("5,0,0,0,5,", "5,0,0,0,7,"),
        ("0,192,120,1", "0,128,120,1"),
        ("8,0,0,0,0,0,0,0]", "8,0,0,0,0,0,0]"),
    ],
)
def test_changed_input(scalar, before, after):
    src = scalar.LINK.read_text(encoding="utf-8")
    assert before in src
    with pytest.raises(ValueError):
        scalar.check(scalar.capture(src.replace(before, after, 1), scalar.WIDE.read_text(),
                                    scalar.AFFINE.read_text()))


def test_duplicate(scalar):
    with pytest.raises(ValueError, match="duplicate"):
        scalar.capture(scalar.LINK.read_text() + "\ndef source := 0x5940\n", scalar.WIDE.read_text(),
                       scalar.AFFINE.read_text())


def test_independent_pin(scalar, data):
    # Agreement between two altered instruction lists cannot authenticate them.
    data.original[4] ^= 1
    data.linked[4] ^= 1
    with pytest.raises(ValueError, match="sparse capture"):
        scalar.check(data)


def test_out_of_segment(scalar, data):
    with pytest.raises(ValueError, match="unmapped"):
        scalar.check(replace(data, target=0x10178C000 - 24))


def test_live_comparison(scalar, data):
    class Blob:
        def __len__(self):
            return 0x178C000

    class File:
        def __init__(self, image):
            self.image = image
            self.text_command = data.command
            self.data = Blob()
            self.sections = {scalar.TEXT: (data.entry, 980, data.entry - 2**32), 2: (), 3: ()}
            if image:
                self.sections[4] = ()
            self.sections[scalar.CONST] = (data.target, 32, data.target - 2**32)
            self.symbols = []

        def symbol(self, *args):
            self.symbols.append(args)

        def text(self, pc, count):
            code = {2: data.saved, 36: data.affine, 89: data.wide, 52: data}[count]
            assert pc == (code.entry if self.image else code.source)
            return code.linked if self.image else code.original

        def relocations(self, pc, count):
            self.text(pc, count)
            return [] if self.image or count != 52 else data.records

        def read(self, section, pc, size):
            assert section == scalar.CONST and pc == (data.target if self.image else 0xBD10)
            assert size == 32
            return data.constant

    obj, image = File(False), File(True)
    scalar.compare(obj, image, data)
    assert obj.symbols == [(36, scalar.VERIFY, data.source), (20, scalar.ORDER_SYMBOL, 0xBD10, 4)]
    assert image.symbols == [(19310, scalar.VERIFY, data.entry)]
    for method, value, error in [
        ("text", [], "instructions"),
        ("relocations", [(0, 0)], "relocation"),
        ("read", bytes(32), "ORDER"),
    ]:
        for target in (obj, image):
            original = getattr(target, method)
            setattr(target, method, lambda *args, v=value: v)
            with pytest.raises(ValueError, match=error):
                scalar.compare(obj, image, data)
            setattr(target, method, original)
    for target in (obj, image):
        for name, n in (("wide", 89), ("scalar copy", 2), ("affine", 36)):
            for attr, value, match in [
                ("text", [0] * n, f"{name} instructions"),
                ("relocations", [(0, 0x2D000000)], f"{name} relocation"),
            ]:
                original = getattr(target, attr)
                setattr(target, attr, lambda pc, count, f=original, v=value, i=n: v if count == i else f(pc, count))
                with pytest.raises(ValueError, match=match):
                    scalar.compare(obj, image, data)
                setattr(target, attr, original)
    image.sections[scalar.CONST] = (data.target, 32, 1)
    with pytest.raises(ValueError, match="mapping"):
        scalar.compare(obj, image, data)
    image.text_command = bytes(72)
    with pytest.raises(ValueError, match="linked segment"):
        scalar.compare(obj, image, data)


def test_verify_pins_archive_members_and_executable(scalar, data, tmp_path, monkeypatch):
    deps = tmp_path / "release" / "deps"
    deps.mkdir(parents=True)
    archive, member, image = b"static archive", b"object", b"binary"
    (deps / scalar.ARCHIVE).write_bytes(archive)
    (deps / scalar.IMAGE).write_bytes(image)
    calls = []

    def extract(args, *, check, capture_output):
        assert check and capture_output
        assert args[:3] == ["ar", "-p", str(deps / scalar.ARCHIVE)]
        assert args[3] in (scalar.MEMBER, *scalar.MEMBERS, scalar.WRAPPER_MEMBER)
        return subprocess.CompletedProcess(args, 0, stdout=member)

    def inputs(path):
        assert path == deps
        return {scalar.KERNEL: "reduce", scalar.NEGATION: "negate", scalar.DOUBLE: "group", scalar.DECODE: "decode",
                scalar.MACROS: "macros"}

    monkeypatch.setattr(scalar.subprocess, "run", extract)
    monkeypatch.setattr(scalar, "Mach", lambda buf, kind: (buf, kind))
    monkeypatch.setattr(scalar, "compare", lambda *args: calls.append(args))
    monkeypatch.setattr(scalar, "compare_hash", lambda *args: calls.append(args))
    monkeypatch.setattr(scalar, "compare_verifier", lambda *args: calls.append(args))
    monkeypatch.setattr(scalar, "compare_callers", lambda *args: calls.append(args))
    monkeypatch.setattr(scalar, "compare_constructor", lambda *args: calls.append(args))
    monkeypatch.setattr(scalar, "compare_guard", lambda *args: calls.append(args))
    monkeypatch.setattr(scalar, "kernel_sources", inputs)
    monkeypatch.setattr(scalar, "reassemble", lambda *args: calls.append(args))
    monkeypatch.setattr(scalar, "reassemble_group", lambda *args: calls.append(args))
    monkeypatch.setattr(scalar, "reassemble_decoder", lambda *args: calls.append(args))
    pins = [(scalar.ARCHIVE, archive), (scalar.MEMBER, member), (scalar.IMAGE, image)]
    for name, blob in pins + [(m, member) for m in (*scalar.MEMBERS, scalar.WRAPPER_MEMBER)]:
        with pytest.raises(ValueError, match="unreviewed") as err:
            scalar.verify(tmp_path, data)
        assert name in str(err.value)
        monkeypatch.setitem(scalar.DIGESTS, name, hashlib.sha256(blob).hexdigest())
    calls.clear()
    scalar.verify(tmp_path, data)
    assert calls == [((member, 1), (image, 2), data),
                     ((member, 1), ((member, 1),) * 3, (image, 2), data.sha),
                     ((member, 1), (member, 1), (image, 2), data),
                     ((member, 1), (image, 2), data),
                     ((member, 1), (image, 2), data.callers),
                     ((image, 2), data.guard),
                     ((image, 2), data.dalek, scalar.DIAGNOSTICS),
                     ("reduce", data.wide.original[13:]), ("negate", data.affine.original[5:24]),
                     (inputs(deps), data.group), (inputs(deps), data.callers.constructor)]


def test_command(scalar, tmp_path):
    command = [sys.executable, "-B", scalar.__file__, "--check"]
    ok = subprocess.run(command, capture_output=True, check=True, text=True)
    assert "retained capture only" in ok.stdout and "245 caller words" in ok.stdout
    assert "349 callee words, 30 relocations" in ok.stdout and "two lazy imports" in ok.stdout
    assert "5822 verifier words including 5546 group words and 31 exit words" in ok.stdout
    assert "34 relocations across the verifier and SHA-512 callees" in ok.stdout
    assert "66 native caller words, 11 public wrapper words" in ok.stdout
    assert "four call destinations and 35 relocations in total" in ok.stdout
    assert "551 key constructor words, 29 local helper calls and six branches" in ok.stdout
    assert "1313 key validation words across ten functions, 62 calls, 27 branches" in ok.stdout
    assert "12 references to 344 constant bytes" in ok.stdout
    assert "412 Dalek diagnostic words across four functions, 25 calls, two branches" in ok.stdout
    assert "five references to 120 new constant bytes and 16 shared bytes" in ok.stdout
    failed = subprocess.run(command + ["--target-dir", str(tmp_path)], capture_output=True, text=True)
    assert failed.returncode != 0 and scalar.ARCHIVE in failed.stderr


@pytest.mark.parametrize(
    ("before", "after"),
    [
        ("0x5b20", "0x5b24"),
        ("0x100e943dc", "0x100e943d8"),
        ("def text :", "def object :"),
        ("0xad4987e0,", ""),
        ("0xd29a7dab", "0xd29a7d8b"),
        ("0x52800101", "0x52800081"),
        ("0x17fffff1", "0x17fffff2"),
    ],
)
def test_changed_reduction(scalar, before, after):
    src = scalar.WIDE.read_text()
    assert before in src
    with pytest.raises(ValueError):
        scalar.check(scalar.capture(scalar.LINK.read_text(), src.replace(before, after, 1),
                                    scalar.AFFINE.read_text()))


@pytest.mark.parametrize("index", [14, 47, 72, 75, 80, 83, 86, 88])
def test_wide_branch(scalar, data, index):
    # Even with identical image and object, one changed label must fail.
    for words in (data.wide.original, data.wide.linked):
        words[index] ^= 1 if index in (75, 88) else 32
    with pytest.raises(ValueError, match="wide branch target"):
        scalar.check(data)


def test_wide_instruction_pin(scalar, data):
    for words in (data.wide.original, data.wide.linked):
        words[36] ^= 1
    with pytest.raises(ValueError, match="changed wide capture"):
        scalar.check(data)


@pytest.mark.parametrize("file", ["KERNEL", "NEGATION", "DOUBLE", "MACROS", "DECODE"])
def test_dep_info(scalar, tmp_path, monkeypatch, file):
    registry = tmp_path / "registry" / "graviola-0.4.5" / "src"
    files = []
    for name in scalar.SOURCES:
        path = registry / name
        path.parent.mkdir(parents=True, exist_ok=True)
        blob = name.encode()
        monkeypatch.setitem(scalar.SOURCES, name, hashlib.sha256(blob).hexdigest())
        path.write_bytes(blob)
        files.append(str(path))
    rule = f"{tmp_path / scalar.ARCHIVE}: " + " ".join(files) + "\n"
    info = tmp_path / scalar.DEP_INFO
    info.write_text(rule)
    assert scalar.kernel_sources(tmp_path) == {
        name: name for name in (scalar.KERNEL, scalar.NEGATION, scalar.DOUBLE, scalar.MACROS, scalar.DECODE)
    }
    for bad in ("", rule * 2, rule.replace("/graviola-0.4.5/", "/graviola-0.4.4/"),
                rule.replace(files[-1], files[0])):
        info.write_text(bad)
        with pytest.raises(ValueError):
            scalar.kernel_sources(tmp_path)
    info.write_text(rule)
    (registry / getattr(scalar, file)).write_text("other")
    with pytest.raises(ValueError, match="unreviewed"):
        scalar.kernel_sources(tmp_path)


FRAGMENT = '''
macro_rules! n0 { () => { "x11" }; }
macro_rules! k { () => { "x1" }; }
core::arch::asm!(
    Q!(Label!("loop", 4) ":"),
    movbig!(n0!(), "#0x5812", "#0x631a", "#0x5cf5", "#0xd3ed"),
    Q!("cbnz " k!() ", " Label!("loop", 4, Before)),
    Q!("b " Label!("finish", 5, After)),
    Q!(Label!("finish", 5) ":"),
    inout("x0") ptr => _,
)
'''


def test_expand_kernel(scalar):
    assert scalar.expand_kernel(FRAGMENT).splitlines() == [
        "4:", "movz x11, #0xd3ed", "movk x11, #0x5cf5, lsl #16",
        "movk x11, #0x631a, lsl #32", "movk x11, #0x5812, lsl #48",
        "cbnz x1, 4b", "b 5f", "5:",
    ]
    for bad in (FRAGMENT.replace("#0x5812", "#0x58"), FRAGMENT.replace("Q!(", "Q2!("),
                FRAGMENT.replace("Before", "Afterward")):
        with pytest.raises(ValueError):
            scalar.expand_kernel(bad)


@pytest.mark.parametrize("size", [76, 19])
def test_reassembly(scalar, data, monkeypatch, size):
    expected = data.wide.original[13:] if size == 76 else data.affine.original[5:24]
    assert len(expected) == size

    class Assembled:
        sections = {scalar.TEXT: (0, 4*size)}

        def relocations(self, pc, count):
            assert (pc, count) == (0, size)
            return []

        def text(self, pc, count):
            assert (pc, count) == (0, size)
            return expected

    obj = Assembled()

    def compile_asm(args, *, input, capture_output, check):
        assert args[:3] == ["clang", "-target", "arm64-apple-macos"]
        assert b"cbnz x1, 4b" in input and capture_output and check
        return subprocess.CompletedProcess(args, 0, stdout=b"arm64")

    monkeypatch.setattr(scalar, "Mach", lambda raw, role: obj if (raw, role) == (b"arm64", 1) else None)
    monkeypatch.setattr(scalar.subprocess, "run", compile_asm)
    scalar.reassemble(FRAGMENT, expected)
    obj.text = lambda *_: [0] * size
    with pytest.raises(ValueError, match="differs"):
        scalar.reassemble(FRAGMENT, expected)
    obj.relocations = lambda *_: [(0, 0)]
    with pytest.raises(ValueError, match="extent or external relocations"):
        scalar.reassemble(FRAGMENT, expected)


@pytest.mark.parametrize(
    ("before", "after"),
    [
        ("0x5a10", "0x5a14"),
        ("ScalarLink.entry + 208", "ScalarLink.entry + 204"),
        ("ScalarLink.entry + 208", "WideLink.entry + 208"),
        ("0xad4303e1", "0xad4303e0"),
        ("0xad0003e1", "0xad0003e0"),
        ("0x5c84", "0x5c88"),
        ("0x100e94540", "0x100e94544"),
        ("def text :", "def object :"),
        ("0x92800247,", ""),
        ("0xaa1403e1", "0xaa1403e0"),
        ("0x9a9f1042", "0x9a9f1041"),
        ("0x9104c3e2", "0x9104c3e3"),
    ],
)
def test_changed_affine(scalar, before, after):
    src = scalar.AFFINE.read_text()
    assert before in src
    with pytest.raises(ValueError):
        scalar.check(scalar.capture(scalar.LINK.read_text(), scalar.WIDE.read_text(), src.replace(before, after, 1)))


@pytest.mark.parametrize(("word", "reason"), [(0x14000001, "branch"), (0xD503201F, "capture")])
def test_affine_independent_pin(scalar, data, word, reason):
    data.affine.original[24] = data.affine.linked[24] = word
    with pytest.raises(ValueError, match=reason):
        scalar.check(data)


@pytest.mark.parametrize("routine", range(4))
def test_hash_words_and_relocations(scalar, data, routine):
    fn = (data.sha.caller, *data.sha.callees)[routine]
    assert len(fn.records) == (13, 8, 5, 2)[routine]
    # Every position and symbol participates, including the dormant panic and memset calls.
    for i, (offset, flags) in enumerate(fn.records):
        for changed in ((offset + 1, flags), (offset, flags ^ 0x8000)):
            fn.records[i] = changed
            with pytest.raises(ValueError, match="position|symbol"):
                scalar.check_hash(data)
        fn.records[i] = offset, flags
    for field in ("original", "linked"):
        words = getattr(fn.code, field)
        words[0] ^= 1
        with pytest.raises(ValueError, match="linked words"):
            scalar.check_hash(data)
        words[0] ^= 1
    fn.code.original[0] ^= 1
    fn.code.linked[0] ^= 1
    with pytest.raises(ValueError, match="object capture"):
        scalar.check_hash(data)


@pytest.mark.parametrize(("field", "reason"), [("initial", "IV"), ("constants", "round table")])
def test_hash_data(scalar, data, field, reason):
    buf = bytearray(getattr(data.sha, field))
    buf[-1] ^= 1
    with pytest.raises(ValueError, match=reason):
        scalar.check_hash(replace(data, sha=replace(data.sha, **{field: bytes(buf)})))


@pytest.mark.parametrize("piece", range(7))
def test_stub_pins(scalar, data, piece):
    stubs = list(data.sha.stubs)
    stubs[piece] = bytes(len(stubs[piece]))
    with pytest.raises(ValueError, match="lazy import"):
        scalar.check_hash(replace(data, sha=replace(data.sha, stubs=tuple(stubs))))


def test_stub_addresses(scalar):
    modules = [p.read_text(encoding="utf-8") for p in scalar.HASH_PATHS]
    modules[-2] = modules[-2].replace("def copyPC := 0x101146d1c", "def copyPC := 0x101146d20")
    with pytest.raises(ValueError, match="stub addresses"):
        scalar.hash_program(*modules)


def test_live_hash_comparison(scalar, data, monkeypatch):
    sha = data.sha
    image = Mock()
    members = tuple(Mock() for _ in range(4))
    stubs = Mock()
    monkeypatch.setattr(scalar, "compare_stubs", stubs)
    layout = Mock()
    monkeypatch.setattr(scalar, "compare_data", layout)
    bodies = (sha.caller, *sha.callees)
    linked = {(fn.code.entry, len(fn.code.linked)): fn.code.linked for fn in bodies}
    image.text.side_effect = lambda pc, n: linked[pc, n]
    image.relocations.return_value = []
    for member, fn in zip(members, bodies, strict=True):
        member.text.return_value = fn.code.original
        member.relocations.return_value = fn.records
    members[0].read.return_value = sha.initial
    members[3].read.return_value = sha.constants
    image.read.side_effect = lambda sec, pc, n: {sha.table: sha.constants, sha.iv: sha.initial}[pc]

    def run():
        scalar.compare_hash(members[0], members[1:], image, sha)

    run()
    stubs.assert_called_once_with(image, sha.stubs)
    layout.assert_called_once_with(image, sha.data)
    for member, fn, indices in zip(members[1:], sha.callees, scalar.CALLEES, strict=True):
        old, new, name = indices
        member.symbol.assert_any_call(old, name, fn.code.source)
        image.symbol.assert_any_call(new, name, fn.code.entry)
    for member in members:
        for field, reason in (("text", "object text"), ("relocations", "relocation table")):
            attr = getattr(member, field)
            original = attr.return_value
            attr.return_value = []
            with pytest.raises(ValueError, match=reason):
                run()
            attr.return_value = original
    image.relocations.return_value = [(0, 1)]
    with pytest.raises(ValueError, match="unresolved"):
        run()
    image.relocations.return_value = []
    linked[sha.caller.code.entry, 66] = []
    with pytest.raises(ValueError, match="executable text"):
        run()


def test_lazy_stream(scalar):
    raw = bytearray(25940776 + 3176)
    struct.pack_into("<I", raw, 16, 6)
    for i in range(4):
        struct.pack_into("<II", raw, 32 + 72*i, 25, 72)
    struct.pack_into("<16sQQQQII", raw, 32 + 72*3 + 8, b"__DATA", 0x1018A4000, 0x80000,
                     0x18A4000, 0x14000, 3, 3)
    struct.pack_into("<III12x32s", raw, 320, 12, 56, 24, b"/usr/lib/libSystem.B.dylib")
    struct.pack_into("<II24xII", raw, 376, 0x80000022, 48, 25940776, 3176)
    image = Mock(data=raw)
    raw[-1] = 13
    assert scalar.lazy_stream(image) == raw[-3176:]
    for i, reason in ((256, "segment"), (344, "library"), (408, "stream")):
        raw[i] ^= 1
        with pytest.raises(ValueError, match=reason):
            scalar.lazy_stream(image)
        raw[i] ^= 1


def test_live_stub_comparison(scalar, data, monkeypatch):
    stubs = data.sha.stubs
    image = Mock(data=bytearray(4096 + 16*40021), indirect=0, nindirect=302, syms=4096)
    image.sections = {
        scalar.STUBS: (0x1011469BC, 0x6FC, 0x11469BC),
        scalar.HELPERS: (0x1011470B8, 0x714, 0x11470B8),
        scalar.LAZY: (0x1018A4000, 0x4A8, 0x18A4000, 3, 0, 0, 7, 153, 0),
        scalar.GOT: (0x1018A34C0, 0x20, 0x18A34C0, 3, 0, 0, 6, 149, 0),
    }
    stream = bytearray(3176)
    monkeypatch.setattr(scalar, "lazy_stream", lambda _: stream)
    cells = {(scalar.HELPERS, 0x1011470B8): stubs[4], (scalar.GOT, 0x1018A34D8): bytes(8),
             ((b"__DATA", b"__data"), 0x1018B5C08): bytes(8)}
    for i, (pc, _, _, ptr, helper, off) in enumerate(scalar.BINDINGS):
        cells[scalar.STUBS, pc] = stubs[i]
        cells[scalar.HELPERS, helper] = stubs[2+i]
        cells[scalar.LAZY, ptr] = struct.pack("<Q", helper)
        stream[off:off+len(stubs[5+i])] = stubs[5+i]
    for slot, symbol in ((152, 40020), (180, 39898), (225, 39943)):
        struct.pack_into("<I", image.data, 4*slot, symbol)
        struct.pack_into("<H", image.data, image.syms+16*symbol+6, 0x100)
    image.read.side_effect = lambda section, pc, n: cells[section, pc][:n]
    scalar.compare_stubs(image, stubs)
    image.stub.assert_any_call(0x101146B00, 39898)
    image.stub.assert_any_call(0x101146D1C, 39943)
    image.symbol.assert_any_call(40020, "dyld_stub_binder", 0, 0)
    for key, original in cells.items():
        cells[key] = bytes([original[0] ^ 1]) + original[1:]
        with pytest.raises(ValueError):
            scalar.compare_stubs(image, stubs)
        cells[key] = original
    for slot in (152, 180, 225):
        image.data[4*slot] ^= 1
        with pytest.raises(ValueError, match="pointer symbol"):
            scalar.compare_stubs(image, stubs)
        image.data[4*slot] ^= 1
    image.data[image.syms+16*39943+7] = 2
    with pytest.raises(ValueError, match="library ordinal"):
        scalar.compare_stubs(image, stubs)
    image.data[image.syms+16*39943+7] = 1
    stream[0x5AF] ^= 1
    with pytest.raises(ValueError, match="lazy bind record"):
        scalar.compare_stubs(image, stubs)


@pytest.mark.parametrize("part", range(3))
def test_data_capture(scalar, data, part):
    header, zero, copy = data.sha.data
    image = Mock(data=bytes(0x418) + header)
    slots = {0x1018A40D8: zero, 0x1018A4240: copy}
    image.read.side_effect = lambda section, pc, n: slots[pc][:n]
    scalar.compare_data(image, data.sha.data)
    fields = list(data.sha.data)
    fields[part] = bytes([fields[part][0] ^ 1]) + fields[part][1:]
    with pytest.raises(ValueError, match="__DATA capture"):
        scalar.check_hash(replace(data, sha=replace(data.sha, data=tuple(fields))))
    with pytest.raises(ValueError, match=("segment header", "_bzero", "_memcpy")[part]):
        scalar.compare_data(image, tuple(fields))


@pytest.mark.parametrize(("module", "before", "after", "reason"), [
    ("GROUP", "def part86 :", "def part85 :", "group chunk"),
    ("GROUP", "def part37 :", "def part37  :", "nonliteral"),
    ("GROUP", "0xa9bf53f3,", "", "chunk length"),
    ("GROUP", "part0,part1,", "part1,part0,", "flattening order"),
    ("GROUP", "part2,object3,", "part2,part3,", "flattening order"),
    ("GROUP", "parts.flatten", "object.flatten", "flattening order"),
    ("GROUP", "0x9d103905d740913e,", "", "generator table extent"),
    ("GROUP", "0x9d103905d740913e", "0x9d103905d740913f", "generator table"),
    ("GROUP", "0x101590980", "0x101590988", "generator table"),
    ("GROUP", "0x5d14", "0x5d10", "placement"),
    ("GROUP", "0x100e945d0", "0x100e945d4", "placement"),
    ("GROUP", "0x66dc", "0x66d8", "relocation table"),
    ("GROUP", "0x3d00004f", "0x3d00004e", "relocation table"),
    ("GROUP", "0x910001ce", "0x910001cf", "ADD X14"),
    ("GROUP", "0x900037ee", "0x900037ed", "linked words"),
    ("GROUP", "0x528000a0", "0x52800080", "rejection"),
    ("FRAME", "0xa9bb67fa", "0xa9bb67fb", "frame"),
    ("FRAME", "0xaa0003f9", "0xaa0003f8", "frame"),
    ("FRAME", "0x14000c89", "0x14000c88", "frame"),
    ("FRAME", "0x528000a0", "0x52800080", "rejection"),
    ("FRAME", "0xa9447bfd", "0xa9447bfc", "restore"),
    ("POINT", "0xb341010a", "0xb341010b", "comparison"),
    ("POINT", "0x5a9f1100", "0x5a9f1101", "comparison"),
])
def test_group_and_return_tables(scalar, data, module, before, after, reason):
    inputs = {m: getattr(scalar, m).read_text() for m in ("GROUP", "FRAME", "POINT")}
    assert before in inputs[module]
    inputs[module] = inputs[module].replace(before, after, 1)
    with pytest.raises(ValueError, match=reason):
        group = scalar.group_program(inputs["GROUP"], inputs["FRAME"], inputs["POINT"], data.linked)
        scalar.check_group(replace(data, group=group))


def test_full_verifier_extent_and_patch_sites(scalar, data):
    fn = scalar.verifier(data)
    assert len(fn.code.original) == len(fn.code.linked) == 5822
    assert len(fn.records) == 19
    assert fn.code.source + 4*5822 == 0xB438
    assert fn.code.entry + 4*5822 == 0x100E99CF4
    assert fn.code.linked[-31:] == data.group.exit
    changed = [i for i, (a, b) in enumerate(zip(fn.code.original, fn.code.linked, strict=True)) if a != b]
    assert changed == sorted((pc - fn.code.source)//4 for pc, _ in fn.records)
    assert changed[-4:] == [441, 442, 870, 871]
    for i in changed[-4::2]:
        adrp, add = fn.code.linked[i:i+2]
        page = (fn.code.entry + 4*i)//4096 + ((adrp >> 29) & 3) + 4*((adrp >> 5) & 0x7FFFF)
        assert 4096*page + ((add >> 10) & 4095) == data.group.table


@pytest.mark.parametrize(("index", "mask", "reason"), [
    (171, 1, "group call"), (1097, 32, "branch"), (1146, 1, "branch"), (2023, 32, "branch"),
    (2337, 1, "branch"), (3765, 1, "return"), (5545, 1, "return"), (5000, 1, "verifier object"),
])
def test_changed_group_in_both_copies(scalar, data, index, mask, reason):
    for words in (data.group.routine.code.original, data.group.routine.code.linked):
        words[index] ^= mask
    with pytest.raises(ValueError, match=reason):
        scalar.check_group(data)


@pytest.mark.parametrize(("index", "reason"), [(0, "object"), (22, "exit"), (23, "object"), (30, "exit")])
def test_changed_exit(scalar, data, index, reason):
    data.group.exit[index] ^= 1
    with pytest.raises(ValueError, match=reason):
        scalar.check_group(data)


def test_live_verifier(scalar, data):
    fn = scalar.verifier(data)
    obj, table, image = Mock(), Mock(), Mock()
    obj.text.return_value = fn.code.original
    obj.relocations.return_value = fn.records
    image.text.return_value = fn.code.linked
    image.relocations.return_value = []
    table.read.return_value = image.read.return_value = data.group.constants
    scalar.compare_verifier(obj, table, image, data)
    obj.symbol.assert_any_call(37, scalar.NEXT_OBJECT, 0xB438)
    image.symbol.assert_any_call(19311, scalar.PAD, 0x100E99CF4)
    obj.symbol.assert_any_call(79, scalar.GENERATOR_SYMBOL, 0, 0)
    table.symbol.assert_called_once_with(34, scalar.GENERATOR_SYMBOL, 0x1118, 4)
    image.symbol.assert_any_call(34561, scalar.GENERATOR_SYMBOL, data.group.table, 5)
    for file, entry in ((obj, data.source), (image, data.entry)):
        file.text.assert_called_once_with(entry, 5822)
        file.relocations.assert_called_once_with(entry, 5822)
    table.read.assert_called_once_with(scalar.CONST, 0x1118, 768)
    image.read.assert_called_once_with(scalar.CONST, data.group.table, 768)
    for target, changed, reason in (
        (obj.text, fn.code.original[:-1], "object text"), (image.text, fn.code.linked[:-1], "image text"),
        (obj.relocations, fn.records[1:], "relocation table"),
        (image.relocations, [(data.entry+4*5821, 0x3D00004F)], "unresolved"),
        (table.read, bytes(768), "object generator"), (image.read, bytes(768), "image generator"),
    ):
        original = target.return_value
        target.return_value = changed
        with pytest.raises(ValueError, match=reason):
            scalar.compare_verifier(obj, table, image, data)
        target.return_value = original


def test_group_reassembly(scalar, data, monkeypatch):
    group = data.group
    code = group.routine.code
    symbol = "__RNvTest41" + scalar.GENERATOR
    assembly = ("_probe:\n; InlineAsm Start\nstp x19, x20, [sp, #-16]!\n; InlineAsm End\n"
                "ret\n.section\t__TEXT,__const\n" + symbol + ":\n.byte 0\n")
    calls = []

    def build(args, *, input, capture_output, check):
        assert capture_output and check
        calls.append(args[0])
        if args[0] == "rustc":
            assert "--target=aarch64-apple-darwin" in args and "--emit=asm" in args
            assert b"macro source" in input and b"group source" in input
            return subprocess.CompletedProcess(args, 0, stdout=assembly.encode())
        assert args[:3] == ["clang", "-target", "arm64-apple-macos"]
        assert b"stp x19, x20" in input and symbol.encode() in input
        assert b"_probe:" not in input and b"ret\n" not in input
        return subprocess.CompletedProcess(args, 0, stdout=b"assembled")

    obj = Mock()
    obj.sections = {scalar.TEXT: (0, 22184), scalar.CONST: (22184, 768)}
    obj.text.return_value = code.original
    obj.read.return_value = group.constants
    rows = [(2504, 0x4C000001), (2500, 0x3D000001), (788, 0x4C000001), (784, 0x3D000001)]
    obj.relocations.return_value = rows
    monkeypatch.setattr(scalar.subprocess, "run", build)
    monkeypatch.setattr(scalar, "Mach", lambda raw, kind: obj if (raw, kind) == (b"assembled", 1) else None)
    inputs = {scalar.MACROS: "macro source", scalar.DOUBLE: "group source"}
    scalar.reassemble_group(inputs, group)
    assert calls == ["rustc", "clang"]
    obj.symbol.assert_called_once_with(1, symbol, 22184, 2)
    obj.text.assert_called_once_with(0, 5546)
    obj.read.assert_called_once_with(scalar.CONST, 22184, 768)
    obj.relocations.assert_called_once_with(0, 5546)
    for attr, changed, reason in (
        (obj.text, code.original[:-1], "instructions"), (obj.read, bytes(768), "generator table"),
        (obj.relocations, rows[1:], "number"), (obj.relocations, rows[:3]+[(784, 0x3D000002)], "differ"),
    ):
        old = attr.return_value
        attr.return_value = changed
        with pytest.raises(ValueError, match=reason):
            scalar.reassemble_group(inputs, group)
        attr.return_value = old
    for before, reason in (("InlineAsm End", "assembly block"), ("__const", "section"), (symbol, "symbol")):
        old = assembly
        assembly = assembly.replace(before, "other")
        with pytest.raises(ValueError, match=reason):
            scalar.reassemble_group(inputs, group)
        assembly = old


@pytest.mark.parametrize(("before", "after", "reason"), [
    ("0x100c5d188", "0x100c5d18c", "placement"),
    ("0x100e8ec7c", "0x100e8ec74", "placement"),
    ("0x28e0", "0x28e4", "placement"),
    ("0xf100803f,", "", "extent"),
    ("0x9400155a", "0x94001559", "wrapper linked words"),
    ("0x94000000", "0x94000001", "BL"),
    ("0x28f8", "0x28fc", "wrapper relocation"),
    ("0x2d00008d", "0x2d00008c", "wrapper relocation"),
    ("0x97f8efde", "0x97f8efdf", "call destination"),
    ("0x9408c472", "0x9408c471", "call destination"),
    ("0x9408c681", "0x9408c680", "call destination"),
    ("0x540005a1", "0x54000581", "caller branch"),
    ("0x17ffffe7", "0x17ffffe8", "caller branch"),
    ("0x52801fe8", "0x52801fc8", "native caller"),
    ("0x6a20011f", "0x6a20013f", "native caller"),
    ("0x9a880500", "0x9a880100", "native caller"),
])
def test_changed_caller(scalar, before, after, reason, monkeypatch, tmp_path):
    source = scalar.BORROWED.read_text()
    assert before in source
    fixture = tmp_path / scalar.BORROWED.name
    fixture.write_text(source.replace(before, after, 1))
    monkeypatch.setattr(scalar, "BORROWED", fixture)
    with pytest.raises(ValueError, match=reason):
        capture = scalar.capture(scalar.LINK.read_text(), scalar.WIDE.read_text(), scalar.AFFINE.read_text())
        scalar.check_callers(capture)


@pytest.mark.parametrize(("index", "mask", "reason"), [(1, 32, "caller branch"), (9, 32, "public wrapper")])
def test_matching_but_unpinned_wrapper(scalar, data, index, mask, reason):
    code = data.callers.wrapper.code
    for words in (code.original, code.linked):
        words[index] ^= mask
    with pytest.raises(ValueError, match=reason):
        scalar.check_callers(data)


def test_live_callers(scalar, data):
    call = data.callers
    code = call.wrapper.code
    obj, image = Mock(), Mock()
    obj.text.return_value = code.original
    obj.relocations.return_value = call.wrapper.records
    slices = {(call.entry, 66): call.borrowed, (code.entry, 11): code.linked}
    image.text.side_effect = lambda pc, n: slices[pc, n]
    image.relocations.return_value = []
    scalar.compare_callers(obj, image, data)
    obj.symbol.assert_any_call(100, scalar.PUBLIC_KEY+"6verify", 0x28E0)
    obj.symbol.assert_any_call(141, scalar.VERIFY, 0, 0)
    obj.text.assert_called_once_with(0x28E0, 11)
    obj.relocations.assert_called_once_with(0x28E0, 11)
    image.symbol.assert_any_call(16276, scalar.CRYPTO+"6native15verify_borrowed", 0x100C5D188)
    image.symbol.assert_any_call(12241, scalar.CRYPTO+"10public_key8validate", 0x100A99134)
    image.symbol.assert_any_call(38008, scalar.PUBLIC_KEY+"10from_bytes", 0x100E8E3E0)
    image.symbol.assert_any_call(38009, scalar.PUBLIC_KEY+"6verify", 0x100E8EC7C)
    image.symbol.assert_any_call(19310, scalar.VERIFY, data.entry)
    for attr, replacement, reason in ((obj.text, code.linked, "wrapper object text"),
                                      (obj.relocations, [], "wrapper object relocation"),
                                      (image.relocations, [(call.entry, 1)], "unresolved")):
        old = attr.return_value
        attr.return_value = replacement
        with pytest.raises(ValueError, match=reason):
            scalar.compare_callers(obj, image, data)
        attr.return_value = old
    for key, value in slices.items():
        slices[key] = value[:-1]
        with pytest.raises(ValueError, match="caller text"):
            scalar.compare_callers(obj, image, data)
        slices[key] = value


@pytest.mark.parametrize(("before", "after", "reason"), [
    ("0x100e8e3e0", "0x100e8e3e4", "constructor placement"),
    ("0xd10543ff,", "", "constructor extent"),
    ("0x54003ec1", "0x54003ea1", "constructor branch"),
    ("0x94000147", "0x940000e2", "constructor helper calls"),
    ("0x940000b7", "0x140000b7", "constructor branch"),
    ("0x54fff761", "0x54fff781", "constructor branch"),
    ("0x3c838260", "0x3c838261", "changed key constructor"),
    ("0x17ffffdb", "0x17ffffdc", "constructor branch"),
])
def test_changed_constructor(scalar, before, after, reason, monkeypatch, tmp_path):
    """Reject changes in either the inline arithmetic or the outer Result copy."""
    text = scalar.KEY.read_text()
    assert before in text
    fixture = tmp_path / scalar.KEY.name
    fixture.write_text(text.replace(before, after, 1))
    monkeypatch.setattr(scalar, "KEY", fixture)
    with pytest.raises(ValueError, match=reason):
        scalar.check(scalar.capture(scalar.LINK.read_text(), scalar.WIDE.read_text(), scalar.AFFINE.read_text()))


def test_constructor_boundaries(scalar, data):
    code = data.callers.constructor
    assert code.source + 4*len(code.original) == 0x1F08
    assert code.entry + 4*len(code.linked) == 0x100E8EC7C
    assert scalar.branches(code.linked) == {8: 510, 320: 507, 494: 425, 507: 520, 509: 511, 550: 513}
    assert code.linked[15] == 0xA9BF53F3 and code.linked[506] == 0xD65F03C0
    moved = replace(code, source=0x2044)
    with pytest.raises(ValueError, match="constructor placement"):
        scalar.check_constructor(replace(data.callers, constructor=moved))
    altered = replace(code, original=code.original[:-1] + [0])
    with pytest.raises(ValueError, match="constructor extent or text"):
        scalar.check_constructor(replace(data.callers, constructor=altered))


@pytest.mark.parametrize("file", ["object", "image"])
def test_live_constructor(scalar, data, file):
    obj, image = Mock(), Mock()
    code = data.callers.constructor
    for target in (obj, image):
        target.text.return_value = code.linked
        target.relocations.return_value = []
    scalar.compare_constructor(obj, image, data.callers)
    obj.symbol.assert_any_call(97, scalar.PUBLIC_KEY+"10from_bytes", 0x166C)
    obj.symbol.assert_any_call(98, scalar.PUBLIC_KEY+"11to_spki_der", 0x1F08)
    image.symbol.assert_any_call(38008, scalar.PUBLIC_KEY+"10from_bytes", 0x100E8E3E0)
    image.symbol.assert_any_call(38009, scalar.PUBLIC_KEY+"6verify", 0x100E8EC7C)
    for target, pc in ((obj, 0x166C), (image, 0x100E8E3E0)):
        target.text.assert_called_once_with(pc, 551)
        target.relocations.assert_called_once_with(pc, 551)
    changed = obj if file == "object" else image
    changed.text.return_value = code.linked[1:]
    with pytest.raises(ValueError, match="constructor text"):
        scalar.compare_constructor(obj, image, data.callers)
    changed.text.return_value = code.linked
    changed.relocations.return_value = [(42, 1)]
    with pytest.raises(ValueError, match="constructor relocation"):
        scalar.compare_constructor(obj, image, data.callers)


def test_decoder_reassembly(scalar, data, monkeypatch):
    code = data.callers.constructor
    asm = b"_probe:\n; InlineAsm Start\nstp x19, x20, [sp, #-16]!\n; InlineAsm End\nret\n"
    calls = []

    def build(args, *, input, capture_output, check):
        assert capture_output and check
        calls.append(args[0])
        if args[0] == "rustc":
            assert "--target=aarch64-apple-darwin" in args and "--emit=asm" in args
            assert b"macro source" in input and b"decoder source" in input
            assert b"kernel::edwards25519_decode(res, key)" in input
            return subprocess.CompletedProcess(args, 0, stdout=asm)
        assert args[:3] == ["clang", "-target", "arm64-apple-macos"]
        assert b"stp x19, x20" in input and b"_probe:" not in input and b"ret\n" not in input
        return subprocess.CompletedProcess(args, 0, stdout=b"assembled")

    obj = Mock()
    obj.sections = {scalar.TEXT: (0, 1968)}
    obj.text.return_value = code.original[15:507]
    obj.relocations.return_value = []
    monkeypatch.setattr(scalar.subprocess, "run", build)
    monkeypatch.setattr(scalar, "Mach", lambda raw, kind: obj if (raw, kind) == (b"assembled", 1) else None)
    inputs = {scalar.MACROS: "macro source", scalar.DECODE: "decoder source"}
    scalar.reassemble_decoder(inputs, code)
    assert calls == ["rustc", "clang"]
    obj.text.assert_called_once_with(0, 492)
    obj.relocations.assert_called_once_with(0, 492)
    obj.text.return_value = code.original[16:508]
    with pytest.raises(ValueError, match="decoder instructions"):
        scalar.reassemble_decoder(inputs, code)
    obj.text.return_value = code.original[15:507]
    obj.relocations.return_value = [(192, 1)]
    with pytest.raises(ValueError, match="decoder extent or relocations"):
        scalar.reassemble_decoder(inputs, code)
    obj.relocations.return_value = []
    obj.sections = {scalar.TEXT: (0, 1964)}
    with pytest.raises(ValueError, match="decoder extent or relocations"):
        scalar.reassemble_decoder(inputs, code)
    for asm in (b"", asm*2, b"; InlineAsm End\n; InlineAsm Start\n"):
        with pytest.raises(ValueError, match="assembly block"):
            scalar.reassemble_decoder(inputs, code)


@pytest.mark.parametrize(("before", "after", "reason"), [
    ("def canonicalEntry", "def rootEntry", "duplicate"),
    ("def strictEntry := 0x100a994e8", "def strictEntry := 0x100a994e8 + 4", "invalid literal"),
    ("0x100a99134", "0x100a99138", "validator extent or entry"),
    ("0x39407c09,", "", "validator extent or entry"),
    ("0xd65f03c0,0x00000000", "0xd65f03c0,0xd503201f", "changed validator"),
    ("0x9b097d4f", "0x9b097d4e", "changed validator"),
    ("0x54000420", "0x54000421", "changed validator"),  # same target, different condition
    ("0x9412540a", "0x9412540b", "validator call in validate"),
    ("0x97fffdf0", "0x97fffdf1", "validator call in strict"),
    ("0x94029539", "0x14029539", "validator branch in pow58"),
    ("0x36f804a8", "0x36f804c8", "validator branch in canonical"),
    ("0x54fff5c1", "0x54fff5e1", "validator branch in squareN"),
    ("0x1014dfb70", "0x1014dfb78", "validator literal target in preimage"),
    ("0x3dc05902", "0x3dc05922", "validator ADRP consumer"),
    ("0x912e6000", "0x916e6000", "validator ADRP consumer"),
    ("0x3dc3a901", "0x3dc3a501", "validator literal target in strict"),
    ("0x01,0x02,0x04", "0x01,0x02,0x05", "changed validator"),
    ("0x1d,0xfc,0x04", "0x1d,0xfc", "validator literal extent"),
])
def test_changed_guard(scalar, before, after, reason, monkeypatch):
    text = scalar.GUARD.read_text(encoding="utf-8")
    assert before in text
    altered = Mock()
    altered.read_text.return_value = text.replace(before, after, 1)
    monkeypatch.setattr(scalar, "GUARD", altered)
    with pytest.raises(ValueError, match=reason):
        scalar.check(scalar.capture(scalar.LINK.read_text(), scalar.WIDE.read_text(), scalar.AFFINE.read_text()))


def test_guard_boundaries(scalar, data):
    code = data.guard.code
    assert len(code) == 10 and sum(len(words) for _, words in code.values()) == 1313
    assert len(data.guard.constants) == 10 and sum(len(raw) for _, raw in data.guard.constants.values()) == 344
    assert code["fromBytes"][1][-5:] == [0xD65F03C0, 0, 0, 0, 0]
    for names, start, stop in [
        (("validate", "preimage", "strict", "canonical", "root"), 0x100A99134, 0x100A99D94),
        (("fromBytes", "pow58", "squareN", "toBytes"), 0x1007016DC, 0x100701CF8),
        (("product",), 0x1007A6D18, 0x1007A6F20),
    ]:
        for name in names:
            pc, words = code[name]
            assert pc == start
            start += 4*len(words)
        assert start == stop
    assert scalar.guard_references(*code["strict"]) == {
        60: 0x1014DFB98, 90: 0x1014DFBC0, 106: 0x1014DFBC0, 151: 0x1014DFBE8,
        166: 0x1014DCE90, 168: 0x1014DCEA0, 240: 0x1014DFC10,
    }
    with pytest.raises(ValueError, match="truncated validator ADRP"):
        scalar.guard_references(0, [0x90000000])


@pytest.mark.parametrize("diagnostics", [False, True])
def test_guard_edges(scalar, data, diagnostics):
    """Move each target by one immediate unit, including the negative loop offset."""
    program, layout = ((data.dalek, scalar.DIAGNOSTICS) if diagnostics else (data.guard, scalar.VALIDATOR))
    calls = branches = literals = 0
    for name, (pc, words) in program.code.items():
        def change(i, mask, reason):
            modified = words.copy()
            modified[i] ^= mask
            code = {**program.code, name: (pc, modified)}
            altered = replace(program, code=code)
            with pytest.raises(ValueError, match=f"{layout.label} {reason}"):
                if diagnostics:
                    scalar.check_dalek(altered, data.guard)
                else:
                    scalar.check_guard(altered)

        for sites in layout.calls.get(name, {}).values():
            for index in sites:
                change(index, 1, "call")
                calls += 1
        for index in layout.branches.get(name, {}):
            change(index, 1 if words[index] >> 26 == 5 else 32, "branch")
            branches += 1
        for index in scalar.guard_references(pc, words):
            change(index, 1 << 29, "literal target")
            change(index + 1, 1 << 10, "literal target")
            literals += 1
    assert (calls, branches, literals) == ((25, 2, 5) if diagnostics else (62, 27, 12))


@pytest.mark.parametrize("diagnostics", [False, True])
def test_live_guard(scalar, data, diagnostics):
    guard, layout = ((data.dalek, scalar.DIAGNOSTICS) if diagnostics else (data.guard, scalar.VALIDATOR))
    image = Mock()
    code = {(pc, len(words)): words for pc, words in guard.code.values()}
    constants = {(scalar.CONST, addr, len(raw)): raw for addr, raw in guard.constants.values()}
    image.text.side_effect = lambda *args: code[args]
    image.read.side_effect = lambda *args: constants[args]
    image.relocations.return_value = []
    scalar.compare_guard(image, guard, layout)
    if diagnostics:
        # Four noncontiguous functions with explicit successors and four external targets.
        assert image.symbol.call_count == 12
        symbols = [(38163, 0x100F2E1D8), (38551, 0x100F2E324), (38629, 0x100F2E768), (38630, 0x100F2E9E4),
                   (37760, 0x100F309C0), (19939, 0x100F309D4), (19945, 0x100F329DC), (19946, 0x100F32C70),
                   (19933, 0x100F28BC0), (39153, 0x100F2B198), (39401, 0x100F2B688), (38507, 0x100F332D4)]
    else:
        assert image.symbol.call_count == 15  # ten functions, three successors and two external targets
        image.symbol.assert_any_call(12241, scalar.CRYPTO+"10public_key8validate", 0x100A99134)
        image.symbol.assert_any_call(12242, scalar.STRICT+"17in_prime_preimage", 0x100A99244)
        image.symbol.assert_any_call(12243, scalar.STRICT+"18is_strict_encoding", 0x100A994E8)
        image.symbol.assert_any_call(6838, scalar.FIELD+"10from_bytes", 0x1007016DC)
        symbols = [(12246, 0x100A99D94), (6842, 0x100701CF8), (7487, 0x1007A6F20),
                   (38163, 0x100F2E1D8), (38629, 0x100F2E768)]
    for index, address in symbols:
        assert any(c.args[0] == index and c.args[2] == address for c in image.symbol.call_args_list)
    for key, words in code.items():
        code[key] = words[:-1]
        with pytest.raises(ValueError, match=f"linked {layout.label} text"):
            scalar.compare_guard(image, guard, layout)
        code[key] = words
        image.relocations.side_effect = lambda *args: [(args[0], 1)] if args == key else []
        with pytest.raises(ValueError, match=f"{layout.label} relocation"):
            scalar.compare_guard(image, guard, layout)
        image.relocations.side_effect = None
    for key, raw in constants.items():
        constants[key] = raw[:-1] + bytes([raw[-1] ^ 1])
        with pytest.raises(ValueError, match=f"linked {layout.label} literal"):
            scalar.compare_guard(image, guard, layout)
        constants[key] = raw


@pytest.mark.parametrize(("before", "after", "reason"), [
    ("def step1Entry", "def smallOrderEntry", "duplicate"),
    ("0x100f2e768", "0x100f2e768 + 4", "invalid literal"),
    ("0x100f2e1d8", "0x100f2e1dc", "Dalek entry for validator call to decompress"),
    ("0x100f2e768", "0x100f2e76c", "Dalek entry for validator call to smallOrder"),
    ("0x39003fe0,", "", "Dalek extent or entry for blackBox"),
    ("0xd104c3ff", "0xd10483ff", "changed Dalek"),
    ("0x34000828", "0x35000828", "changed Dalek"),  # same target, reversed sense
    ("0x940011f8", "0x940011f9", "Dalek call in decompress"),
    ("0x97fff203", "0x97fff204", "Dalek call in smallOrder"),
    ("0x97ffd7eb", "0x14000001", "Dalek branch in step1"),
    ("0x1015a23a0", "0x1015a2460", "Dalek literal target in smallOrder"),  # identical bytes
    ("0x3dc28120", "0x3dc28140", "ADRP consumer"),
    ("0x3dc28120", "0x3dc28520", "Dalek literal target in step1"),
    ("0xd0,0xfe,0xff", "0xd0,0xfe", "Dalek literal extent"),
    ("0xa3,0x78,0x59", "0xa3,0x78,0x58", "changed Dalek"),
])
def test_changed_dalek(scalar, before, after, reason, monkeypatch):
    text = scalar.DALEK.read_text(encoding="utf-8")
    assert before in text
    altered = Mock()
    altered.read_text.return_value = text.replace(before, after, 1)
    monkeypatch.setattr(scalar, "DALEK", altered)
    with pytest.raises(ValueError, match=reason):
        scalar.check(scalar.capture(scalar.LINK.read_text(), scalar.WIDE.read_text(), scalar.AFFINE.read_text()))


def test_dalek_boundaries(scalar, data):
    program = scalar.guard_program(scalar.DALEK.read_text(encoding="utf-8"), scalar.DIAGNOSTICS)
    assert data.dalek == program
    assert [len(words) for _, words in program.code.values()] == [83, 159, 5, 165]
    assert sum(len(raw) for _, raw in program.constants.values()) == 120
    assert scalar.destinations(*program.code["decompress"]) == {
        9: 0x100F329DC, 14: 0x100F309C0, 62: 0x100F2B688,
    }
    assert scalar.branches(program.code["decompress"][1]) == {11: 76, 75: 77}
    assert scalar.guard_references(*program.code["step1"]) == {
        127: 0x1015A2488, 133: 0x101227A00, 146: 0x1015A2460,
    }
    assert data.guard.constants["one"] == (0x101227A00, b"\x01" + bytes(15))
    shifted = {**data.guard.constants, "one": (0x101227A10, b"\x01" + bytes(15))}
    with pytest.raises(ValueError, match="Dalek literal target in step1"):
        scalar.check_dalek(program, replace(data.guard, constants=shifted))
    pc, words = data.guard.code["validate"]
    for site in (31, 54):
        modified = words.copy()
        modified[site] ^= 1
        code = {**data.guard.code, "validate": (pc, modified)}
        with pytest.raises(ValueError, match="Dalek entry for validator call"):
            scalar.check_dalek(program, replace(data.guard, code=code))
