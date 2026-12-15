"""Check the normal MIR programs used by Core::signer_keys against their Lean operations.

Each table entry is a complete normal CFG with the compiler's checked operands and
successors. Closure identities are resolved from the matching method's ABI. The
spelling aliases below only shorten repeated iterator types and MIR terminators.
"""

import re

from isi_catalog import ROOT
from sumeragi_commit_height_ir import MACHINE
from sumeragi_reducer_mir import Unsupported, blocks, fields

OUTPUT = ROOT / "formal/lean/Sumeragi/CompiledSignerKeysProgram.lean"
TYPES = "crates/iroha_sumeragi/src/types.rs"
# Each location is bound to its very own closure body, even after line-number changes.
CLOSURES = {
    "select": (MACHINE, "signer_keys::{closure#0}"),
    "own": (MACHINE, "signer_keys::{closure#1}"),
    "member": (TYPES, "keys_of::{closure#0}"),
    "byte": (TYPES, "ones::{closure#0}"),
    "bit": (TYPES, "ones::{closure#0}::{closure#0}"),
    "index": (TYPES, "ones::{closure#0}::{closure#1}"),
}
METHODS = {
    "signer_keys": (MACHINE, "signer_keys", "&Core, _2: &Qc"),
    "config": (MACHINE, "config", "&Core, _2: u64"),
    "ready": (TYPES, "ready", "&ConfigSlot"),
    "keys_of": (TYPES, "keys_of", "&Committee, _2: &types::Bitmap"),
    "n": (TYPES, "n", "&Committee"),
    "get": (TYPES, "get", "&Committee, _2: u32"),
    "clone_key": (TYPES, "clone", "&types::PublicKey"),
    "well_formed": (TYPES, "is_well_formed", "&types::Bitmap, _2: usize"),
    "ones": (TYPES, "ones", "&types::Bitmap"),
}


def item(mir, path, name, args):
    prefix = (r"[\w:]*<impl at " + re.escape(path) + r":\d+:\d+: \d+:\d+>::") if path else ""
    pattern = r"^fn " + prefix + re.escape(name) + r"\(_1: " + args + r"\) -> ([^\n]+) \{$"
    matches = list(re.finditer(pattern, mir, re.M))
    if len(matches) != 1:
        raise Unsupported(f"expected one typed MIR item for {name}")
    start = matches[0]
    end = mir.find("\n}", start.end())
    if end < 0:
        raise Unsupported(f"unfinished MIR for {name}")
    return mir[start.start():end + 2], start


def normalize(raw, aliases):
    for source, alias in sorted(aliases.items(), key=lambda kv: -len(kv[0])):
        raw = raw.replace(source, alias)
    # Rustc's debug type spelling includes multiple re-exports for the same
    # primitive types. Keep those spellings intact apart from the exact aliases.
    return (raw.replace(" -> [return: ", " => ").replace(" -> [success: ", " success ")
            .replace(", unwind continue];", ";").replace("std::option::Option", "@Option")
            .replace("std::vec::Vec", "@Vec").replace("std::iter::Map", "@Map")
            .replace("std::ops::Range", "@Range"))


def programs(mir):
    items = {}
    aliases = {}
    for alias, (path, name) in CLOSURES.items():
        closure = r"(\{closure@" + re.escape(path) + r":\d+:\d+: \d+:\d+\})"
        abi = {"select": ("", "&HeightConfig"), "own": ("", "std::vec::Vec<&types::PublicKey>"),
               "member": ("&mut ", "u32"), "byte": ("&mut ", "(usize, &u8)"),
               "bit": ("&mut ", "&u32"), "index": ("&mut ", "u32")}[alias]
        raw, match = item(mir, path, name, abi[0] + closure + ", _2: " + re.escape(abi[1]))
        if match[1] in aliases:
            raise Unsupported("ambiguous closure source location")
        aliases[match[1]] = "@" + alias
        items[alias] = raw
    for alias, (path, name, abi) in METHODS.items():
        items[alias] = item(mir, path, name, re.escape(abi))[0]
    for name, abi in (("usize_of", "u32"), ("index_of", "usize")):
        items[name] = item(mir, None, name, abi)[0]
    # Resolve field numbers from named MIR constructors, independently of reads.
    layouts = {typ: fields(mir, typ) for typ in ("Core", "Qc", "HeightConfig", "Committee")}
    projected = {
        ("Core", "configs"): "((*_1).{}: std::collections::BTreeMap<u64, types::ConfigSlot>)",
        ("Qc", "height"): "((*_2).{}: u64)",
        ("Qc", "signers"): "((*_5).{}: types::Bitmap)",
        ("HeightConfig", "committee"): "((*_2).{}: types::Committee)",
        ("Committee", "members"): "((*_1).{}: std::vec::Vec<types::PublicKey>)",
    }
    for (typ, name), template in projected.items():
        aliases[template.format(layouts[typ][name])] = typ + "." + name
    result = {}
    for name, raw in items.items():
        # Preserve the ABI return type and every instruction in every normal block.
        ret = raw.splitlines()[0].split(") -> ", 1)[1].removesuffix(" {")
        graph = blocks(raw)
        result[name] = normalize(ret + "\n" + "\n".join(
            f"{key}: " + " ".join(body) for key, body in graph.items()), aliases)
    return result


def check(actual, expected):
    if actual.keys() != expected.keys():
        raise Unsupported("incomplete signer-key MIR")
    for name, program in actual.items():
        if program != expected[name]:
            raise Unsupported(f"unsupported normal MIR for signer selection: {name}")


# Audited normal instructions. The return type on the first line also binds the
# caller's iterator/closure instantiation to the body checked here.
EXPECTED = {
    "clone_key": """types::PublicKey
bb0: _3 = &((*_1).0: @Vec<u8>); _2 = <@Vec<u8> as Clone>::clone(copy _3) => bb1;
bb1: _0 = types::PublicKey(move _2); return;""",
    "select": """@Option<@Vec<&types::PublicKey>>
bb0: _3 = &HeightConfig.committee; _5 = no_retag copy (_1.0: &message::Qc); _4 = &Qc.signers; _0 = Committee::keys_of(move _3, copy _4) => bb1;
bb1: return;""",
    "own": """@Vec<types::PublicKey>
bb0: _4 = <@Vec<&types::PublicKey> as IntoIterator>::into_iter(copy _2) => bb1;
bb1: _3 = <std::vec::IntoIter<&types::PublicKey> as Iterator>::cloned::<'_, types::PublicKey>(move _4) => bb2;
bb2: _0 = <Cloned<std::vec::IntoIter<&types::PublicKey>> as Iterator>::collect::<@Vec<types::PublicKey>>(move _3) => bb3;
bb3: return;""",
    "member": """@Option<&types::PublicKey>
bb0: _3 = no_retag copy ((*_1).0: &types::Committee); _0 = Committee::get(copy _3, copy _2) => bb1;
bb1: return;""",
    "byte": """@Map<Filter<@Range<u32>, @bit>, @index>
bb0: _3 = copy (_2.0: usize); _4 = copy (_2.1: &u8); _6 = @Range::<u32> { start: const 0_u32, end: const 8_u32 }; _7 = @bit { byte: copy _4 }; _5 = <@Range<u32> as Iterator>::filter::<@bit>(move _6, move _7) => bb1;
bb1: _8 = @index { byte_index: copy _3 }; _0 = <Filter<@Range<u32>, @bit> as Iterator>::map::<u32, @index>(move _5, move _8) => bb2;
bb2: return;""",
    "bit": """bool
bb0: _5 = copy ((*_1).0: &u8); _4 = <&u8 as Shr<&u32>>::shr(move _5, copy _2) => bb1;
bb1: _3 = BitAnd(move _4, const 1_u8); _0 = Eq(move _3, const 1_u8); return;""",
    "index": """u32
bb0: _5 = copy ((*_1).0: usize); _6 = MulWithOverflow(copy _5, const 8_usize); assert(!move (_6.1: bool), "attempt to compute `{} * {}`, which would overflow", move _5, const 8_usize) success bb1;
bb1: _4 = move (_6.0: usize); _3 = index_of(move _4) => bb2;
bb2: _0 = core::num::<impl u32>::saturating_add(move _3, copy _2) => bb3;
bb3: return;""",
    "signer_keys": """@Vec<types::PublicKey>
bb0: _6 = copy Qc.height; _5 = Core::config(copy _1, move _6) => bb1;
bb1: _7 = @select { qc: copy _2 }; _4 = @Option::<&HeightConfig>::and_then::<@Vec<&types::PublicKey>, @select>(move _5, move _7) => bb2;
bb2: _3 = @Option::<@Vec<&types::PublicKey>>::map::<@Vec<types::PublicKey>, @own>(move _4, const ZeroSized: @own) => bb3;
bb3: _0 = @Option::<@Vec<types::PublicKey>>::unwrap_or_default(move _3) => bb4;
bb4: return;""",
    "config": """@Option<&HeightConfig>
bb0: _4 = &Core.configs; _5 = &_2; _3 = BTreeMap::<u64, ConfigSlot>::get::<u64>(move _4, copy _5) => bb1;
bb1: _0 = @Option::<&ConfigSlot>::and_then::<&HeightConfig, for<'a> fn(&'a ConfigSlot) -> @Option<&'a HeightConfig> {ConfigSlot::ready}>(move _3, ConfigSlot::ready) => bb2;
bb2: return;""",
    "ready": """@Option<&HeightConfig>
bb0: _2 = discriminant((*_1)); switchInt(move _2) -> [0: bb3, 1: bb2, otherwise: bb1];
bb1: unreachable;
bb2: _0 = @Option::<&HeightConfig>::None; goto -> bb4;
bb3: _3 = &(((*_1) as Ready).0: types::HeightConfig); _0 = @Option::<&HeightConfig>::Some(copy _3); goto -> bb4;
bb4: return;""",
    "keys_of": """@Option<@Vec<&types::PublicKey>>
bb0: _4 = Committee::n(copy _1) => bb1;
bb1: _3 = types::Bitmap::is_well_formed(copy _2, move _4) => bb2;
bb2: switchInt(move _3) -> [0: bb4, otherwise: bb3];
bb3: _6 = types::Bitmap::ones(copy _2) => bb5;
bb4: _0 = @Option::<@Vec<&types::PublicKey>>::None; goto -> bb7;
bb5: _7 = @member { self: copy _1 }; _5 = <FlatMap<Enumerate<std::slice::Iter<'_, u8>>, @Map<Filter<@Range<u32>, @bit>, @index>, @byte> as Iterator>::map::<@Option<&types::PublicKey>, @member>(move _6, move _7) => bb6;
bb6: _0 = <@Map<FlatMap<Enumerate<std::slice::Iter<'_, u8>>, @Map<Filter<@Range<u32>, @bit>, @index>, @byte>, @member> as Iterator>::collect::<@Option<@Vec<&types::PublicKey>>>(move _5) => bb7;
bb7: return;""",
    "n": """usize
bb0: _2 = &Committee.members; _0 = @Vec::<types::PublicKey>::len(move _2) => bb1;
bb1: return;""",
    "get": """@Option<&types::PublicKey>
bb0: _4 = &Committee.members; _3 = <@Vec<types::PublicKey> as Deref>::deref(move _4) => bb1;
bb1: _5 = usize_of(copy _2) => bb2;
bb2: _0 = core::slice::<impl [types::PublicKey]>::get::<usize>(copy _3, move _5) => bb3;
bb3: return;""",
    "well_formed": """bool
bb0: _5 = &((*_1).0: @Vec<u8>); _4 = @Vec::<u8>::len(move _5) => bb1;
bb1: _6 = core::num::<impl usize>::div_ceil(copy _2, const 8_usize) => bb2;
bb2: _3 = Ne(move _4, move _6); switchInt(move _3) -> [0: bb4, otherwise: bb3];
bb3: _0 = const false; goto -> bb13;
bb4: _9 = &((*_1).0: @Vec<u8>); _8 = <@Vec<u8> as Deref>::deref(move _9) => bb5;
bb5: _7 = core::slice::<impl [u8]>::last(copy _8) => bb6;
bb6: _10 = discriminant(_7); switchInt(move _10) -> [1: bb8, 0: bb7, otherwise: bb14];
bb7: _0 = const true; goto -> bb13;
bb8: _12 = &((_7 as Some).0: &u8); _13 = core::num::<impl usize>::is_multiple_of(copy _2, const 8_usize) => bb9;
bb9: switchInt(move _13) -> [0: bb10, otherwise: bb7];
bb10: _11 = copy ((_7 as Some).0: &u8); _16 = Eq(const 8_usize, const 0_usize); assert(!move _16, "attempt to calculate the remainder of `{}` with a divisor of zero", copy _2) success bb11;
bb11: _15 = Rem(copy _2, const 8_usize); _14 = <&u8 as Shr<usize>>::shr(copy _11, move _15) => bb12;
bb12: _0 = Eq(move _14, const 0_u8); goto -> bb13;
bb13: return;
bb14: unreachable;""",
    "ones": """FlatMap<Enumerate<std::slice::Iter<'_, u8>>, @Map<Filter<@Range<u32>, @bit>, @index>, @byte>
bb0: _5 = &((*_1).0: @Vec<u8>); _4 = <@Vec<u8> as Deref>::deref(move _5) => bb1;
bb1: _3 = core::slice::<impl [u8]>::iter(copy _4) => bb2;
bb2: _2 = <std::slice::Iter<'_, u8> as Iterator>::enumerate(move _3) => bb3;
bb3: _0 = <Enumerate<std::slice::Iter<'_, u8>> as Iterator>::flat_map::<@Map<Filter<@Range<u32>, @bit>, @index>, @byte>(move _2, const ZeroSized: @byte) => bb4;
bb4: return;""",
    "usize_of": """usize
bb0: _2 = <usize as TryFrom<u32>>::try_from(copy _1) => bb1;
bb1: _0 = std::result::Result::<usize, TryFromIntError>::unwrap_or(move _2, const core::num::<impl usize>::MAX) => bb2;
bb2: return;""",
    "index_of": """u32
bb0: _2 = <u32 as TryFrom<usize>>::try_from(copy _1) => bb1;
bb1: _0 = std::result::Result::<u32, TryFromIntError>::unwrap_or(move _2, const core::num::<impl u32>::MAX) => bb2;
bb2: return;""",
}


def generate(mir):
    check(programs(mir), EXPECTED)
    return """import Sumeragi.CertificateBitmap
import Sumeragi.CommitInstall

/-! Operations for the recognized normal MIR of Core::signer_keys, its iterator
closures, both index conversions and the configuration and committee lookups. -/
namespace Sumeragi.CompiledSignerKeys
open CertificateBitmap (Bytes)

inductive Slot where
  | ready (members : List Nat)
  | pendingBoundary

abbrev Window := UInt64 → Option Slot

def readyAt (window : Window) (height : UInt64) : Option (List Nat) :=
  (window height).bind fun | .ready members => some members | .pendingBoundary => none

def widthOK (n : Nat) (bs : Bytes) : Bool :=
  if bs.length != (n + 7) / 8 then false else
    match bs.getLast? with
    | none => true
    | some last => if n % 8 == 0 then true else last.toNat >>> (n % 8) == 0

def selectedBit (byte : UInt8) (i : Nat) : Bool := ((byte.toNat >>> i) &&& 1) == 1

def positions (bs : Bytes) : List Nat :=
  (List.range bs.length).flatMap fun j =>
    ((List.range 8).filter (selectedBit bs[j]!)).map fun bit =>
      min (2^32 - 1) (min (2^32 - 1) (j * 8) + bit)

def keysOf (members : List Nat) (bs : Bytes) : Option (List Nat) :=
  if widthOK members.length bs then (positions bs).mapM (fun i => members[i]?) else none

def run (window : Window) (height : UInt64) (bs : Bytes) : List Nat :=
  (((readyAt window height).bind (keysOf · bs)).map (List.map id)).getD []

end Sumeragi.CompiledSignerKeys
"""
