#!/usr/bin/env python3
"""Extract the accepted corpus and its native board update as one success/refusal transition."""
import argparse
import re
from pathlib import Path

from isi_catalog import rust_item
from parliament_activation_rust import capture
from parliament_ballot_ir import item_prefix
from sumeragi_rust_source import _source_code, read_body

ROOT = Path(__file__).resolve().parents[2]
OUTPUT = ROOT / "formal/lean/ParliamentUpgrade/CorpusRules.lean"
RULES = {
    "build": ("crates/iroha_parliament_ballot/src/board.rs", "BallotBoardV1", "fn build_closure(", """fn build_closure(
        &self,
        closure: GovernanceAnchorV1,
    ) -> Result<BallotClosureRecordV1, BoardErrorV1> {
        let opening = self.opening.ok_or(BoardErrorV1::NotOpen)?;
        let clock = self
            .casting_clock
            .ok_or(BoardErrorV1::ClockNotEstablished)?;
        Ok(build_closure_record_v1(
            &self.context,
            self.proposal_content_id,
            self.registration_mapping_digest,
            &ClosureAnchorsV1 {
                opening,
                casting_clock_height: clock.height,
                casting_clock_timestamp_ms: clock.timestamp_ms,
                closure,
            },
            &self.corpus,
        )?)
    }"""),
    "close": ("crates/iroha_parliament_ballot/src/board.rs", "BallotBoardV1", "pub fn close(", """pub fn close(
        &mut self,
        anchor: GovernanceAnchorV1,
    ) -> Result<&BallotClosureRecordV1, BoardErrorV1> {
        if self.closure.is_some() {
            return Err(BoardErrorV1::Closed);
        }
        if self.opening.is_none() {
            return Err(BoardErrorV1::NotOpen);
        }
        let closing_ms = self.closing_ms().ok_or(BoardErrorV1::ClockNotEstablished)?;
        if anchor.timestamp_ms < closing_ms {
            return Err(BoardErrorV1::ClosureNotDue { closing_ms });
        }
        let record = self.build_closure(anchor)?;
        Ok(self.closure.insert(record))
    }"""),
    "closing": ("crates/iroha_parliament_ballot/src/board.rs", "BallotBoardV1", "pub fn closing_ms(", """pub fn closing_ms(&self) -> Option<u64> {
        let clock = self.casting_clock?;
        closing_ms_v1(
            clock.timestamp_ms,
            self.context.policy().binding.casting_window_ms,
        )
    }"""),
    "execute": ("crates/iroha_parliament_ballot/src/board.rs", None, "pub fn execute_block_ballot_v1<", """pub fn execute_block_ballot_v1<S: BoardStoreV1 + ?Sized>(
    network_id: NetworkId,
    boards: &mut S,
    envelope_bytes: &[u8],
    height: NonZeroU64,
    timestamp_ms: u64,
    input_index: u32,
) -> Result<BlockBallotDecisionV1, BallotExecutionErrorV1> {
    let decision = decide_block_ballot_v1(
        &BoardsAtBlockV1::new(network_id, height, timestamp_ms, &*boards),
        envelope_bytes,
        height,
        input_index,
    )?;
    if let BlockBallotDecisionV1::Accepted(entry) = &decision {
        let board = boards
            .board_mut(&entry.scope)
            .ok_or(VerificationUnavailableV1::ScopeLookup)?;
        board.accept(entry)?;
    }
    Ok(decision)
}"""),
    "empty": ("crates/iroha_parliament_ballot/src/corpus.rs", "CorpusAccumulatorV1", "pub fn new(", """pub fn new(context: &ScopedBallotContextV1) -> Result<Self, CorpusErrorV1> {
        let root = corpus_empty_root_v1(
            context.profile_id(),
            context.scope(),
            context.list_digest(),
            context.policy_hash(),
        )?;
        Ok(Self {
            profile_id: *context.profile_id(),
            scope: *context.scope(),
            list_digest: *context.list_digest(),
            policy_hash: *context.policy_hash(),
            seats: context.seats(),
            root,
            last_position: None,
            nullifiers: BTreeMap::new(),
            counts: BallotCountsV1::default(),
        })
    }"""),
    "append": ("crates/iroha_parliament_ballot/src/corpus.rs", "CorpusAccumulatorV1", "pub fn append(", """pub fn append(&mut self, entry: &AnonymousBallotCorpusEntryV1) -> Result<u32, CorpusErrorV1> {
        entry.validate()?;
        if entry.scope $scope:tt self.scope {
            return Err(CorpusErrorV1::ForeignScope);
        }
        if entry.profile_id $profile:tt self.profile_id {
            return Err(CorpusErrorV1::ForeignProfile);
        }
        if self
            .last_position
            .is_some_and(|last| last $order:tt entry.position())
        {
            return Err(CorpusErrorV1::Order);
        }
        if let Some(index) = self.nullifiers.get(&entry.nullifier) {
            return Err(CorpusErrorV1::DuplicateNullifier { index: *index });
        }
        let index = self.accepted();
        if index $full:tt u32::from(self.seats) {
            return Err(CorpusErrorV1::Full { seats: self.seats });
        }
        let root = corpus_append_root_v1(&self.root, index, &corpus_leaf_v1(entry)?)?;

        self.root = root;
        self.last_position = Some(entry.position());
        self.nullifiers.insert(entry.nullifier, index);
        match entry.vote {
            BallotChoiceV1::Aye => self.counts.$aye:ident += 1,
            BallotChoiceV1::Nay => self.counts.$nay:ident += 1,
            BallotChoiceV1::Abstain => self.counts.$abstain:ident += 1,
        }
        Ok(index)
    }"""),
    "accepted": ("crates/iroha_parliament_ballot/src/corpus.rs", "CorpusAccumulatorV1", "pub fn accepted(", """pub fn accepted(&self) -> u32 {

        u32::try_from(self.nullifiers.len()).unwrap_or(u32::MAX)
    }"""),
    "accept": ("crates/iroha_parliament_ballot/src/board.rs", "BallotBoardV1", "fn accept(", """fn accept(&mut self, entry: &AnonymousBallotCorpusEntryV1) -> Result<u32, BoardErrorV1> {
        if self.closure.is_some() {
            return Err(BoardErrorV1::Closed);
        }
        let index = self.corpus.append(entry)?;
        self.entries.push(*entry);
        Ok(index)
    }"""),
    "valid": ("crates/iroha_data_model/src/governance/anonymous_ballot/ballot.rs", "AnonymousBallotCorpusEntryV1", "pub fn validate(", """pub fn validate(&self) -> Result<(), AnonymousBallotCorpusErrorV1> {
        if self.height $zero:tt 0 {
            return Err(AnonymousBallotCorpusErrorV1::ZeroHeight);
        }
        Ok(())
    }"""),
    "position": ("crates/iroha_data_model/src/governance/anonymous_ballot/ballot.rs", "AnonymousBallotCorpusEntryV1", "pub const fn position(", """pub const fn position(&self) -> (u64, u32) {
        (self.$fst:ident, self.$snd:ident)
    }"""),
}


def items():
    lib = "crates/iroha_parliament_ballot/src/lib.rs"
    for path, name in ((lib, "pub mod corpus;"), (lib, "pub mod board;"),
                       ("crates/iroha_data_model/src/governance/anonymous_ballot.rs", "mod ballot;")):
        if item_prefix(path, name)[0]:
            raise ValueError(f"conditional source of {name}")
    corpus = "crates/iroha_parliament_ballot/src/corpus.rs"
    prefix, _ = item_prefix(corpus, "pub struct BallotCountsV1 {")
    if not re.fullmatch(r"#\[derive\([A-Za-z,\s]+\)\]", prefix) or "Default" not in re.findall(r"\w+", prefix):
        raise ValueError("expected derived Rust Default for zero-initialized native counts")
    count_fields = _source_code(rust_item(f"{corpus}::pub struct BallotCountsV1 {{")[2])
    if re.sub(r"\s+", "", count_fields) != "pubstructBallotCountsV1{pubaye:u32,pubnay:u32,pubabstain:u32,}":
        raise ValueError("unexpected native count fields")
    out = {}
    for name, (path, owner, head, _) in RULES.items():
        source = (ROOT / path).read_text()
        impl = read_body(source, _source_code(source), f"impl {owner}", None, path) if owner else source
        code = _source_code(impl).replace("#[must_use]", " " * len("#[must_use]"))
        out[name] = read_body(impl, code, head, owner, path)
    return out


def generate(source=None):
    source = items() if source is None else source
    fields = capture({name: (rule[3], source[name]) for name, rule in RULES.items()})
    op = {k: {"==": "=", "!=": "≠", ">=": "≥", ">": ">", "<=": "≤", "<": "<"}[fields[k]]
          for k in ("zero", "scope", "profile", "full", "order")}
    coords = {k: {"height": "height", "input_index": "inputIndex"}[fields[k]] for k in ("fst", "snd")}
    counts = {k: {"aye": "aye", "nay": "nay", "abstain": "abstain"}[fields[k]] for k in ("aye", "nay", "abstain")}
    order = {"≥": "¬ before last next", ">": "before next last", "≤": "¬ before next last",
             "<": "before last next", "=": "last = next", "≠": "last ≠ next"}[op["order"]]
    anchors = "\n".join(dict.fromkeys(f"-- Rust: {p}::" + (f"impl {owner} {{" if owner else head)
                                      for p, owner, head, _ in RULES.values()))
    return f'''import ParliamentUpgrade.ParliamentCorpus

/-! Generated from the native corpus accumulator, entry and board methods.
The nullifier map is represented by associations in reverse insertion order. -/

{anchors}

namespace ParliamentUpgrade.CorpusRust
open Parliament

structure Context where
  profile : Nat
  scope : Nat
  listDigest : Nat
  policyHash : Nat
  seats : UInt16

/-- The observations retain the entire canonical entry for the leaf hash. -/
structure Raw where
  view : Entry
  payload : Nat

def position (e : Entry) := (e.{coords["fst"]}, e.{coords["snd"]})

structure Hashes where
  empty : Nat → Nat → Nat → Nat → Option Nat
  leaf : Raw → Option Nat
  extend : Nat → Nat → Nat → Option Nat

structure State where
  ctx : Context
  root : Nat
  last : Option (Nat × Nat)
  nullifiers : List (Nat × Nat)
  aye : Nat
  nay : Nat
  abstain : Nat

def newState (h : Hashes) (c : Context) : Option State := do
  let root ← h.empty c.profile c.scope c.listDigest c.policyHash
  return ⟨c, root, none, [], 0, 0, 0⟩

def accepted (s : State) := min s.nullifiers.length (2^32 - 1)

/-- Tuple ordering is the lexicographic order of (u64 height, u32 input index). -/
def before (p q : Nat × Nat) : Prop := p.1 < q.1 ∨ (p.1 = q.1 ∧ p.2 < q.2)
instance (p q : Nat × Nat) : Decidable (before p q) := by unfold before; infer_instance

inductive Error | zeroHeight | scope | profile | order | duplicate (index : Nat) | full (seats : Nat)
  | codec | closed | countOverflow deriving DecidableEq, Repr

def EntryOrder (last next : Nat × Nat) : Prop := {order}
instance (last next : Nat × Nat) : Decidable (EntryOrder last next) := by unfold EntryOrder; infer_instance

def refusal (s : State) (e : Entry) : Option Error :=
  if e.height {op["zero"]} 0 then some .zeroHeight
  else if e.scope {op["scope"]} s.ctx.scope then some .scope
  else if e.profile {op["profile"]} s.ctx.profile then some .profile
  else if s.last.any (fun last => decide (EntryOrder last (position e))) then some .order
  else match s.nullifiers.lookup e.nullifier with
       | some index => some (.duplicate index)
       | none => if accepted s {op["full"]} s.ctx.seats.toNat then some (.full s.ctx.seats.toNat) else none

/-- Checked success for a u32 += 1. The refinement proves overflow unreachable. -/
def commit (s : State) (raw : Raw) (root : Nat) : Except Error State :=
  let index := accepted s
  let e := raw.view
  let common := {{ s with root, last := some (position e), nullifiers := (e.nullifier, index) :: s.nullifiers }}
  match e.choice with
  | .aye => if common.{counts["aye"]} + 1 < 2^32 then .ok {{ common with {counts["aye"]} := common.{counts["aye"]} + 1 }} else .error .countOverflow
  | .nay => if common.{counts["nay"]} + 1 < 2^32 then .ok {{ common with {counts["nay"]} := common.{counts["nay"]} + 1 }} else .error .countOverflow
  | .abstain => if common.{counts["abstain"]} + 1 < 2^32 then .ok {{ common with {counts["abstain"]} := common.{counts["abstain"]} + 1 }} else .error .countOverflow

def appendRoot (h : Hashes) (root index : Nat) (raw : Raw) : Option Nat := do
  let leaf ← h.leaf raw
  h.extend root index leaf

def append (h : Hashes) (s : State) (raw : Raw) : Except Error (Nat × State) :=
  match refusal s raw.view with
  | some err => .error err
  | none => match appendRoot h s.root (accepted s) raw with
            | none => .error .codec
            | some root => (commit s raw root).map (fun next => (accepted s, next))

structure Board where
  state : State
  journal : List Raw
  closed : Bool

def accept (h : Hashes) (b : Board) (raw : Raw) : Except Error Nat × Board :=
  if b.closed then (.error .closed, b) else
  match append h b.state raw with
  | .error e => (.error e, b)
  | .ok (index, state) => (.ok index, {{ b with state, journal := b.journal ++ [raw] }})

/-- Ordinary lookups resolve one board by scope and successful board_mut writes only there.
The pure verifier observation receives the complete pre-update store and the block inputs. -/
abbrev Store := Nat → Option Board
inductive Decision | rejected (reason : Nat) | accepted (raw : Raw)
inductive ExecutionError | unavailable | missingScope | board (why : Error)

def execute (h : Hashes) (verify : Nat → Nat → Nat → Store → Nat → Nat → Nat → Option Decision)
    (network height time envelope inputIndex : Nat) (boards : Store) : Except ExecutionError Decision × Store :=
  match verify network height time boards envelope height inputIndex with
  | none => (.error .unavailable, boards)
  | some (.rejected why) => (.ok (.rejected why), boards)
  | some (.accepted r) =>
    match boards r.view.scope with
    | none => (.error .missingScope, boards)
    | some b =>
      match accept h b r with
      | (.error why, _) => (.error (.board why), boards)
      | (.ok _, next) => (.ok (.accepted r), fun k => if k = r.view.scope then some next else boards k)

end ParliamentUpgrade.CorpusRust
'''


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--check", action="store_true")
    mode.add_argument("--write", action="store_true")
    args = parser.parse_args()
    expected = generate()
    if args.write:
        OUTPUT.write_text(expected)
    elif not OUTPUT.exists() or OUTPUT.read_text() != expected:
        parser.exit(1, "Corpus source rules differ; run --write and recheck CorpusRefinement.\n")
    print("Verified the Rust corpus accumulator and board accept rules.")


if __name__ == "__main__":
    main()
