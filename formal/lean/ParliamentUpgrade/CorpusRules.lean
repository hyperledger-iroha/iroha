import ParliamentUpgrade.ParliamentCorpus

/-! Generated from the native corpus accumulator, entry and board methods.
The nullifier map is represented by associations in reverse insertion order. -/

-- Rust: crates/iroha_parliament_ballot/src/board.rs::impl BallotBoardV1 {
-- Rust: crates/iroha_parliament_ballot/src/board.rs::pub fn execute_block_ballot_v1<
-- Rust: crates/iroha_parliament_ballot/src/corpus.rs::impl CorpusAccumulatorV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/ballot.rs::impl AnonymousBallotCorpusEntryV1 {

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

def position (e : Entry) := (e.height, e.inputIndex)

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

def EntryOrder (last next : Nat × Nat) : Prop := ¬ before last next
instance (last next : Nat × Nat) : Decidable (EntryOrder last next) := by unfold EntryOrder; infer_instance

def refusal (s : State) (e : Entry) : Option Error :=
  if e.height = 0 then some .zeroHeight
  else if e.scope ≠ s.ctx.scope then some .scope
  else if e.profile ≠ s.ctx.profile then some .profile
  else if s.last.any (fun last => decide (EntryOrder last (position e))) then some .order
  else match s.nullifiers.lookup e.nullifier with
       | some index => some (.duplicate index)
       | none => if accepted s ≥ s.ctx.seats.toNat then some (.full s.ctx.seats.toNat) else none

/-- Checked success for a u32 += 1. The refinement proves overflow unreachable. -/
def commit (s : State) (raw : Raw) (root : Nat) : Except Error State :=
  let index := accepted s
  let e := raw.view
  let common := { s with root, last := some (position e), nullifiers := (e.nullifier, index) :: s.nullifiers }
  match e.choice with
  | .aye => if common.aye + 1 < 2^32 then .ok { common with aye := common.aye + 1 } else .error .countOverflow
  | .nay => if common.nay + 1 < 2^32 then .ok { common with nay := common.nay + 1 } else .error .countOverflow
  | .abstain => if common.abstain + 1 < 2^32 then .ok { common with abstain := common.abstain + 1 } else .error .countOverflow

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
  | .ok (index, state) => (.ok index, { b with state, journal := b.journal ++ [raw] })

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
