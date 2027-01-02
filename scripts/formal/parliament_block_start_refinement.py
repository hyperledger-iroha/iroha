#!/usr/bin/env python3
"""Check the State block-start routes, header observations and storage refusal propagation."""
import argparse
import hashlib
from pathlib import Path

from parliament_activation_rust import capture
from sumeragi_rust_source import _declaration, _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/BlockStartSource.lean"
STATE = "crates/iroha_core/src/state.rs"
BUILD = "crates/iroha_core/src/state/state_block_construction.rs"
SIGNED = "crates/iroha_core/src/state/recorded_carrier_scope.rs"
ERROR = "crates/iroha_core/src/state/block_hashes_admission.rs"
HEADER = "crates/iroha_data_model/src/block/header.rs"
BLOCK = "crates/iroha_data_model/src/block/mod.rs"
PEER = "crates/iroha_model_base/src/peer.rs"
CHANGE_SET = "crates/iroha_core/src/runtime/change_set.rs"
LARGE = '''#[expect(clippy::large_types_passed_by_value,
    reason = "the acquired block owns the supplied header independently of its caller")] '''
STAGED = "#[allow(clippy::too_many_lines)] " + LARGE
ITEMS = {
    "ordinary": (STATE, "State", "pub fn try_block(&self, curr_block: BlockHeader,"),
    "pristine": (STATE, "State", LARGE + "pub(crate) fn block_with_pristine_stage<"),
    "owned": (STATE, "State", STAGED + "fn block_with_owned_start_stages<"),
    "carrier": (SIGNED, "State", "pub(crate) fn block_with_recorded_pristine_carrier_stage<"),
    "start": (STATE, "State", STAGED + "fn block_with_owned_start_stages_with_carrier<"),
    "construct": (BUILD, "State", LARGE + "pub(super) fn construct_acquired_block<"),
    "phase": (STATE, "State", "#[inline(never)] fn apply_block_start_world_transitions<"),
    "millis": (HEADER, "BlockHeader", "pub const fn creation_time("),
    "header": (BLOCK, "SignedBlock", "#[inline] pub fn header("),
    "key": (PEER, "PeerId", "#[inline] pub fn public_key("),
    "tx_height": (STATE, "StateTransaction<'_, '_>", "#[inline] pub fn block_height("),
    "authority": (CHANGE_SET, None, "pub(crate) fn activation_committee("),
    "error": (ERROR, None, "#[derive(Debug, thiserror::Error)] pub enum StateBlockStartError<"),
}

# Each small, balanced fragment below is checked with a Rust token matcher. All
# surrounding tokens in each owner are separately pinned. This preserves nesting,
# control flow, original receiver, mutation order and error mapping across opaque
# phases without a second copy of hundreds of lines of unrelated State transitions.
FRAGMENTS = {
    "ordinary": [("self.block_with_pristine_stage(curr_block,", "})",
        """self.block_with_pristine_stage(curr_block, |block| {
            crate::smartcontracts::ivm::active_host_abi_hashes(&block.world).map(|_| ())
        })""")],
    "pristine": [("self.block_with_owned_start_stages(curr_block,", ".map(|(block, ())| *block)",
        "self.block_with_owned_start_stages(curr_block, stage, |_, ()| Ok(())).map(|(block, ())| *block)")],
    "owned": [("self.block_with_owned_start_stages_with_carrier(", "after_start)",
        "self.block_with_owned_start_stages_with_carrier(curr_block, None, before_start, after_start)")],
    "carrier": [("self.block_with_owned_start_stages_with_carrier(", "|_, guard| Ok(guard),\n        )",
        """self.block_with_owned_start_stages_with_carrier(carrier.header(), Some(carrier), |block| {
            let guard = witness::begin_exec_witness_capture().map_err(&recording_error)?;
            block.bind_original_execution_recorder().map_err(&recording_error)?;
            stage(block)?; Ok(guard)
        }, |_, guard| Ok(guard),)""")],
    "start": [
        ("let acquired = self.acquire_canonical_runtime_block(", "curr_block, Box::new);",
         """let acquired = self.acquire_canonical_runtime_block(false)?;
            let mut sb = self.construct_acquired_block(acquired, curr_block, Box::new);"""),
        ("let now_h = ", ";", "let now_h = sb._curr_block.height().get();"),
        ("governance_start::run(&mut sb,", "})?;",
         "governance_start::run(&mut sb, |sb| { Self::apply_block_start_parliament_enactments(sb, now_h) })?;"),
        ("Self::apply_block_start_world_transitions(", ";",
         "Self::apply_block_start_world_transitions(&mut sb, now_h, current_slot)?;"),
        ("sb.start_of_block_effects_applied = ", "Ok((sb, result))",
         """sb.start_of_block_effects_applied = true; sb.capture_execution_output_capacity();
            let result = after_start(&mut sb, continuation).map_err(StateBlockStartError::Stage)?;
            Ok((sb, result))"""),
    ],
    "construct": [
        ("commit_topology: block_field::BlockField::new(", "),",
         "commit_topology: block_field::BlockField::new(commit_topology),"),
        ("_curr_block: curr_block", ",", "_curr_block: curr_block,"),
    ],
    "phase": [
        # None keeps the committed World data space catalog. The lane map is
        # still selected at the original block height before opening the child.
        ("let sb = sb.fields.as_mut()", "current_slot,\n            axt_lane_map,\n        )?;",
         """let sb = sb.fields.as_mut().expect("original executing State");
            let transitions = collect_confidential_transitions(&sb.world, now_h);
            let axt_lane_map = axt_active_lane_map_at_height(&sb.nexus, now_h);
            let mut wtx = sb.world.try_transaction_with_axt_lane_map(#[cfg(feature = "telemetry")]
              Some(sb.telemetry), None, current_slot, axt_lane_map,)?;"""),
        ("let committee =", "&committee)?;",
         """let committee = crate::runtime::change_set::activation_committee(&wtx, now_h)
                .map_err(|error| { match error {
                    crate::execution_attempt::ExecutionAttemptError::Deferred(original) => {
                        StateBlockStartError::ExecutionDeferred(original)
                    }
                    crate::execution_attempt::ExecutionAttemptError::Rejected(reason) => {
                        StateBlockStartError::Policy(reason.to_string())
                    }
                } })?;
            let now_ms = $integer:ident::try_from(sb._curr_block.creation_time().as_millis()).unwrap_or($limit:ident::MAX);
            crate::runtime::change_set::activate_due(&mut wtx, now_h, now_ms, &committee)?;"""),
        ("crate::runtime::containment::expire_due(", ";",
         "crate::runtime::containment::expire_due(&mut wtx, now_h, now_ms);"),
        ("wtx.apply();\n        sb.fastpq_quantity_candidate.apply(quantity_candidate);", "Ok(())",
         "wtx.apply(); sb.fastpq_quantity_candidate.apply(quantity_candidate); Ok(())"),
    ],
    "error": [('Storage(#[from]', "),", "Storage(#[from] StateStorageAdmissionError),")],
}
SIMPLE = {
    "millis": "pub const fn creation_time(&self) -> Duration { Duration::from_millis(self.creation_time_ms) }",
    "header": "#[inline] pub fn header(&self) -> BlockHeader { self.payload.header }",
    "key": "#[inline] pub fn public_key(&self) -> &PublicKey { &self.public_key }",
    "tx_height": "#[inline] pub fn block_height(&self) -> u64 { self._curr_block.height().get() }",
    "authority": """pub(crate) fn activation_committee(wtx: &crate::state::WorldTransaction<'_, '_>,
        height: u64,) -> Result<Vec<PublicKey>,
            crate::execution_attempt::ExecutionAttemptError<crate::sumeragi::schedule::ScheduleError>,> {
        if wtx.runtime_change_sets.iter().any(|(_, record)| {
            record.status == ChangeSetStatusV1::Scheduled && record.in_support_window(height)
        }) { super::attestation::support_committee(wtx, height) } else { Ok(Vec::new()) }
    }""",
}
CONTEXT = {
    "ordinary": "ea96b9e0ef5089b02cc3e7c5204aa51fc4ce4f97d18de302ff9f452d1cd37f84",
    "pristine": "12bb7e70c25295a6dfbe4acda90d987ae76a596cb8d6e94cc5414660cc65ef5c",
    "owned": "d2b896824f0ca996909471c458c5eea0f8fc912b107e917617755f11f4b4140d",
    "carrier": "55fdaeff19109e313d2a31920bac29856b54edd29530ebed2664a81d3e6fb07d",
    # A full history pool may make an uninstalled merge give way and repeat the
    # carrier reservation once. This precedes construction and changes no State.
    "start": "7f3ad06594cbc70f5fcfc02f5e4e1b9b693ee6de2b5d48d38e935130429a4859",
    # SlashObservations starts empty. Its reserved rows transfer at apply_prepared.
    # No block carries application polls before governance_start::run has returned.
    "construct": "ec2eb7563cc12ba4e3b4aa5636e6c16863388c66c8a419c665e913f19fc66e66",
    # The migration child takes the original height's lane map. The transaction
    # wraps that map in Tree, so materialize() returns it without recomputing it.
    "phase": "84fbb35d72b7040b92f57f65dd99272160e7fe0a04ac5d886f0cbc0b58132ab5",
    "error": "4b0ab03bccfd055832ed218f0f4cd85df2e3ac8418aad2290da1f49644b048e4",
}


def sources(root=ROOT):
    files = {path: (root / path).read_text() for path, _, _ in ITEMS.values()}
    codes = {p: _source_code(src) for p, src in files.items()}
    for path, modules in {
        STATE: ["mod recorded_carrier_scope;", '#[path = "state/state_block_construction.rs"] mod state_block_construction;',
                '#[path = "state/block_hashes_admission.rs"] mod block_hashes_admission;'],
        BLOCK: ['#[doc = "Block header structures and helpers."] pub mod header;'],
    }.items():
        for module in modules:
            loc = _declaration(codes[path], _source_code(module), None, path)
            # _source_code masks quoted paths. Verify the original path too.
            if files[path][loc.start():loc.end()].split() != module.split():
                raise ValueError(f"{path}: wrong block-start module owner for {module}")
    return {name: read_body(files[p], codes[p], _source_code(sig), owner, p) for name, (p, owner, sig) in ITEMS.items()}


def lower(items):
    rules = {key: (rule, items[key]) for key, rule in SIMPLE.items()}
    for key, fragments in FRAGMENTS.items():
        src = items[key]
        offset = 0
        opaque = []
        for index, (start, end, rule) in enumerate(fragments):
            begin = src.index(start, offset)
            finish = src.index(end, begin + len(start)) + len(end)
            name = f"{key}_{index}"
            rules[name] = (rule, src[begin:finish])
            opaque.extend((src[offset:begin], f" reviewed_{name} "))
            offset = finish
        opaque.append(src[offset:])
        rules[key] = ("@" + key + "@", "".join(opaque))
    captured = capture(rules)
    stamps = {k: hashlib.sha256(captured[k].encode()).hexdigest() for k in FRAGMENTS}
    if stamps != CONTEXT:
        raise ValueError(f"changed surrounding block-start Rust control flow: {stamps}")
    widths = {"u32": 32, "u64": 64}
    if captured["limit"] != captured["integer"] or captured["integer"] not in widths:
        raise ValueError("unsupported Rust timestamp conversion")
    return PROGRAM.replace("WIDTH", str(widths[captured["integer"]]))


PROGRAM = '''import ParliamentUpgrade.ActivationRust

/-! Generated from the State block-start entry points and world-transition call. -/
-- Rust: crates/iroha_core/src/state.rs::self.block_with_pristine_stage(curr_block, |block| {
-- Rust: crates/iroha_core/src/state.rs::pub(crate) fn block_with_pristine_stage<
-- Rust: crates/iroha_core/src/state.rs::fn block_with_owned_start_stages<
-- Rust: crates/iroha_core/src/state.rs::fn block_with_owned_start_stages_with_carrier<
-- Rust: crates/iroha_core/src/state.rs::fn apply_block_start_world_transitions<
-- Rust: crates/iroha_core/src/state.rs::pub fn block_height(&self) -> u64
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub(crate) fn activation_committee(
-- Rust: crates/iroha_core/src/state/state_block_construction.rs::pub(super) fn construct_acquired_block<
-- Rust: crates/iroha_core/src/state/recorded_carrier_scope.rs::pub(crate) fn block_with_recorded_pristine_carrier_stage<
-- Rust: crates/iroha_data_model/src/block/header.rs::pub const fn creation_time(
-- Rust: crates/iroha_data_model/src/block/mod.rs::pub fn header(&self) -> BlockHeader
-- Rust: crates/iroha_model_base/src/peer.rs::pub fn public_key(
-- Rust: crates/iroha_core/src/state/block_hashes_admission.rs::pub enum StateBlockStartError<

namespace ParliamentUpgrade.BlockStart
open Iroha.Isi.Runtime.ChangeSets (Attestation Record)

def millis (n : Nat) : Nat := if n < 2^WIDTH then n else 2^WIDTH - 1

/-- Height is read after due public-lane activation. The validated Ready slot
supplies peers in canonical order. Each peer projects to its stored public key. -/
def block (height createdMs : UInt64) (peers : List P) (key : P → Nat)
    (verify : Attestation → Bool) : Upgrade.Block :=
  ⟨height.toNat, millis createdMs.toNat, peers.map key, verify⟩

/-- Explicit observations of the preceding State phases and the transaction after
activation. The prefix includes acquisition, pristine work, the Parliament pass
and confidential transitions. The rows and the partial Ready-slot lookup observe
the same World transaction. The suffix includes containment expiry,
migrations, remaining World work, locks, oracle and privacy work and after-start. -/
structure Inputs (P W E : Type) where
  height : UInt64
  createdMs : UInt64
  rows : List Record
  committeeAt : UInt64 → Except E (List P)
  world : W

/-- Expired rows still lapse in activate_due. Only rows in a valid window can be ready. -/
def needsCommittee (rows : List Record) (height : UInt64) : Bool :=
  rows.any fun r => r.status == .scheduled && ActivationRust.inWindow r height.toNat

def activationPeers (input : Inputs P W E) : Except E (List P) :=
  if needsCommittee input.rows input.height then input.committeeAt input.height else .ok []

inductive Error (S E : Type) where
  | storage (original : S)
  | other (reason : E)
  deriving DecidableEq

def run (before : Except (Error S E) (Inputs P W E)) (key : P → Nat)
    (verify : Attestation → Bool) (activate : Upgrade.Block → W → Except S W)
    (after : W → Except (Error S E) R) : Except (Error S E) R := do
  let input ← before
  let peers ← (activationPeers input).mapError Error.other
  let b := block input.height input.createdMs peers key verify
  let staged ← (activate b input.world).mapError Error.storage
  after staged

end ParliamentUpgrade.BlockStart
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    result = lower(sources())
    if args.write:
        OUTPUT.write_text(result)
    elif OUTPUT.read_text() != result:
        parser.exit(1, "BlockStartSource.lean differs from the native activation call\n")
    print("Checked the State block-start entry points, committee, time and activation call.")


if __name__ == "__main__":
    main()
