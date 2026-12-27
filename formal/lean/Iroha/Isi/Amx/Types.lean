import Iroha.Isi.Game.Basic

/-! Records of sumeragi_amx: transactions, votes, decisions, foreign-committee trackers and certified
blocks. The transaction identity is an injective-hash function of the complete transaction; the
certificate of a block and the inclusion of a record in its write root are opaque predicates. -/

namespace Iroha.Isi.Amx
export Iroha.Isi.Game (u64Max put put_at put_other Guards checkAll Passed passed_cons passed_nil
  passed_append checkAll_ok checkAll_within ledgers ledgers_ok ledgers_within Move moveEvent
  moveEvents_allowed replay_moves_frame replay_moves_static)

def minLegs : Nat := 2
def maxLegs : Nat := 16
def maxLegBytes : Nat := 65536
def maxWindow : Nat := 7200
def maxPending : Nat := 4096
def maxDataspaces : Nat := 256

structure Leg where
  dataspace : Nat
  payload : List Nat
  deriving DecidableEq, Repr

structure Transaction where
  legs : List Leg
  deadline : Nat
  expires : Nat
  nonce : Nat
  deriving DecidableEq, Repr

/-- `AmxTransactionV1::validate`. -/
def Transaction.valid (t : Transaction) : Bool :=
  decide (minLegs ≤ t.legs.length ∧ t.legs.length ≤ maxLegs) &&
  decide ((t.legs.map (·.dataspace)).Pairwise (· < ·)) &&
  t.legs.all (fun l => decide (l.payload.length ≤ maxLegBytes)) &&
  t.deadline != 0 && t.expires != 0

def Transaction.participants (t : Transaction) : List Nat := t.legs.map (·.dataspace)
def Transaction.leg (t : Transaction) (d : Nat) : Option Leg := t.legs.find? fun l => l.dataspace == d

structure Begin where
  tx : Nat
  participants : List Nat
  deadline : Nat
  expires : Nat
  deriving DecidableEq, Repr

/-- `AmxBeginV1::is_due`. -/
def Begin.due (b : Begin) (height time : Nat) : Bool :=
  decide (b.deadline < height) || decide (b.expires ≤ time)

inductive Outcome where
  | commit | abort
  deriving DecidableEq, Repr

/-- `AmxPreparedV1`; a `none` vote is `No`, otherwise the effects hash. -/
structure Prepared where
  tx : Nat
  participant : Nat
  vote : Option Nat
  deriving DecidableEq, Repr

structure Decision where
  tx : Nat
  outcome : Outcome
  deriving DecidableEq, Repr

inductive Record where
  | begun (b : Begin)
  | prepared (p : Prepared)
  | decision (d : Decision)
  deriving DecidableEq, Repr

def Record.tx : Record → Nat
  | .begun b => b.tx
  | .prepared p => p.tx
  | .decision d => d.tx

/-- A validated epoch context: number, height interval and complete context identity. -/
structure Epoch where
  number : Nat
  first : Nat
  last : Nat
  id : Nat
  deriving DecidableEq, Repr

structure Tracker where
  inst : Nat
  /-- Result scope `NonGlobal` (a private root) or `TairaGlobal`. -/
  global : Bool
  current : Epoch
  previous : Option Epoch
  deriving DecidableEq, Repr

/-- A certified foreign block: its claimed epoch, height, timestamp and boundary decision. -/
structure Block where
  id : Nat
  epoch : Nat
  height : Nat
  time : Nat
  boundary : Option Epoch
  deriving DecidableEq, Repr

structure RecordProof where
  record : Record
  block : Block
  deriving DecidableEq, Repr

/-- Opaque cryptographic facts. -/
structure Crypto where
  txId : Transaction → Nat
  /-- The block carries an exact commit certificate of this epoch's committee for this instance and
  scope, and its result preimage names this height and context. -/
  certified : Nat → Bool → Epoch → Block → Bool
  /-- The record is an ordinary write of the block's certified result. -/
  included : Block → Record → Bool
  /-- `ValidatorEpochContextV1::validate`. -/
  epochValid : Epoch → Bool
  /-- `validate_successor`, and the certified boundary relation, beyond the numeric facts. -/
  successor : Epoch → Epoch → Bool

def Transaction.begun (c : Crypto) (t : Transaction) : Begin :=
  ⟨c.txId t, t.participants, t.deadline, t.expires⟩

/-- The epoch context a tracker accepts for an epoch number. -/
def Tracker.context (t : Tracker) (kept : List Epoch) (n : Nat) : Option Epoch :=
  if n = t.current.number then some t.current
  else match t.previous with
    | some p => if p.number = n then some p else kept.find? fun e => e.number == n
    | none => kept.find? fun e => e.number == n

/-- `verify_block_with_contexts`. -/
def Tracker.verify (c : Crypto) (t : Tracker) (kept : List Epoch) (b : Block) : Bool :=
  (t.context kept b.epoch).any fun e =>
    decide (e.first ≤ b.height ∧ b.height ≤ e.last) && c.certified t.inst t.global e b

/-- `verify_record_with_contexts`. -/
def Tracker.verifyRecord (c : Crypto) (t : Tracker) (kept : List Epoch) (p : RecordProof) : Bool :=
  c.included p.block p.record && t.verify c kept p.block

/-- `AmxForeignInstanceV1::validate`. -/
def Tracker.valid (c : Crypto) (t : Tracker) : Bool :=
  c.epochValid t.current && t.previous.all fun p =>
    p.number + 1 == t.current.number && p.last + 1 == t.current.first && c.successor p t.current

/-- The certified boundary of an epoch's last block, when it hands over. -/
def Tracker.next (c : Crypto) (t : Tracker) (b : Block) : Option Epoch :=
  b.boundary.bind fun n =>
    if b.height = t.current.last ∧ n.number = t.current.number + 1 ∧ n.first = t.current.last + 1 ∧
        c.successor t.current n = true then some n else none

/-- A stale handoff must pass the original boundary check against the previous
epoch and name the exact installed successor. The caller verifies the certificate. -/
def Tracker.replaysBoundary (c : Crypto) (t : Tracker) (b : Block) : Bool :=
  t.previous.any fun p =>
    decide (b.epoch = p.number ∧
      ({ t with current := p, previous := none } : Tracker).next c b = some t.current)

theorem Tracker.replaysBoundary_iff {c : Crypto} {t : Tracker} {b : Block} :
    t.replaysBoundary c b = true ↔
      ∃ p, t.previous = some p ∧ b.epoch = p.number ∧ b.height = p.last ∧
        b.boundary = some t.current ∧ t.current.number = p.number + 1 ∧
        t.current.first = p.last + 1 ∧ c.successor p t.current = true := by
  simp only [replaysBoundary, Option.any_eq_true, decide_eq_true_eq, next,
    Option.bind_eq_some_iff]
  constructor
  · rintro ⟨p, hp, he, n, hn, h⟩
    split at h
    · rename_i valid
      cases h
      exact ⟨p, hp, he, valid.1, hn, valid.2⟩
    · cases h
  · rintro ⟨p, hp, he, height, boundary, valid⟩
    exact ⟨p, hp, he, t.current, boundary, if_pos ⟨height, valid⟩⟩

def Tracker.advance (t : Tracker) (n : Epoch) : Tracker :=
  { t with current := n, previous := some t.current }

/-- A verified block lies in a tracked or retained epoch of this very instance. -/
theorem Tracker.verify_sound {c : Crypto} {t : Tracker} {kept : List Epoch} {b : Block}
    (h : t.verify c kept b = true) : ∃ e, t.context kept b.epoch = some e ∧ e.first ≤ b.height ∧
      b.height ≤ e.last ∧ c.certified t.inst t.global e b = true := by
  unfold Tracker.verify at h
  cases he : t.context kept b.epoch with
  | none => simp [he] at h
  | some e =>
    simp only [he, Option.any_some, Bool.and_eq_true, decide_eq_true_eq] at h
    exact ⟨e, rfl, h.1.1, h.1.2, h.2⟩

end Iroha.Isi.Amx
