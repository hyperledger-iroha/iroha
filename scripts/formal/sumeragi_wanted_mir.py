"""Recognize the production MIR for Core::wanted_body_hash and its custody accessors.

Requires the pinned reducer MIR produced by sumeragi_reducer_refinement.py.
The generated decision keeps the original block-hash result, the height taken
from the want, both original-funded byte domains and the actual closure used by
Option::is_none_or. A source reads its configuration through SourceConfig, whose
plain and shared owners both yield the one stored value. Rust allocation pool
identity, shared-owner dereference, hash and equality operations retain their
primitive interpretations.
"""

import re
from pathlib import Path

from sumeragi_reducer_mir import Unsupported, blocks, fields
from sumeragi_signer_keys_mir import EXPECTED as SIGNER_PROGRAMS
from sumeragi_signer_keys_mir import item, normalize

OUTPUT = Path(__file__).resolve().parents[2] / "formal/lean/Sumeragi/CompiledWantedProgram.lean"
SYNC = "crates/iroha_sumeragi/src/machine/sync.rs"
MACHINE = "crates/iroha_sumeragi/src/machine/mod.rs"
CUSTODY = "crates/iroha_sumeragi/src/availability/artifact/custody.rs"
SHARED = "crates/iroha_sumeragi/src/bytes/shared.rs"
TYPES = "crates/iroha_sumeragi/src/types.rs"

METHODS = {
    "wanted": (SYNC, "wanted_body_hash", "&Core, _2: &AvailableBody"),
    "hash": (CUSTODY, "hash", "&AvailableBody<Source>, _2: &dyn crypto::Crypto"),
    "header": (CUSTODY, "header", "&AvailableBody<Source>"),
    "source": (CUSTODY, "source", "&AvailableBody<Source>"),
    "pool": (CUSTODY, "admitted_to", "&AvailableBody<Source>, _2: &AllocationBudget"),
    "bytes": (SHARED, "admitted_to", "&ByteSequence<SharedBytes<D>>, _2: &AllocationBudget"),
    "instance": (CUSTODY, "instance", "&AvailabilitySource"),
    "sourceConfig": (CUSTODY, "config", "&AvailabilitySource"),
    "sourceDeref": (CUSTODY, "deref", "&SourceConfig"),
    "config": (MACHINE, "config", "&Core, _2: u64"),
    "ready": (TYPES, "ready", "&ConfigSlot"),
}


def programs(mir):
    found = {alias: item(mir, path, name, re.escape(abi))[0] for alias, (path, name, abi) in METHODS.items()}
    closure = r"(\{closure@" + re.escape(SYNC) + r":\d+:\d+: \d+:\d+\})"
    found["different"], loc = item(
        mir, SYNC, "wanted_body_hash::{closure#0}", closure + ", _2: &HeightConfig"
    )
    # Compare MIR projections to the independent field names in named rustc
    # aggregate constructors, separately for each method/receiver.
    projections = {
        "wanted": [
            ("Core", "crypto", 1, "std::boxed::Box<dyn crypto::Crypto>"),
            ("Core", "wants", 1, "std::collections::BTreeMap<types::Hash32, machine::Want>"),
            ("Core", "body_budget", 1, "iroha_allocation::AllocationBudget"),
            ("Core", "instance", 1, "types::Hash32"),
            ("BlockHeader", "height", 13, "u64"),
            ("Want", "height", 10, "u64"),
        ],
        "hash": [("AvailableBody", "header", 1, "message::BlockHeader")],
        "header": [("AvailableBody", "header", 1, "message::BlockHeader")],
        "source": [("AvailableBody", "source", 1, "Source")],
        "pool": [
            (
                "AvailableBody",
                "frame",
                1,
                "bytes::ByteSequence<bytes::shared::SharedBytes<availability::artifact::AvailabilityDomain>>",
            ),
            (
                "AvailableBody",
                "payload",
                1,
                "bytes::ByteSequence<bytes::shared::SharedBytes<availability::artifact::PayloadDomain>>",
            ),
        ],
        "instance": [("AvailabilitySource", "instance", 1, "types::Hash32")],
        "sourceConfig": [("AvailabilitySource", "config", 1, "availability::artifact::custody::SourceConfig")],
        "config": [("Core", "configs", 1, "std::collections::BTreeMap<u64, types::ConfigSlot>")],
    }
    layouts = {
        typ: fields(mir, typ) for typ in {typ for rows in projections.values() for typ, _, _, _ in rows}
    }
    result = {}
    for name, raw in found.items():
        aliases = {loc[1]: "@different"}
        for typ, field, reg, ty in projections.get(name, []):
            aliases[f"((*_{reg}).{layouts[typ][field]}: {ty})"] = f"{typ}.{field}"
        ret = raw.splitlines()[0].split(") -> ", 1)[1].removesuffix(" {")
        result[name] = normalize(
            ret + "\n" + "\n".join(f"{bb}: " + " ".join(body) for bb, body in blocks(raw).items()), aliases
        )
    return result


# Complete normal basic blocks for the original typed bodies. The three
# comparison operators are translated below. All other changes require review.
EXPECTED = {
    "wanted": """@Option<Hash32>
bb0: _26 = no_retag copy Core.crypto; _27 = copy (_26.0: std::ptr::Unique<dyn crypto::Crypto>) as *const dyn crypto::Crypto (BoxDerefTransmute); _4 = &(*_27); _3 = AvailableBody::hash(copy _2, copy _4) => bb1;
bb1: _7 = &Core.wants; _8 = &_3; _6 = BTreeMap::<Hash32, Want>::get::<Hash32>(move _7, copy _8) => bb2;
bb2: _5 = <@Option<&Want> as Try>::branch(move _6) => bb3;
bb3: _9 = discriminant(_5); switchInt(move _9) -> [0: bb5, 1: bb6, otherwise: bb4];
bb4: unreachable;
bb5: _10 = copy ((_5 as Continue).0: &machine::Want); _13 = AvailableBody::header(copy _2) => bb7;
bb6: _0 = <@Option<Hash32> as FromResidual<@Option<Infallible>>>::from_residual(const @Option::<Infallible>::None) => bb19;
bb7: _12 = copy BlockHeader.height; _14 = copy Want.height; _11 = @height(move _12, move _14); switchInt(move _11) -> [0: bb8, otherwise: bb17];
bb8: _16 = &Core.body_budget; _15 = AvailableBody::admitted_to(copy _2, copy _16) => bb9;
bb9: switchInt(move _15) -> [0: bb17, otherwise: bb10];
bb10: _20 = AvailableBody::source(copy _2) => bb11;
bb11: _19 = AvailabilitySource::instance(copy _20) => bb12;
bb12: _18 = &_19; _21 = &Core.instance; _17 = <Hash32 as PartialEq>::@instance(move _18, move _21) => bb13;
bb13: switchInt(move _17) -> [0: bb14, otherwise: bb17];
bb14: _24 = copy Want.height; _23 = Core::config(copy _1, move _24) => bb15;
bb15: _25 = @different { block: copy _2 }; _22 = @Option::<&HeightConfig>::is_none_or::<@different>(move _23, move _25) => bb16;
bb16: switchInt(move _22) -> [0: bb18, otherwise: bb17];
bb17: _0 = @Option::<Hash32>::None; goto -> bb19;
bb18: _0 = @Option::<Hash32>::Some(copy _3); goto -> bb19;
bb19: return;""",
    "hash": """Hash32
bb0: _3 = &AvailableBody.header; _0 = BlockHeader::hash(move _3, copy _2) => bb1;
bb1: return;""",
    "header": """&BlockHeader
bb0: _0 = &AvailableBody.header; return;""",
    "source": """&AvailabilitySource
bb0: _2 = &AvailableBody.source; _0 = <Source as Borrow<AvailabilitySource>>::borrow(move _2) => bb1;
bb1: return;""",
    "pool": """bool
bb0: _4 = &AvailableBody.frame; _3 = bytes::shared::<impl ByteSequence<SharedBytes<AvailabilityDomain>>>::admitted_to(move _4, copy _2) => bb1;
bb1: switchInt(move _3) -> [0: bb3, otherwise: bb2];
bb2: _5 = &AvailableBody.payload; _0 = bytes::shared::<impl ByteSequence<SharedBytes<PayloadDomain>>>::admitted_to(move _5, copy _2) => bb4;
bb3: _0 = const false; goto -> bb4;
bb4: return;""",
    "bytes": """bool
bb0: _3 = &(((*_1).0: bytes::shared::SharedBytes<D>).0: bytes::shared::Owner<1>); _4 = discriminant((*_3)); switchInt(move _4) -> [0: bb3, 1: bb2, otherwise: bb1];
bb1: unreachable;
bb2: _5 = &(((*_3) as Admitted).0: iroha_allocation::ChargedShared<iroha_allocation::ChargedBuffer<u8>>); _0 = ChargedShared::<ChargedBuffer<u8>>::belongs_to(copy _5, copy _2) => bb4;
bb3: _0 = const false; goto -> bb4;
bb4: return;""",
    "instance": """Hash32
bb0: _0 = copy AvailabilitySource.instance; return;""",
    "sourceConfig": """&HeightConfig
bb0: _2 = &AvailabilitySource.config; _0 = <SourceConfig as Deref>::deref(copy _2) => bb1;
bb1: return;""",
    "sourceDeref": """&HeightConfig
bb0: _3 = &((*_1).0: availability::artifact::custody::ConfigOwner); _4 = discriminant((*_3)); switchInt(move _4) -> [0: bb3, 1: bb2, otherwise: bb1];
bb1: unreachable;
bb2: _6 = &(((*_3) as Shared).0: iroha_allocation::shared::ErasedShared<types::HeightConfig>); _7 = <ErasedShared<HeightConfig> as Deref>::deref(copy _6) => bb4;
bb3: _5 = &(((*_3) as Owned).0: types::HeightConfig); _2 = copy _5; goto -> bb5;
bb4: _2 = copy _7; goto -> bb5;
bb5: _0 = copy _2; return;""",
    "config": SIGNER_PROGRAMS["config"],
    "ready": SIGNER_PROGRAMS["ready"],
    "different": """bool
bb0: _7 = no_retag copy (_1.0: &availability::artifact::custody::AvailableBody); _5 = AvailableBody::source(copy _7) => bb1;
bb1: _4 = AvailabilitySource::config(copy _5) => bb2;
bb2: _3 = &_4; _6 = &_2; _0 = <&HeightConfig as PartialEq>::@config(move _3, move _6) => bb3;
bb3: return;""",
}


def translate(actual):
    if actual.keys() != EXPECTED.keys():
        raise Unsupported("incomplete wanted body compilation")
    normalized = actual.copy()
    operators = {}
    for name, owner, pattern in (
        ("height", "wanted", r"(Eq|Ne)(?=\(move _12, move _14\))"),
        ("instance", "wanted", r"(?<=<Hash32 as PartialEq>::)(eq|ne)(?=\(move _18, move _21\))"),
        ("config", "different", r"(?<=<&HeightConfig as PartialEq>::)(eq|ne)(?=\(move _3, move _6\))"),
    ):
        matches = list(re.finditer(pattern, normalized[owner]))
        if len(matches) != 1:
            raise Unsupported(f"unsupported {name} comparison in wanted_body_hash")
        operators[name] = "!=" if matches[0][1].lower() == "ne" else "=="
        normalized[owner] = re.sub(pattern, "@" + name, normalized[owner])
    for name, expected in EXPECTED.items():
        if normalized[name] != expected:
            raise Unsupported(f"unreviewed production body admission MIR: {name}")
    return f"""import Sumeragi.DelayedApply

/-! Generated from Core::wanted_body_hash, its is_none_or closure, and the
production body, allocation-owner and active-config accessors. A pool id is
present exactly for charged shared custody. The projected header hash is the
result of hashing that header with the Core's crypto implementation. -/
namespace Sumeragi.CompiledWanted

def funded (pool : Nat) : Option Nat → Bool
  | none => false
  | some owner => owner == pool

def key (a : DelayedApply.Authority) (w : DelayedApply.Wants) (p : KuraAppend.Body) : Option Nat :=
  let bh := p.header.hash
  match w bh with
  | none => none
  | some height =>
    if p.header.height {operators["height"]} height then none
    else if !(funded a.pool p.availabilityPool && funded a.pool p.payloadPool) then none
    else if p.source.instanceId {operators["instance"]} a.instanceId then none
    else
      match a.config height with
      | none => none
      | some current => if p.source.config {operators["config"]} current then none else some bh

end Sumeragi.CompiledWanted
"""


def generate(mir):
    return translate(programs(mir))
