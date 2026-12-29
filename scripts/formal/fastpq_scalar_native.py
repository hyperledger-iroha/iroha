#!/usr/bin/env python3
"""Compare Graviola's arm64 Ed25519 verification routine with its Lean capture.

--check validates the retained instructions, relocations and constant tables.
Add --target-dir DIR to compare the reviewed release-profile iroha_crypto test
binary and five Graviola archive members, check Cargo inputs and reassemble
the point decoder, reduction, negation and double-scalar routines. The comparison includes
the entire verifier, from the scalar gate to both exits, three SHA-512
callees and the public and native wrappers. The Iroha caller, strict key
validator and four Dalek diagnostic routines come from the executable. Instruction identity
alone does not establish arithmetic correctness.
The bzero and memcpy checks end at the executable's on-disk lazy bindings.
"""

from __future__ import annotations

import argparse
from ast import literal_eval
from dataclasses import dataclass
import hashlib
from pathlib import Path
import re
import shlex
import struct
import subprocess

from fastpq_permit_native import Mach, TOOLS, require

LINK = TOOLS / "FastpqScalarLink.lean"
WIDE = TOOLS / "FastpqWideLink.lean"
AFFINE = TOOLS / "FastpqAffineLink.lean"
GROUP = TOOLS / "FastpqGroupText.lean"
FRAME = TOOLS / "FastpqReturnFrame.lean"
POINT = TOOLS / "FastpqReturnPoint.lean"
BORROWED = TOOLS / "FastpqBorrowedLink.lean"
KEY = TOOLS / "FastpqKeyText.lean"
GUARD = TOOLS / "FastpqGuardText.lean"
DALEK = TOOLS / "FastpqGuardDalekText.lean"
ARCHIVE = "libgraviola-4ea5f51bd51f9c1b.rlib"
MEMBER = "graviola-4ea5f51bd51f9c1b.graviola.e6ec8c9f59416ea2-cgu.09.rcgu.o"
WRAPPER_MEMBER = MEMBER.replace(".09.", ".08.")
IMAGE = "iroha_crypto-e40a7aa1c3dfea8e"
DIGESTS = {
    ARCHIVE: "1bee2348ff3f9f25a6e2269d6495c984ae44d4531865d53db877afb8de531564",
    MEMBER: "663bc194566080dfed37e5b32f90a4728f7e843ab7e7688a71aa49e20963eca8",
    WRAPPER_MEMBER: "8d6e4ba48652b9626e61dde33efb563a8fad08a9cffdeb289e7b5c4d70b17c96",
    IMAGE: "7b0f5b930cd7dfac57c10de2a0b3bbb4a96b760668fd9087a7eb000743746036",
}
SPARSE = "867925f5604e8df29eb24f7c1d811b7d54014d0126abb486a477bfc3e723b29a"
VERIFY = "__RNvMs0_NtNtCsjPcASPCj4je_8graviola3mid7ed25519NtB5_12VerifyingKey6verify"
PUBLIC_KEY = "__RNvMNtNtCsjPcASPCj4je_8graviola4high7ed25519NtB2_19Ed25519VerifyingKey"
CRYPTO = "__RNvNtNtNtCsiZAuHWlefxi_12iroha_crypto9signature7ed25519"
VALIDATE = 0x100A99134
STRICT = CRYPTO + "12strict_point"
FIELD = "__RNvMNtNtNtNtCsiZAuHWlefxi_12iroha_crypto9signature7ed2551912strict_point5fieldNtB2_2Fp"
# nlist index, entry, word count through the next symbol, mangled name.
GUARD_CODE = {
    "validate": (12241, VALIDATE, 68, CRYPTO + "10public_key8validate"),
    "preimage": (12242, 0x100A99244, 169, STRICT + "17in_prime_preimage"),
    "strict": (12243, 0x100A994E8, 370, STRICT + "18is_strict_encoding"),
    "canonical": (12244, 0x100A99AB0, 77, STRICT + "21is_canonical_encoding"),
    "root": (12245, 0x100A99BE4, 108, STRICT + "4sqrt"),
    "fromBytes": (6838, 0x1007016DC, 59, FIELD + "10from_bytes"),
    "pow58": (6839, 0x1007017C8, 130, FIELD + "7pow_p58"),
    "squareN": (6840, 0x1007019D0, 97, FIELD + "8square_n"),
    "toBytes": (6841, 0x100701B54, 105, FIELD + "8to_bytes"),
    "product": (7486, 0x1007A6D18, 130,
                "__RNvXs3_NtNtNtNtCsiZAuHWlefxi_12iroha_crypto9signature7ed2551912strict_point"
                "5fieldNtB5_2FpNtNtNtCs3bJEMBXHbwl_4core3ops5arith3Mul3mul"),
}
# The ten routines occupy three disjoint intervals of __text.
GUARD_ENDS = {
    "root": (12246, "__RNvNtNtNtCsiZAuHWlefxi_12iroha_crypto9signature9secp256k110public_key5parse"),
    "toBytes": (6842, "__RNvMs0_NtCsiZAuHWlefxi_12iroha_crypto9signatureNtB5_9Signature10from_bytes"),
    "product": (7487, "__RNvXs4_NtCsiZAuHWlefxi_12iroha_crypto9signatureNtB5_9Signature"
                "NtNtCsdtwFusHmUs1_6norito4json15JsonDeserialize16json_deserialize"),
}
# Only the two calls on the rejection path leave the Iroha functions.
DALEK_CRATE = "CsbWLYktx3QJc_16curve25519_dalek"
DALEK_FIELD = DALEK_CRATE + "5fieldNtNtNtNtNtB7_7backend6serial3u645field14FieldElement51"
DALEK_CODE = {
    "decompress": (38163, 0x100F2E1D8, 83,
                   f"__RNvMs2_Nt{DALEK_CRATE}7edwardsNtB5_18CompressedEdwardsY10decompress"),
    "smallOrder": (38629, 0x100F2E768, 159,
                   f"__RNvMsx_Nt{DALEK_CRATE}7edwardsNtB5_12EdwardsPoint14is_small_order"),
    "blackBox": (37760, 0x100F309C0, 5, f"__RINvCs7z1I4rLa1Ul_6subtle9black_boxhE{DALEK_CRATE}"),
    "step1": (19945, 0x100F329DC, 165, f"__RNvNtNt{DALEK_CRATE}7edwards10decompress6step_1"),
}
GUARD_EXTERNAL = {
    name: (index, pc, symbol) for name, (index, pc, _, symbol) in DALEK_CODE.items()
    if name in ("decompress", "smallOrder")
}
DALEK_ENDS = {
    "decompress": (38551, f"__RNvMsg_Nt{DALEK_CRATE}7edwardsNtB5_12EdwardsPoint13to_montgomery"),
    "smallOrder": (38630, f"__RNvMsx_Nt{DALEK_CRATE}7edwardsNtB5_12EdwardsPoint15is_torsion_free"),
    "blackBox": (19939, f"__RNvMs2_NtNtNtNt{DALEK_CRATE}7backend6serial3u646scalarNtB5_8Scalar5214montgomery_mul"),
    "step1": (19946, f"__RNvXs1g_NtCs3bJEMBXHbwl_4core3fmtRAhj20_NtB6_5Debug3fmt{DALEK_CRATE}"),
}
DALEK_EXTERNAL = {
    "sqrtRatio": (19933, 0x100F28BC0, f"__RNvMs2_Nt{DALEK_FIELD}12sqrt_ratio_i"),
    "ctEq": (39153, 0x100F2B198, f"__RNvXs0_Nt{DALEK_FIELD}NtCs7z1I4rLa1Ul_6subtle14ConstantTimeEq5ct_eq"),
    "product": (39401, 0x100F2B688, f"__RNvXs5_NtNtNtNt{DALEK_CRATE}7backend6serial3u645field"
                "RNtB5_14FieldElement51NtNtNtCs3bJEMBXHbwl_4core3ops5arith3Mul3mul"),
    "double": (38507, 0x100F332D4, f"__RNvMsa_NtNtNt{DALEK_CRATE}7backend6serial12curve_models"
               "NtB5_15ProjectivePoint6double"),
}
DALEK_DATA = {
    "bias": (0x1015A22D0, 16), "unit": (0x1015A23A0, 32),
    "identity": (0x1015A2460, 32), "curve": (0x1015A2488, 40),
}
# Four functions in GuardDalekText order followed by the four new literals.
# step_1 also loads GuardText.one, which is covered by GUARD_DIGEST.
DALEK_DIGEST = "2d894a78aaa4efb63aad6bceb389d954abd1d050c3359de2f34ea4feda7e1e4c"
GUARD_DATA = {
    "weights": (0x101228160, 16), "one": (0x101227A00, 16), "negative": (0x1014DCE90, 32),
    "slope": (0x1014DFB48, 40), "unit": (0x1014DFB70, 40), "curve": (0x1014DFB98, 40),
    "zero": (0x1014DFBC0, 40), "difference": (0x1014DFBE8, 40), "coefficient": (0x1014DFC10, 40),
    "correction": (0x1014DFC58, 40),
}
# Executable text in GuardText order followed by the ten __const slices.
GUARD_DIGEST = "f1338d632bc142ad01c26e13ee331e54326eeecaa5f2e74c2913a8617ca7e71d"
FROM_BYTES = 0x100E8E3E0
KEY_SOURCE = 0x166C
KEY_WORDS = 551
KEY_DIGEST = "851a0b44b459bb8890af868444a9625b714bde1bf31225809ad51548d96ceebc"
DECODE_BEGIN, DECODE_END = 15, 507
NEXT_OBJECT = ("__RNvMs5_NtCs8Hh7wWMBHrQ_5alloc7raw_vecNtB5_11RawVecInner11finish_grow"
               "CsjPcASPCj4je_8graviola.llvm.3907955374513687561")
ORDER_SYMBOL = "l_anon.f2b67bb3e3bea32ac6b034074884b4e9.6"
ORDER = (2**252 + 27742317777372353535851937790883648493).to_bytes(32, "little")
TEXT = b"__TEXT", b"__text"
CONST = b"__TEXT", b"__const"
WORDS = 52
SETUP = 13
WIDE_WORDS = 89
WIDE_DIGEST = "d758372315b74bb022e89301ae9347bed2dd07501e2de1c2d49203ebd5eeee1d"
AFFINE_WORDS = 36
AFFINE_DIGEST = "3912bdd4c68e9dbd6fbdd095b7498a8bc6fb1bce8897c7b26f3bc4c36c55482e"
GROUP_WORDS = 5546
VERIFY_WORDS = 5822
VERIFY_OBJECT = "012ac1f9c2afaabc19542ea1033dec9f557c297798ae0f7935e9888e9ea69e5b"
VERIFY_LINKED = "f1aaad5103e4f6c2271027b0f277995f2c9861d35fcdd063d3161744080f4f7e"
GENERATOR = "edwards25519_scalarmuldouble_alt_constant"
GENERATOR_SYMBOL = f"__RNvNtNtNtCsjPcASPCj4je_8graviola3low7aarch6428edwards25519_scalarmuldouble41{GENERATOR}"
GENERATOR_DIGEST = "0f93491e50a22b898ee41d419ccac997cf7842bf7b37ed7087be3e1775904dff"
DOUBLE = "low/aarch64/edwards25519_scalarmuldouble.rs"
DECODE = "low/aarch64/edwards25519_decode.rs"
MACROS = "low/macros.rs"
NEGATION = "low/aarch64/bignum_neg_p25519.rs"
DEP_INFO = "graviola-4ea5f51bd51f9c1b.d"
KERNEL = "low/aarch64/bignum_mod_n25519.rs"
SOURCES = {
    "high/ed25519.rs": "d71d0e4db4b239e81f4742339bb59e8e82ab025f4d638df4b92e9832371d47b0",
    "error.rs": "e216c91c15c524c2e0c261f754aef18eabc590d89af766e77489663bdb4be9fc",
    "low/generic/blockwise.rs": "976dedf22bf826a062267391c5b8d7a928479287bf5b274c05bb6d53576dc2c8",
    "low/generic/sha512.rs": "cb920c09baee4356d8ff339f1f1c05ad375ebe50c8ffd458c090ea6f2d1d9f97",
    NEGATION: "1685d82e488b4288d2bee27ea816edd31d17d5e497d9f9507fc78cd80bf59eae",
    KERNEL: "959e3db8953512477b623a1d0ba1d78e4393cbdfbae2278bfa6f2cea8f4e2d70",
    DOUBLE: "f98cc9143c96d59bfe920186384112a8b8475e19035c428c1f3ada211fb1870e",
    DECODE: "cb9bf6e9496e511f1b76c26f582f19c5dd28e0b5a7410cac348785c073d0a1e3",
    MACROS: "98d1cca73ff533ebaad1d29114fd4a9daa7a06965227f40580e3943593581cd7",
    "low/aarch64/mod.rs": "6160dce66acf552fe40dceadd2909dcf8c2a92da88e3157c97647edb8517ace7",
    "low/mod.rs": "2412b2e3f4d0335279b10bd185b6092db36454c05cc91cc14c405a775acac22b",
    "mid/sha2.rs": "052b46d5a6929effca43b26f648b06a8aea1914e464b032602924cab84d0d8dc",
    "mid/ed25519.rs": "f66e8f9a46e044c1e323d74d427f8d906b0d60da8712928e8d9bc10fe245f590",
    "mid/util.rs": "ce0769a05f7f04fad987c66d5e23398e933c34adf50a6f9d9da42a0923824653",
}


@dataclass(frozen=True)
class Code:
    source: int
    entry: int
    original: list[int]
    linked: list[int]


HASH_PATHS = tuple(TOOLS / f"Fastpq{module}.lean" for module in (
    "ChallengeLink", "ContextLink", "ContextUpdate", "ContextPad", "CompressCode",
    "ContextStubs", "ImportLink"
))
MEMBERS = tuple(MEMBER.replace(".09.", f".{i:02}.") for i in (6, 12, 14))
DIGESTS.update({
    MEMBERS[0]: "0bbd60b7fe1b4441928dfb8dfdea6bd7fa03d430d06a9c5c0db934d84ba1c792",
    MEMBERS[1]: "6652e7b3bd2a1d1ccd7de7f1bee20b748f047316d9be393d02ff6914112c3f4a",
    MEMBERS[2]: "6a5dbde6baa3e04394cc9a7ffd1f663fe83c0bf95a67f1106759f55939b8945a",
})
# Object text followed by the exact Mach-O relocation rows.
OBJECT_DIGESTS = (
    "41ea21346d507ba7e5d378922033bd4590fb25f2f5d440db0521c04776035dcd",
    "8d75dd5e5d734b9df7786f2bddb3634b9736dcfc98babc3f6d286f8ed72e4445",
    "46a453691af9c7e54d3b79880a8adc4120c3a285bf02e0fce9dad398011fe083",
    "6736646f0fad4c0099c9e2e33cb65b11c541059b72dff66b832a15c6bbe03238",
)
UPDATE = "__RNvMs0_NtNtCsjPcASPCj4je_8graviola3mid4sha2NtB5_13Sha512Context6update"
GENERIC = "NtNtNtCsjPcASPCj4je_8graviola3low7generic"
PAD = f"__RNvM{GENERIC}9blockwiseINtB2_9BlockwiseKj80_E18md_pad_with_lengthB8_"
COMPRESS = f"__RNv{GENERIC}6sha51222sha512_compress_blocks"
TABLE = f"__RNv{GENERIC}6sha5121K"
FAILURE = "__RNvNtNtCs3bJEMBXHbwl_4core5slice5index16slice_index_fail"
LOCATION = "_anon.d614d46e56aab33a7563793820ad17b3.9"
MEMCPY, BZERO, MEMSET = 0x101146D1C, 0x101146B00, 0x101146D34
STUBS = b"__TEXT", b"__stubs"
HELPERS = b"__TEXT", b"__stub_helper"
LAZY = b"__DATA", b"__la_symbol_ptr"
GOT = b"__DATA_CONST", b"__got"
COMMON = 0x1011470B8
# Stub PC, nlist index, name, lazy pointer address, helper, lazy bind offset.
BINDINGS = (
    (BZERO, 39898, "_bzero", 0x1018A40D8, 0x101147214, 0x2A1),
    (MEMCPY, 39943, "_memcpy", 0x1018A4240, 0x101147430, 0x5AF),
)
FAIL_PC, SITE = 0x101146738, 0x1018997D8
# Object symbol index, linked symbol index, mangled name.
CALLEES = ((33, 38077, UPDATE), (31, 19311, PAD), (36, 19312, COMPRESS))


@dataclass(frozen=True)
class Routine:
    code: Code
    records: list[tuple[int, int]]


@dataclass(frozen=True)
class HashProgram:
    caller: Routine
    callees: tuple[Routine, ...]
    iv: int
    initial: bytes
    table: int
    constants: bytes
    stubs: tuple[bytes, ...]
    data: tuple[bytes, bytes, bytes]


@dataclass(frozen=True)
class GroupProgram:
    routine: Routine
    table: int
    constants: bytes
    exit: list[int]


@dataclass(frozen=True)
class Callers:
    entry: int
    borrowed: list[int]
    wrapper: Routine
    constructor: Code


@dataclass(frozen=True)
class GuardProgram:
    code: dict[str, tuple[int, list[int]]]
    constants: dict[str, tuple[int, bytes]]


@dataclass(frozen=True)
class GuardLayout:
    label: str
    code: dict[str, tuple[int, int, int, str]]
    constants: dict[str, tuple[int, int]]
    ends: dict[str, tuple[int, str]]
    external: dict[str, tuple[int, int, str]]
    branches: dict[str, dict[int, int]]
    calls: dict[str, dict[str, tuple[int, ...]]]
    digest: str


@dataclass(frozen=True)
class Capture:
    source: int
    entry: int
    target: int
    original: list[int]
    linked: list[int]
    records: list[tuple[int, int]]
    command: bytes
    constant: bytes
    wide: Code
    saved: Code
    affine: Code
    sha: HashProgram
    group: GroupProgram
    callers: Callers
    guard: GuardProgram
    dalek: GuardProgram

    def sparse(self) -> bytes:
        """Serialize the comparison fields. The other slices have separate pins."""
        body = struct.pack("<3Q108I", self.source, self.entry, self.target,
                           *self.original, *self.linked, *self.records[0], *self.records[1])
        return body + self.command + self.constant


def literals(text: str, fields: tuple[str, ...]) -> list:
    """Read literal tables and the S copy's fixed offset from the verification entry."""
    labels = re.findall(r"^[ \t]*def[ \t]+(" + "|".join(fields) + r")\b", text, re.M)
    require(tuple(labels) == fields, "missing, reordered or duplicate scalar declaration")

    def value(name: str):
        if name == "saveEntry":
            expr = r" := ScalarLink\.entry \+ ([0-9]+)"
        elif name.endswith(("Source", "Entry")) or name in ("source", "entry", "target", "iv", "update", "wrapper",
                                                "pad", "compressor", "table", "copyEntry",
                                                "dataBase", "zeroPC", "copyPC", "helper"):
            expr = r" := (0x[0-9a-f]+)"
        elif name in GUARD_DATA or name in DALEK_DATA:
            expr = r" : Bytes :=\s*(\[[\s0-9a-fx,]+\])"
        else:
            kind = r"\(Nat × Nat\)" if name.lower().endswith("records") else "Nat"
            if name in ("zeroBytes", "copyBytes"):
                kind = "UInt8"
            expr = r" : List " + kind + r" :=\s*(\[[\s0-9a-fx,()]+\])"
        match = re.search(r"^def " + name + expr + r"[ \t]*(?=\n+\S|\n*\Z)", text, re.M)
        require(match is not None, f"invalid literal for {name}")
        return literal_eval(match[1])

    return [value(name) for name in fields]


def guard_program(text: str, layout: GuardLayout) -> GuardProgram:
    """Read each linked address together with its Lean instruction or byte array."""
    names = (*layout.code, *layout.constants)
    fields = tuple(field for name in names for field in (name + "Entry", name))
    values = iter(literals(text, fields))
    code = {name: (next(values), next(values)) for name in layout.code}
    constants = {name: (next(values), bytes(next(values))) for name in layout.constants}
    return GuardProgram(code, constants)


def capture(text: str, reduction: str, affine: str) -> Capture:
    values = literals(text, ("source", "entry", "target", "object", "linked",
                             "records", "command", "constantBytes"))
    fields = ("source", "entry", "object", "text")
    wide = Code(*literals(reduction, fields))
    src, offset, words, *setup = literals(affine, ("saveSource", "saveEntry", "saved", *fields))
    saved = Code(src, values[1] + offset, words, words)
    sha = hash_program(*(p.read_text(encoding="utf-8") for p in HASH_PATHS))
    group = group_program(GROUP.read_text(encoding="utf-8"), FRAME.read_text(encoding="utf-8"),
                          POINT.read_text(encoding="utf-8"), values[4])
    pc, wrapper, borrowed, high, source, obj, rows = literals(
        BORROWED.read_text(encoding="utf-8"), ("entry", "wrapper", "borrowed", "high", "source", "object", "records")
    )
    start, key = literals(KEY.read_text(encoding="utf-8"), ("entry", "text"))
    # The decoder's calls are all local. The object has no relocation in this range.
    callers = Callers(pc, borrowed, Routine(Code(source, wrapper, obj, high), rows),
                      Code(KEY_SOURCE, start, key, key))
    guard = guard_program(GUARD.read_text(encoding="utf-8"), VALIDATOR)
    dalek = guard_program(DALEK.read_text(encoding="utf-8"), DIAGNOSTICS)
    return Capture(*values[:6], bytes(values[6]), bytes(values[7]), wide, saved, Code(*setup), sha, group,
                   callers, guard, dalek)


def branches(words: list[int]) -> dict[int, int]:
    """Decode all immediate B, B.cond and CBZ/CBNZ destinations in instruction units."""
    result = {}
    for pc, word in enumerate(words):
        if word >> 26 == 5:
            bits, delta = 26, word & 0x3FFFFFF
        elif word & 0xFF000010 == 0x54000000 or word & 0x7E000000 == 0x34000000:
            bits, delta = 19, (word >> 5) & 0x7FFFF
        else:
            continue
        result[pc] = pc + (delta - (1 << bits) if delta >> (bits - 1) else delta)
    return result


def check_wide(data: Capture) -> None:
    """Verify both copies of the unrelocated body and every local control transfer."""
    wide = data.wide
    require(wide.source == 0x5B20 and wide.source - data.source == wide.entry - data.entry
            and data.entry + 4*WORDS <= wide.entry and wide.entry + 4*WIDE_WORDS <= data.target,
            "wide placement or overlap")
    require(len(wide.original) == WIDE_WORDS and wide.original == wide.linked,
            "wide instructions or extent")
    require(branches(wide.linked) == {14: 76, 47: 73, 72: 48, 75: 89, 80: 73, 83: 73, 86: 73, 88: 73},
            "wrong wide branch target")
    require(hashlib.sha256(struct.pack("<89I", *wide.original)).hexdigest() == WIDE_DIGEST,
            "changed wide capture")


def check_affine(data: Capture) -> None:
    """Join the S copy and affine preparation to their exact predecessor intervals."""
    saved, affine = data.saved, data.affine
    require((saved.source, saved.entry) == (data.source + 4*WORDS, data.entry + 4*WORDS)
            and saved.entry + 8 <= data.wide.entry, "wrong scalar copy placement")
    require(saved.original == saved.linked == [0xAD4303E1, 0xAD0003E1], "wrong scalar copy")
    require(affine.source == data.wide.source + 4*WIDE_WORDS
            and affine.entry == data.wide.entry + 4*WIDE_WORDS
            and affine.source + 4*AFFINE_WORDS == 0x5D14
            and affine.entry + 4*AFFINE_WORDS <= data.target, "wrong affine placement")
    require(len(affine.original) == AFFINE_WORDS and affine.original == affine.linked,
            "affine instructions or extent")
    require(not branches(affine.linked), "unexpected affine branch")
    require(hashlib.sha256(struct.pack("<36I", *affine.original)).hexdigest() == AFFINE_DIGEST,
            "changed affine capture")


def group_program(group: str, frame: str, point: str, prefix: list[int]) -> GroupProgram:
    """Read the two lists of chunks in the order in which Lean flattens them."""
    entry, src, table, records, constants, end = literals(
        group, ("entry", "source", "table", "records", "constants", "exitCode")
    )
    names = [f"part{i}" for i in range((GROUP_WORDS+63)//64)]
    fields = names + ["object3", "object9"]
    require(re.findall(r"^[ \t]*def[ \t]+((?:part|object)\d+)\b", group, re.M) == fields,
            "missing, duplicate or reordered group chunk")
    chunks = {}
    for name, text in re.findall(
        r"^def ((?:part|object)\d+) : List Nat :=\s*(\[[\s0-9a-fx,]+\])[ \t]*(?=\n+\S|\n*\Z)",
        group, re.M
    ):
        words = literal_eval(text)
        require(len(words) == (GROUP_WORDS % 64 if name == names[-1] else 64),
                "wrong group chunk length")
        chunks[name] = words
    require(list(chunks) == fields, "nonliteral group chunk")
    lists = re.findall(r"^def (parts|object) : List \(List Nat\) :=\s*\[([\w,\s]+)\][ \t]*(?=\n+\S|\n*\Z)",
                       group, re.M)
    objects = [f"object{i}" if i in (3, 9) else name for i, name in enumerate(names)]
    require([(label, names_.replace(",", " ").split()) for label, names_ in lists] ==
            [("parts", names), ("object", objects)] and
            re.findall(r"^def text := (.+)$", group, re.M) == ["parts.flatten"],
            "wrong group flattening order")
    code = Code(src, entry, [w for name in objects for w in chunks[name]],
                [w for name in names for w in chunks[name]])
    prologue, push, pop, reject, restore = literals(frame, ("prologue", "push", "pop", "reject", "restore"))
    comparison, = literals(point, ("text",))
    require(prefix[:7] == prologue and code.linked[:6] == push and code.linked[2332:2338] == pop,
            "wrong verifier or group frame")
    require((end[:23], end[23:24], end[24:]) == (comparison, reject, restore),
            "wrong verifier comparison, rejection or restore")
    require(len(constants) == 96, "wrong generator table extent")
    return GroupProgram(Routine(code, records), table, struct.pack("<96Q", *constants), end)


def verifier(data: Capture) -> Routine:
    """Join the contiguous slices and the relocation rows in Mach-O file order."""
    group = data.group.routine
    sha = data.sha.caller
    slices = (data, data.saved, sha.code, data.wide, data.affine, group.code)
    code = Code(data.source, data.entry,
                [w for piece in slices for w in piece.original] + data.group.exit,
                [w for piece in slices for w in piece.linked] + data.group.exit)
    return Routine(code, group.records + sha.records + data.records)


def check_group(data: Capture) -> None:
    """Resolve both X14 page pairs, check the group control flow and bind the two exits."""
    group = data.group
    code = group.routine.code
    require(code.source == data.affine.source + 4*AFFINE_WORDS and
            code.entry == data.affine.entry + 4*AFFINE_WORDS and
            code.entry + 4*(GROUP_WORDS+31) == data.sha.callees[1].code.entry,
            "wrong double-scalar placement")
    require(group.table == data.sha.table + len(data.sha.constants) and
            hashlib.sha256(group.constants).hexdigest() == GENERATOR_DIGEST, "wrong generator table")
    require(len(code.original) == len(code.linked) == GROUP_WORDS and len(group.exit) == 31,
            "wrong group or return extent")
    require(group.routine.records ==
            [(code.source + 4*i, kind | 79) for i, kind in
             ((626, 0x4C000000), (625, 0x3D000000), (197, 0x4C000000), (196, 0x3D000000))],
            "wrong group relocation table")
    words = code.original.copy()
    for i in (196, 625):
        require(words[i:i+2] == [0x9000000E, 0x910001CE], "expected ADRP X14 and ADD X14, X14")
        pages = group.table//4096 - (code.entry+4*i)//4096
        require(0 <= pages < 2**20, "group page displacement out of range")
        words[i] |= (pages & 3) << 29 | (pages >> 2) << 5
        words[i+1] |= (group.table % 4096) << 10
    require(words == code.linked, "wrong group linked words")
    require(branches(words) == {1097: 613, 1146: 1413, 2023: 1147, 2337: GROUP_WORDS},
            "wrong group branch")
    # All fourteen BL sites target local subroutines at higher addresses.
    calls = {i: i+(w & 0x3FFFFFF) for i, w in enumerate(words) if w >> 26 == 0x25}
    require(calls == {171: 2338, 175: 3766, 178: 2338, 182: 3766, 185: 2338, 189: 3766, 192: 2338,
                      612: 4775, 616: 3099, 1082: 3099, 1086: 4775, 1089: 3099, 1092: 2338, 1096: 3766}
            and [i for i, w in enumerate(words) if w == 0xD65F03C0] == [3098, 3765, 4774, 5545],
            "wrong group call or return")
    require(branches(data.linked).get(51) == VERIFY_WORDS-8 and
            branches(group.exit) == {22: 24} and group.exit[-1] == 0xD65F03C0,
            "wrong verifier exit control flow")
    fn = verifier(data)
    blob = struct.pack(f"<{VERIFY_WORDS}I", *fn.code.original)
    rows = b"".join(struct.pack("<II", *row) for row in fn.records)
    require(hashlib.sha256(blob+rows).hexdigest() == VERIFY_OBJECT, "changed verifier object")
    require(hashlib.sha256(struct.pack(f"<{VERIFY_WORDS}I", *fn.code.linked)).hexdigest() ==
            VERIFY_LINKED, "changed verifier image")


def hash_program(call: str, bodies: str, update: str, pad: str, compress: str, stubs: str,
                 image: str) -> HashProgram:
    """Read the source and linked tables from the same modules used in Lean."""
    src, pc, iv, u, p, c, orig, linked, records, state = literals(
        call, ("source", "entry", "iv", "update", "pad", "compressor", "object",
               "text", "records", "ivBytes")
    )
    caller = Routine(Code(src, pc, orig, linked), records)
    up, ut, cp = literals(update, ("entry", "text", "copyEntry"))
    pp, pt = literals(pad, ("entry", "text"))
    cc, table, ct, const = literals(compress, ("entry", "table", "text", "constants"))
    require((u, p, c, cp) == (up, pp, cc, MEMCPY), "mismatched callee declarations")
    routines = []
    for prefix, entry, words in (("update", u, ut), ("pad", p, pt), ("compress", c, ct)):
        source, before, rows = literals(bodies, (prefix+"Source", prefix+"Object", prefix+"Records"))
        routines.append(Routine(Code(source, entry, before, words), rows))
    require(len(const) == 80, "wrong round table length")
    fields = ("bzero", "memcpy", "zeroHelper", "copyHelper", "common", "zeroRecord", "copyRecord")
    pieces = literals(stubs, fields)
    require(literals(stubs, ("dataBase", "zeroPC", "copyPC", "helper")) ==
            [0x1018A4000, BZERO, MEMCPY, COMMON], "mismatched stub addresses")
    imports = tuple(struct.pack(f"<{n}I", *ws)
                    for ws, n in zip(pieces[:5], (3, 3, 3, 3, 6), strict=True))
    header, zero, copy = literals(image, ("command", "zeroBytes", "copyBytes"))
    return HashProgram(caller, tuple(routines), iv, bytes(state), table, struct.pack("<80Q", *const),
                       imports + (bytes(pieces[5]), bytes(pieces[6])),
                       (bytes(header), bytes(zero), bytes(copy)))


def patch(routine: Routine, targets: dict[int, int]) -> list[int]:
    """Apply BRANCH26, PAGE21, and scalar or 16-byte PAGEOFF12 patches."""
    code = routine.code
    words = code.original.copy()
    seen = set()
    for position, flags in routine.records:
        delta = position - code.source
        require(0 <= delta < 4*len(words) and delta % 4 == 0 and delta not in seen,
                "invalid arm64 relocation position")
        seen.add(delta)
        symbol, kind = flags & 0xFFFFFF, flags >> 24
        require(symbol in targets, "unknown arm64 symbol")
        dst, pc = targets[symbol], code.entry + delta
        i = delta // 4
        if kind == 0x2D:
            require(words[i] == 0x94000000 and (dst-pc) % 4 == 0 and -2**27 <= dst-pc < 2**27,
                    "invalid arm64 BL")
            words[i] |= ((dst-pc)//4) % 2**26
        elif kind == 0x3D:
            pages = dst//4096 - pc//4096
            require(words[i] >> 5 == 0x90000000 >> 5 and 0 <= pages < 2**20, "invalid arm64 ADRP")
            words[i] |= (pages & 3) << 29 | (pages >> 2) << 5
        elif kind == 0x4C and words[i] in (0x3DC00100, 0x3DC00101):
            require(dst % 16 == 0, "unaligned arm64 literal")
            words[i] |= (dst % 4096 // 16) << 10
        elif kind == 0x4C and words[i] in (0x91000042, 0x91000063):
            words[i] |= (dst % 4096) << 10
        else:
            raise ValueError("unrecognized arm64 patch")
    return words


def destinations(pc: int, words: list[int]) -> dict[int, int]:
    """Resolve the signed 26-bit displacement at each BL relative to its own PC."""
    return {i: pc + 4*i + 4*((w + 2**25) % 2**26 - 2**25)
            for i, w in enumerate(words) if w >> 26 == 0x25}


def check_callers(data: Capture) -> None:
    """Check every caller BL including the backward call to Iroha's public-key validation."""
    call = data.callers
    code = call.wrapper.code
    require((call.entry, code.entry, code.source) == (0x100C5D188, 0x100E8EC7C, 0x28E0),
            "wrong caller placement")
    require(len(call.borrowed) == 66 and len(code.original) == len(code.linked) == 11,
            "wrong caller extent")
    require(call.wrapper.records == [(code.source+24, 0x2D00008D)], "wrong wrapper relocation")
    require(patch(call.wrapper, {141: data.entry}) == code.linked, "wrong wrapper linked words")

    require(destinations(code.entry, code.linked) == {6: data.entry} and
            destinations(call.entry, call.borrowed) == {13: VALIDATE, 36: FROM_BYTES, 60: code.entry},
            "wrong verification call destination")
    require(branches(code.linked) == {1: 9} and
            branches(call.borrowed) == {1: 46, 15: 40, 17: 39, 32: 39, 38: 48, 65: 40},
            "wrong verification caller branch")
    require(hashlib.sha256(struct.pack("<11I", *code.linked)).hexdigest() ==
            "9b6a9e0c6bebfb1cbc7fd2b01b3ddf6b55a6b3dee273efe8baf13bb8f56ace36", "changed public wrapper")
    require(hashlib.sha256(struct.pack("<66I", *call.borrowed)).hexdigest() ==
            "192f8e0bf063e0c267ad192a253d5d629b98919e0e8ba5fe8309e15f485e2199", "changed native caller")


def check_constructor(call: Callers) -> None:
    """Resolve the two local arithmetic helpers, the square loop and every exit."""
    code = call.constructor
    require((code.source, code.entry) == (KEY_SOURCE, FROM_BYTES), "wrong constructor placement")
    require(len(code.linked) == KEY_WORDS and code.original == code.linked and
            code.entry + 4*KEY_WORDS == call.wrapper.code.entry, "wrong constructor extent or text")
    require(branches(code.linked) == {8: 510, 320: 507, 494: 425, 507: 520, 509: 511, 550: 513},
            "wrong constructor branch")
    calls = {i: i + (w + 2**25) % 2**26 - 2**25
             for i, w in enumerate(code.linked) if w >> 26 == 0x25}
    # Words 138 to 234 alternate multiplies and repeated squarings.
    expected = {95: 422, 126: 321, 238: 321, 260: 321}
    expected.update({i: 321 if i % 8 == 2 else 422 for i in range(138, 235, 4)})
    require(calls == expected, "wrong constructor helper calls")
    require(hashlib.sha256(struct.pack(f"<{KEY_WORDS}I", *code.linked)).hexdigest() == KEY_DIGEST,
            "changed key constructor")


# Local branches use instruction indices. Calls cross the three code
# intervals, so each BL must land on the named callee's first word.
GUARD_BRANCHES = {
    "validate": {6: 9, 8: 64, 26: 59, 33: 61, 52: 63, 58: 64, 60: 64, 62: 64},
    "strict": {10: 362, 102: 361, 118: 361, 160: 361, 184: 361, 360: 362},
    "canonical": {35: 41, 38: 75, 39: 63, 40: 75, 41: 44, 43: 75, 62: 74, 73: 75},
    "root": {39: 91, 88: 97, 90: 103, 96: 102},
    "squareN": {88: 6},
}
GUARD_CALLS = {
    "validate": {"strict": (5,), "decompress": (31,), "canonical": (51,), "smallOrder": (54,)},
    "preimage": {"squareN": (39, 126, 142), "product": (72, 77, 81, 122, 130, 146),
                 "pow58": (138,), "toBytes": (149, 153)},
    "strict": {"canonical": (9,), "fromBytes": (18,), "squareN": (27, 239),
               "product": (64, 155, 179, 244, 293), "toBytes": (89, 93, 105, 109),
               "root": (158, 182), "preimage": (359,)},
    "root": {"pow58": (12,), "product": (16, 101), "squareN": (24,), "toBytes": (27, 30, 76, 79)},
    "pow58": {"squareN": (15, 23, 35, 48, 60, 72, 80, 92, 104, 112, 120),
              "product": (27, 31, 39, 52, 64, 76, 84, 96, 108, 116, 124)},
}
DALEK_BRANCHES = {"decompress": {11: 76, 75: 77}}
DALEK_CALLS = {
    "decompress": {"step1": (9,), "blackBox": (14,), "product": (62,)},
    "smallOrder": {"double": (23, 59, 94), "ctEq": (137, 149), "blackBox": (151,),
                   "product": (38, 42, 46, 73, 77, 81, 99, 103, 107, 111, 130, 134, 142, 146)},
    "step1": {"product": (131,), "sqrtRatio": (142,)},
}
VALIDATOR = GuardLayout("validator", GUARD_CODE, GUARD_DATA, GUARD_ENDS, GUARD_EXTERNAL,
                        GUARD_BRANCHES, GUARD_CALLS, GUARD_DIGEST)
DIAGNOSTICS = GuardLayout("Dalek", DALEK_CODE, DALEK_DATA, DALEK_ENDS, DALEK_EXTERNAL,
                          DALEK_BRANCHES, DALEK_CALLS, DALEK_DIGEST)


def guard_references(pc: int, words: list[int]) -> dict[int, int]:
    """Resolve ADRP followed by ADD X or LDR Q, including the scaled vector offset."""
    refs = {}
    for i, word in enumerate(words):
        if word & 0x9F000000 != 0x90000000:
            continue
        require(i + 1 < len(words), "truncated validator ADRP pair")
        use = words[i+1]
        op = use & 0xFFC00000
        require(op in (0x91000000, 0x3DC00000) and (use >> 5) & 31 == word & 31,
                "wrong validator ADRP consumer")
        pages = ((word >> 5) & 0x7FFFF) * 4 + ((word >> 29) & 3)
        page = (pc + 4*i) // 4096 + ((pages + 2**20) % 2**21 - 2**20)
        refs[i] = page * 4096 + ((use >> 10) & 4095) * (16 if op == 0x3DC00000 else 1)
    return refs


def check_guard(guard: GuardProgram) -> None:
    """Check every key-validation branch, helper call, constant address and captured byte."""
    ptr = {name: addr for name, (addr, _) in guard.constants.items()}
    check_guard_layout(guard, VALIDATOR, {
        "validate": {10: ptr["weights"]},
        "preimage": {73: ptr["slope"], 150: ptr["unit"]},
        "strict": {60: ptr["curve"], 90: ptr["zero"], 106: ptr["zero"], 151: ptr["difference"],
                   166: ptr["negative"], 168: ptr["negative"]+16, 240: ptr["coefficient"]},
        "canonical": {44: ptr["one"]},
        "root": {97: ptr["correction"]},
    })


def check_dalek(dalek: GuardProgram, guard: GuardProgram) -> None:
    """Tie the diagnostic entry points and shared vector literal to the validator."""
    calls = destinations(*guard.code["validate"])
    for name in GUARD_EXTERNAL:
        (site,) = GUARD_CALLS["validate"][name]
        require(dalek.code[name][0] == calls.get(site), f"wrong Dalek entry for validator call to {name}")
    ptr = {name: addr for name, (addr, _) in dalek.constants.items()}
    check_guard_layout(dalek, DIAGNOSTICS, {
        "decompress": {22: ptr["bias"]},
        "smallOrder": {116: ptr["unit"]},
        "step1": {127: ptr["curve"], 133: guard.constants["one"][0], 146: ptr["identity"]},
    })


def check_guard_layout(guard: GuardProgram, layout: GuardLayout, refs: dict[str, dict[int, int]]) -> None:
    """Resolve every branch, call and literal pair before checking the independent byte pin."""
    label = layout.label
    targets = {name: pc for name, (pc, _) in guard.code.items()}
    targets.update({name: pc for name, (_, pc, _) in layout.external.items()})
    digest = hashlib.sha256()
    for name, (_, entry, length, _) in layout.code.items():
        pc, words = guard.code[name]
        require((pc, len(words)) == (entry, length), f"wrong {label} extent or entry for {name}")
        # The common branch decoder handles B, B.cond and CBZ/CBNZ. The
        # strict and canonical encodings additionally test individual bits.
        edges = branches(words)
        edges.update({i: i + ((w >> 5) + 2**13) % 2**14 - 2**13
                      for i, w in enumerate(words) if w & 0x7E000000 == 0x36000000})
        require(edges == layout.branches.get(name, {}), f"wrong {label} branch in {name}")
        calls = destinations(pc, words)
        expected = {i: targets[callee] for callee, sites in layout.calls.get(name, {}).items() for i in sites}
        require(calls == expected, f"wrong {label} call in {name}")
        require(guard_references(pc, words) == refs.get(name, {}), f"wrong {label} literal target in {name}")
        digest.update(struct.pack(f"<{length}I", *words))
    for name, location in layout.constants.items():
        addr, raw = guard.constants[name]
        require((addr, len(raw)) == location, f"wrong {label} literal extent or address for {name}")
        digest.update(raw)
    require(digest.hexdigest() == layout.digest, f"changed {label} instructions or constants")


def check_hash(data: Capture) -> None:
    """Reproduce the 13 caller patches and all 15 callee patches in the retained files."""
    sha = data.sha
    call = sha.caller.code
    require(call.source == data.saved.source + 8 and call.entry == data.saved.entry + 8
            and call.source + 264 == data.wide.source and call.entry + 264 == data.wide.entry,
            "SHA-512 caller placement")
    require(sha.iv + 64 == data.target and len(sha.initial) == 64 and
            hashlib.sha256(sha.initial).hexdigest() ==
            "3b721fb05904288533a0c3f44162aa4631530bcfebd22c3e57dbc4994e38f83d", "wrong SHA-512 IV")
    require(sha.table == 0x101590700 and hashlib.sha256(sha.constants).hexdigest() ==
            "125cf2084d7eec18dc9795be4baa221655c0eabab89e90a74fb0370378a60293", "wrong round table")
    update, pad, compress = (fn.code.entry for fn in sha.callees)
    require((update, pad, compress) == (0x100E8E26C, 0x100E99CF4, 0x100E99F6C),
            "wrong SHA-512 routine address")
    targets = (
        {16+j: sha.iv+16*j for j in range(4)} | {72: pad, 73: update, 80: compress},
        {67: FAIL_PC, 69: compress, 72: SITE, 74: MEMCPY},
        {100: BZERO, 101: MEMCPY, 102: MEMSET},
        {23: sha.table},
    )
    for fn, dest, n, count, digest in zip((sha.caller, *sha.callees), targets, (66, 93, 139, 117),
                                          (13, 8, 5, 2), OBJECT_DIGESTS, strict=True):
        require(len(fn.code.original) == n and len(fn.records) == count, "wrong SHA-512 extent")
        require(patch(fn, dest) == fn.code.linked, "wrong SHA-512 linked words")
        blob = struct.pack(f"<{n}I", *fn.code.original) + b"".join(struct.pack("<II", *r) for r in fn.records)
        require(hashlib.sha256(blob).hexdigest() == digest, "changed SHA-512 object capture")
    caller = data.linked + data.saved.linked + call.linked + data.wide.linked + data.affine.linked
    require(hashlib.sha256(struct.pack("<245I", *caller)).hexdigest() ==
            "d21570bd81de021f8e0e252f723b5f0905fec49dccc53e877b05de88114707be", "changed verifier prefix")
    require(tuple(map(len, sha.stubs)) == (12, 12, 12, 12, 24, 14, 15) and
            hashlib.sha256(b"".join(sha.stubs)).hexdigest() ==
            "a6967c83550c770fea7db42ee5065addd49004173ed1832611d96252d9fc97ef",
            "changed lazy import capture")
    require(tuple(map(len, sha.data)) == (72, 8, 8) and hashlib.sha256(b"".join(sha.data)).hexdigest() ==
            "ee39ce12fcbd05902b86c4315cdab4c51fde35600725a056db611162088ce23d",
            "changed __DATA capture")


def lazy_stream(image: Mach) -> bytes:
    """Resolve segment 3, ordinal 1 and LC_DYLD_INFO_ONLY in the validated command list."""
    pos = 32
    segments, libraries, streams = [], [], []
    for _ in range(struct.unpack_from("<I", image.data, 16)[0]):
        cmd, size = struct.unpack_from("<II", image.data, pos)
        if cmd == 25:
            segments.append(struct.unpack_from("<16sQQQQII", image.data, pos+8))
        elif cmd in (12, 0x80000018, 0x8000001F, 0x20, 0x80000023):
            start = struct.unpack_from("<I", image.data, pos+8)[0]
            libraries.append(image.data[pos+start:pos+size].rstrip(b"\0"))
        elif cmd == 0x80000022:
            require(size == 48, "wrong dyld info size")
            streams.append(struct.unpack_from("<II", image.data, pos+32))
        pos += size
    require(segments[3] == (b"__DATA".ljust(16, b"\0"), 0x1018A4000, 0x80000, 0x18A4000,
                            0x14000, 3, 3), "wrong lazy data segment")
    require(libraries[0] == b"/usr/lib/libSystem.B.dylib", "unexpected lazy library")
    require(streams == [(25940776, 3176)], "wrong lazy bind stream")
    offset, length = streams[0]
    require(offset+length <= len(image.data), "truncated lazy bind stream")
    return image.data[offset:offset+length]


def indirect_pointer(image: Mach, section: tuple[bytes, bytes], address: int,
                     index: int, initial: int) -> None:
    """The pointer and its indirect nlist entry must agree on the imported symbol."""
    base, _, start, _, _, _, flags, first, _ = image.sections[section]
    require(flags & 255 == (7 if section == LAZY else 6) and start == base-2**32 and
            address % 8 == 0, "wrong pointer section")
    require(image.read(section, address, 8) == struct.pack("<Q", initial), "wrong initial pointer")
    slot = first+(address-base)//8
    require(image.indirect is not None and slot < image.nindirect and
            struct.unpack_from("<I", image.data, image.indirect+4*slot)[0] == index,
            "wrong pointer symbol")
    require(struct.unpack_from("<H", image.data, image.syms+16*index+6)[0] == 0x100,
            "wrong pointer library ordinal or flags")


def compare_stubs(image: Mach, pieces: tuple[bytes, ...]) -> None:
    """Follow the two X16 jumps, initial helpers and dyld lazy-bind records."""
    stream = lazy_stream(image)
    for section in (STUBS, HELPERS):
        base, _, start = image.sections[section][:3]
        require(start == base-2**32, "wrong stub mapping")
    for i, (pc, index, name, ptr, helper, off) in enumerate(BINDINGS):
        image.stub(pc, index)
        image.symbol(index, name, 0, 0)
        require(image.read(STUBS, pc, 12) == pieces[i], "wrong stub instructions")
        adrp, ldr, br = struct.unpack("<3I", pieces[i])
        require(adrp & 0x9F00001F == 0x90000010 and ldr & 0xFFC003FF == 0xF9400210 and
                br == 0xD61F0200, "wrong X16 stub")
        pages = ((adrp >> 29) & 3) | (((adrp >> 5) & 0x7FFFF) << 2)
        pages -= (pages >> 20) << 21
        require((pc//4096+pages)*4096 + ((ldr >> 10) & 4095)*8 == ptr, "wrong stub target")
        indirect_pointer(image, LAZY, ptr, index, helper)
        require(image.read(HELPERS, helper, 12) == pieces[2+i], "wrong stub helper")
        require(struct.unpack("<3I", pieces[2+i]) ==
                (0x18000050, 0x14000000 | ((COMMON-helper-4)//4 % 2**26), off), "wrong helper branch")
        record = pieces[5+i]
        require(stream[off:off+len(record)] == record, "wrong lazy bind record")
        require(record == bytes((0x73, 128 | (ptr & 127), (ptr-0x1018A4000)//128, 0x11, 0x40)) +
                name.encode("ascii") + b"\0\x90\0", "wrong lazy bind symbol or slot")
    require(image.read(HELPERS, COMMON, 24) == pieces[4], "wrong shared stub helper")
    require(image.read((b"__DATA", b"__data"), 0x1018B5C08, 8) == bytes(8), "wrong dyld private word")
    indirect_pointer(image, GOT, 0x1018A34D8, 40020, 0)
    image.symbol(40020, "dyld_stub_binder", 0, 0)


def compare_data(image: Mach, data: tuple[bytes, bytes, bytes]) -> None:
    """Compare the segment command and both helper pointers before rebasing."""
    require(image.data[0x418:0x460] == data[0], "wrong __DATA segment header")
    for raw, (_, _, name, ptr, helper, _) in zip(data[1:], BINDINGS, strict=True):
        require(image.read(LAZY, ptr, 8) == raw == struct.pack("<Q", helper),
                f"wrong {name} pointer bytes")


def compare_hash(obj: Mach, members: tuple[Mach, ...], image: Mach, sha: HashProgram) -> None:
    """Compare actual section bytes, definitions, imports, stubs and constant tables."""
    for index, name in ((72, PAD), (73, UPDATE), (80, COMPRESS)):
        obj.symbol(index, name, 0, 0)
    for i in range(4):
        obj.symbol(16+i, f"lCPI9_{i}", 0xBC00+16*i, 2)
    require(obj.read((b"__TEXT", b"__literal16"), 0xBC00, 64) == sha.initial, "wrong object IV")
    require(image.read(CONST, sha.iv, 64) == sha.initial, "wrong linked IV")
    for member, fn, (old, new, name) in zip(members, sha.callees, CALLEES, strict=True):
        member.symbol(old, name, fn.code.source)
        image.symbol(new, name, fn.code.entry)
    for member, fn in zip((obj, *members), (sha.caller, *sha.callees), strict=True):
        n = len(fn.code.original)
        require(member.text(fn.code.source, n) == fn.code.original, "wrong SHA-512 object text")
        require(member.relocations(fn.code.source, n) == fn.records, "wrong SHA-512 relocation table")
        require(image.text(fn.code.entry, n) == fn.code.linked, "wrong SHA-512 executable text")
        require(not image.relocations(fn.code.entry, n), "unresolved SHA-512 relocation")
    update, pad, compress = members
    for index, name in ((67, FAILURE), (69, COMPRESS), (72, LOCATION+".llvm.4484715997288027938"),
                        (74, "_memcpy")):
        update.symbol(index, name, 0, 0)
    image.symbol(38894, FAILURE, FAIL_PC)
    image.symbol(37352, LOCATION, SITE, 9)
    for i, name in enumerate(("_bzero", "_memcpy", "_memset")):
        pad.symbol(100+i, name, 0, 0)
    compare_data(image, sha.data)
    compare_stubs(image, sha.stubs)
    image.stub(MEMSET, 39945)
    image.symbol(39945, "_memset", 0, 0)
    compress.symbol(23, TABLE, 0xE90, 4)
    image.symbol(34560, TABLE, sha.table, 5)
    require(compress.read(CONST, 0xE90, 640) == sha.constants, "wrong object round table")
    require(image.read(CONST, sha.table, 640) == sha.constants, "wrong linked round table")


def compare_verifier(obj: Mach, tables: Mach, image: Mach, data: Capture) -> None:
    """Check the complete function up to the next symbol and its generator table."""
    fn = verifier(data)
    obj.symbol(37, NEXT_OBJECT, data.source + 4*VERIFY_WORDS)
    image.symbol(19311, PAD, data.entry + 4*VERIFY_WORDS)
    require(obj.text(data.source, VERIFY_WORDS) == fn.code.original, "wrong verifier object text")
    require(obj.relocations(data.source, VERIFY_WORDS) == fn.records, "wrong verifier relocation table")
    require(image.text(data.entry, VERIFY_WORDS) == fn.code.linked, "wrong verifier image text")
    require(not image.relocations(data.entry, VERIFY_WORDS), "unresolved verifier relocation")
    obj.symbol(79, GENERATOR_SYMBOL, 0, 0)
    tables.symbol(34, GENERATOR_SYMBOL, 0x1118, 4)
    image.symbol(34561, GENERATOR_SYMBOL, data.group.table, 5)
    require(tables.read(CONST, 0x1118, 768) == data.group.constants, "wrong object generator table")
    require(image.read(CONST, data.group.table, 768) == data.group.constants, "wrong image generator table")


def compare_callers(obj: Mach, image: Mach, data: Capture) -> None:
    """Verify the public wrapper object and both linked call sites and resolve all four names."""
    call = data.callers
    code = call.wrapper.code
    obj.symbol(100, PUBLIC_KEY+"6verify", code.source)
    obj.symbol(141, VERIFY, 0, 0)
    require(obj.text(code.source, 11) == code.original, "wrong wrapper object text")
    require(obj.relocations(code.source, 11) == call.wrapper.records, "wrong wrapper object relocation")
    image.symbol(16276, CRYPTO+"6native15verify_borrowed", call.entry)
    image.symbol(12241, CRYPTO+"10public_key8validate", VALIDATE)
    image.symbol(38008, PUBLIC_KEY+"10from_bytes", FROM_BYTES)
    image.symbol(38009, PUBLIC_KEY+"6verify", code.entry)
    image.symbol(19310, VERIFY, data.entry)
    for pc, words in ((call.entry, call.borrowed), (code.entry, code.linked)):
        require(image.text(pc, len(words)) == words, "wrong verification caller text")
        require(not image.relocations(pc, len(words)), "unresolved verification caller relocation")


def compare_constructor(obj: Mach, image: Mach, call: Callers) -> None:
    """Check from_bytes up to the next symbol in each file. The linker omits the DER helpers."""
    code = call.constructor
    obj.symbol(97, PUBLIC_KEY+"10from_bytes", code.source)
    obj.symbol(98, PUBLIC_KEY+"11to_spki_der", code.source + 4*KEY_WORDS)
    image.symbol(38008, PUBLIC_KEY+"10from_bytes", code.entry)
    image.symbol(38009, PUBLIC_KEY+"6verify", code.entry + 4*KEY_WORDS)
    for file, pc, words in ((obj, code.source, code.original), (image, code.entry, code.linked)):
        require(file.text(pc, KEY_WORDS) == words, "wrong constructor text")
        require(not file.relocations(pc, KEY_WORDS), "unexpected constructor relocation")


def compare_guard(image: Mach, guard: GuardProgram, layout: GuardLayout = VALIDATOR) -> None:
    """Check code extents, symbols, external targets and read-only literals in the linked image."""
    label = layout.label
    for name, (index, _, length, symbol) in layout.code.items():
        pc, words = guard.code[name]
        image.symbol(index, symbol, pc)
        if name in layout.ends:
            end_index, successor = layout.ends[name]
            image.symbol(end_index, successor, pc + 4*length)
        require(image.text(pc, length) == words, f"wrong linked {label} text for {name}")
        require(not image.relocations(pc, length), f"unexpected {label} relocation in {name}")
    for index, pc, symbol in layout.external.values():
        image.symbol(index, symbol, pc)
    for name, (addr, raw) in guard.constants.items():
        require(image.read(CONST, addr, len(raw)) == raw, f"wrong linked {label} literal for {name}")


def check(data: Capture) -> None:
    """Resolve the ORDER relocation pair, then check the remaining bodies and calls."""
    require(len(data.original) == len(data.linked) == WORDS, "wrong instruction extent")
    require(data.constant == ORDER, "incorrect Ed25519 ORDER")
    require(len(data.command) == 72, "wrong segment header extent")
    kind, length, name, vm, span, offset, size, limit, prot, count, flags = struct.unpack(
        "<II16sQQQQIIII", data.command
    )
    require((kind, name, count, flags) == (25, b"__TEXT".ljust(16, b"\0"), 8, 0)
            and length == 72 + 80*count, "wrong __TEXT command")
    require(offset == 0 and vm == 2**32 and size == span and span % 16384 == 0
            and (limit, prot) == (5, 5), "wrong __TEXT mapping or permissions")
    require(data.source % 4 == data.entry % 4 == data.target % 8 == 0
            and vm <= data.entry and data.entry + 4*WORDS <= data.target
            and data.target + len(ORDER) <= vm + span, "unaligned or unmapped scalar capture")

    # X3 points to ORDER. The object uses an external symbol reference
    # with a zero addend, even though the symbol itself is local.
    require(data.records == [(data.source + 56, 0x4C000014), (data.source + 52, 0x3D000014)],
            "wrong PAGEOFF12/PAGE21 relocation pair")
    words = data.original.copy()
    require(words[13:15] == [0x90000003, 0x91000063], "expected ADRP X3 and ADD X3, X3")
    pages = data.target // 4096 - (data.entry + 52) // 4096
    require(0 <= pages < 2**20, "PAGE21 out of range")
    words[13] |= (pages & 3) << 29 | (pages >> 2) << 5
    words[14] |= (data.target % 4096) << 10
    require(words == data.linked, "incorrect linked instructions")
    require(hashlib.sha256(data.sparse()).hexdigest() == SPARSE, "changed sparse capture")
    check_wide(data)
    check_affine(data)
    check_hash(data)
    check_group(data)
    check_callers(data)
    check_constructor(data.callers)
    check_guard(data.guard)
    check_dalek(data.dalek, data.guard)


def compare(obj: Mach, image: Mach, data: Capture) -> None:
    """Check nlist definitions, relocation records, section addresses and physical bytes."""
    require(list(obj.sections)[0] == TEXT and list(obj.sections)[3] == CONST,
            "wrong object section indices")
    obj.symbol(36, VERIFY, data.source)
    obj.symbol(20, ORDER_SYMBOL, 0xBD10, 4)
    image.symbol(19310, VERIFY, data.entry)
    require(obj.text(data.source, WORDS) == data.original, "wrong object instructions")
    require(obj.relocations(data.source, WORDS) == data.records, "wrong object relocations")
    require(image.text(data.entry, WORDS) == data.linked, "wrong linked instructions")
    require(not image.relocations(data.entry, WORDS), "unresolved instruction relocation")
    for name, code in (("scalar copy", data.saved), ("wide", data.wide), ("affine", data.affine)):
        for mach, pc, words in ((obj, code.source, code.original), (image, code.entry, code.linked)):
            require(mach.text(pc, len(words)) == words, f"wrong {name} instructions")
            require(not mach.relocations(pc, len(words)), f"unexpected {name} relocation")
    require(obj.read(CONST, 0xBD10, 32) == data.constant, "wrong object ORDER")
    require(image.read(CONST, data.target, 32) == data.constant, "wrong linked ORDER")
    require(image.text_command == data.command, "wrong linked segment")
    vm, span, offset, size = struct.unpack_from("<4Q", data.command, 24)
    require(offset + size <= len(image.data), "truncated __TEXT")
    # The local object label does not survive linking. Require an exact
    # correspondence between the two section reads and the segment map.
    for section, index in ((TEXT, 1), (CONST, 5)):
        require(list(image.sections)[index-1] == section, "wrong linked section index")
        address, extent, start = image.sections[section][:3]
        require(vm <= address and address + extent <= vm + span
                and start == offset + address - vm, "wrong linked section mapping")


def kernel_sources(deps: Path) -> dict[str, str]:
    """Find the pinned inputs in this particular archive's Cargo dependency rule."""
    info = (deps / DEP_INFO).read_text(encoding="utf-8")
    rules = [row.split(": ", 1)[1] for row in info.splitlines() if f"/{ARCHIVE}: " in row]
    require(len(rules) == 1, "missing or duplicate Graviola rlib dependency rule")
    files = [Path(s) for s in shlex.split(rules[0])]
    matches = [p for p in files if p.as_posix().endswith("/graviola-0.4.5/src/" + KERNEL)]
    require(len(matches) == 1, "missing or ambiguous Graviola reduction source")
    base = matches[0].parents[2]
    sources = {}
    for name, expected in SOURCES.items():
        path = base / name
        require(files.count(path) == 1, f"missing or duplicate {name} dependency")
        blob = path.read_bytes()
        require(hashlib.sha256(blob).hexdigest() == expected, f"unreviewed Graviola {name}")
        if name in (KERNEL, NEGATION, DOUBLE, DECODE, MACROS):
            sources[name] = blob.decode("utf-8")
    return sources


def expand_kernel(source: str) -> str:
    """Expand the pinned Q, Label, register and movbig invocations in source order."""
    registers = dict(re.findall(r'macro_rules! (\w+)\s*\{\s*\(\)\s*=>\s*\{\s*"(x\d+)"', source))
    body = source.split("core::arch::asm!(", 1)[1].split('inout("x0")', 1)[0]
    program = []
    labels = {"Before": "b", "After": "f", None: ""}
    for item in body.splitlines():
        row = item.partition("//")[0].strip()
        if not row:
            continue
        if row.startswith("movbig!("):
            match = re.fullmatch(r'movbig!\((n[01])!\(\)(?:, "#0x[0-9a-f]{4}"){4}\),', row)
            require(match is not None, "invalid movbig operands")
            reg = registers[match[1]]
            halves = re.findall(r"#[0-9a-fx]+", row)[::-1]
            program.append(f"movz {reg}, {halves[0]}")
            for i, half in enumerate(halves[1:], 1):
                program.append(f"movk {reg}, {half}, lsl #{16*i}")
            continue
        require(row.startswith("Q!(") and row.endswith("),"), "unexpected inline assembly item")
        expr = re.sub(r'Label!\("\w+", (\d+)(?:, (Before|After))?\)',
                      lambda m: f'"{m[1]}{labels[m[2]]}"', row[3:-2])
        expr = re.sub(r'(\w+)!\(\)', lambda m: f'"{registers[m[1]]}"', expr)
        require(re.fullmatch(r'(?:\s*"[^"]*")+\s*', expr) is not None, "unparsed Q expression")
        program.append("".join(re.findall(r'"([^"]*)"', expr)))
    return "\n".join(program) + "\n"


def reassemble(source: str, expected: list[int]) -> None:
    """Check the inline instructions with the arm64 Mach-O assembler."""
    asm = ".text\n.globl _kernel\n_kernel:\n" + expand_kernel(source)
    result = subprocess.run(["clang", "-target", "arm64-apple-macos", "-x", "assembler",
                             "-c", "-o", "-", "-"], input=asm.encode("ascii"),
                            capture_output=True, check=True)
    obj = Mach(result.stdout, 1)
    count = len(expected)
    require(obj.sections[TEXT][:2] == (0, 4*count) and not obj.relocations(0, count),
            "wrong reassembled extent or external relocations")
    require(obj.text(0, count) == expected, "inline assembly differs from release code")


def inline_body(sources: dict[str, str], module: str, probe: str) -> tuple[str, str]:
    """Expand one pinned Rust routine, excluding the probe's prologue and epilogue."""
    driver = (
        "mod low {\n#[macro_use] mod macros {\n" + sources[MACROS] +
        "\n}\nmod kernel {\n" + sources[module] + "\n}\n#[unsafe(no_mangle)]\n" + probe + "\n}\n")
    result = subprocess.run(["rustc", "--edition=2024", "--crate-type=lib", "--crate-name", "checkverify",
                             "--target=aarch64-apple-darwin", "-C", "opt-level=3", "--emit=asm",
                             "-o", "-", "-"], input=driver.encode(), capture_output=True, check=True)
    asm = result.stdout.decode("ascii")
    require(asm.count("; InlineAsm Start") == asm.count("; InlineAsm End") == 1,
            f"expected one inline assembly block in {module}")
    body, end, rest = asm.split("; InlineAsm Start")[1].partition("; InlineAsm End")
    require(bool(end), "reversed inline assembly block markers")
    return body, rest


def reassemble_decoder(sources: dict[str, str], code: Code) -> None:
    """Reassemble the decoder including its two local arithmetic routines."""
    body, _ = inline_body(sources, DECODE, """pub fn probe(res: &mut [u64; 8], key: &[u8; 32]) -> bool {
    kernel::edwards25519_decode(res, key)
}""")
    source = ".text\n.globl _kernel\n_kernel:\n" + body
    result = subprocess.run(["clang", "-target", "arm64-apple-macos", "-x", "assembler",
                             "-c", "-o", "-", "-"], input=source.encode("ascii"),
                            capture_output=True, check=True)
    obj = Mach(result.stdout, 1)
    n = DECODE_END - DECODE_BEGIN
    require(obj.sections[TEXT][:2] == (0, 4*n) and not obj.relocations(0, n),
            "wrong decoder extent or relocations")
    require(obj.text(0, n) == code.original[DECODE_BEGIN:DECODE_END],
            "reassembled decoder instructions differ")


def reassemble_group(sources: dict[str, str], group: GroupProgram) -> None:
    """Expand the pinned Rust macros and assemble only the inline body and its constant table."""
    body, rest = inline_body(sources, DOUBLE, """pub fn probe(
    res: &mut [u64; 8], k: &[u64; 4], p: &[u64; 8], s: &[u64; 4]
) {
    kernel::edwards25519_scalarmuldouble(res, k, p, s)
}""")
    constants = re.search(r"^\s*\.section\s+__TEXT,__const\s*$", rest, re.M)
    require(constants is not None, "missing generator constants section")
    table = rest[constants.start():]
    symbol = re.findall(rf"^(\w+41{GENERATOR}):$", table, re.M)
    require(len(symbol) == 1, "missing or ambiguous generator table symbol")
    source = ".text\n.globl _kernel\n_kernel:\n" + body + "\n" + table
    result = subprocess.run(["clang", "-target", "arm64-apple-macos", "-x", "assembler",
                             "-c", "-o", "-", "-"], input=source.encode("ascii"),
                            capture_output=True, check=True)
    obj = Mach(result.stdout, 1)
    code = group.routine.code
    require(obj.sections[TEXT][:2] == (0, 4*GROUP_WORDS) and
            obj.text(0, GROUP_WORDS) == code.original, "reassembled double-scalar instructions differ")
    start, size = obj.sections[CONST][:2]
    require(size == 768 and obj.read(CONST, start, size) == group.constants,
            "reassembled generator table differs")
    # The isolated object and the Graviola archive use different symbol numbers.
    rows = obj.relocations(0, GROUP_WORDS)
    require(len(rows) == 4, "wrong number of reassembled group relocations")
    index = rows[0][1] & 0xFFFFFF
    obj.symbol(index, symbol[0], start, 2)
    require(rows == [(pc-code.source, (flags & 0xFF000000) | index)
                     for pc, flags in group.routine.records], "reassembled group relocations differ")


def verify(target: Path, data: Capture) -> None:
    """Check the full release artifacts and compare the selected member and image."""
    deps = target / "release" / "deps"

    def pinned(name: str, blob: bytes) -> bytes:
        digest = hashlib.sha256(blob).hexdigest()
        require(digest == DIGESTS[name], f"unreviewed {name}")
        print(digest, name)
        return blob

    archive = deps / ARCHIVE
    pinned(ARCHIVE, archive.read_bytes())

    def member(name: str) -> Mach:
        result = subprocess.run(["ar", "-p", str(archive), name], capture_output=True, check=True)
        return Mach(pinned(name, result.stdout), 1)

    obj = member(MEMBER)
    image = Mach(pinned(IMAGE, (deps / IMAGE).read_bytes()), 2)
    compare(obj, image, data)
    members = tuple(map(member, MEMBERS))
    compare_hash(obj, members, image, data.sha)
    compare_verifier(obj, members[2], image, data)
    wrappers = member(WRAPPER_MEMBER)
    compare_callers(wrappers, image, data)
    compare_constructor(wrappers, image, data.callers)
    compare_guard(image, data.guard)
    compare_guard(image, data.dalek, DIAGNOSTICS)
    sources = kernel_sources(deps)
    reduction = data.wide.original[SETUP:]
    negation = data.affine.original[5:24]
    reassemble(sources[KERNEL], reduction)
    reassemble(sources[NEGATION], negation)
    reassemble_group(sources, data.group)
    reassemble_decoder(sources, data.callers.constructor)
    print(f"Matched {len(SOURCES)} pinned Graviola inputs and "
          f"{len(reduction)} + {len(negation)} reassembled words.")
    print("Matched 5546 reassembled group words, four table relocations and 96 generator constants.")
    print("Matched 492 reassembled decoder words in the 551-word key constructor, with no relocations.")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", required=True)
    parser.add_argument("--target-dir", type=Path)
    args = parser.parse_args()
    try:
        data = capture(*(p.read_text(encoding="utf-8") for p in (LINK, WIDE, AFFINE)))
        check(data)
        if args.target_dir is not None:
            verify(args.target_dir, data)
    except (ValueError, SyntaxError, KeyError, TypeError, IndexError, OSError,
            struct.error, subprocess.CalledProcessError) as exc:
        parser.error(str(exc))
    scope = "Graviola rlib members and release test executable" if args.target_dir else "retained capture only"
    print(f"FASTPQ arm64 Ed25519 prefix checked ({scope}, "
          "245 caller words, 349 callee words, 30 relocations, ORDER, IV, round table and two lazy imports)")
    print("Checked 5822 verifier words including 5546 group words and 31 exit words, "
          "34 relocations across the verifier and SHA-512 callees.")
    print("Checked 66 native caller words, 11 public wrapper words, four call destinations "
          "and 35 relocations in total.")
    print("Checked 551 key constructor words, 29 local helper calls and six branches.")
    print("Checked 1313 key validation words across ten functions, 62 calls, 27 branches and "
          "12 references to 344 constant bytes.")
    print("Checked 412 Dalek diagnostic words across four functions, 25 calls, two branches and "
          "five references to 120 new constant bytes and 16 shared bytes.")


if __name__ == "__main__":
    main()
