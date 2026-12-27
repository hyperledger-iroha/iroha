import Fastpq.Security.MirBlocks

/-! Data operations at the verifier's normal MIR edges. The cases follow
core 1.99.1 result.rs, option.rs, ops/control_flow.rs, iter/range.rs and
iter/adapters/zip.rs. Immutable borrows denote their referents. Mutable
slice entries are represented by distinct positions. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_committed(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_decoded(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::impl DecodedProof {
-- Rust: crates/norito/src/lib.rs::fn checked_canonical_header(
-- Rust: crates/norito/src/core.rs::fn verified_payload<

namespace Fastpq.Security.RustLib
open MirTranslation

inductive Flow (B C : Type) where
  | continueWith (value : C)
  | breakWith (residual : B)

variable {A B E F : Type}

def branch : Except E A → Flow (Except E Empty) A
  | .ok a => .continueWith a
  | .error e => .breakWith (.error e)

def fromResidual (convert : E → F) : Except E Empty → Except F B
  | .error e => .error (convert e)
  | .ok v => nomatch v

def question (r : Except E A) (convert : E → F) (k : A → Except F B) : Except F B :=
  match branch r with
  | .continueWith a => k a
  | .breakWith residual => fromResidual convert residual

theorem question_eq (r : Except E A) (convert : E → F) (k : A → Except F B) :
    question r convert k = (r.mapError convert).bind k := by
  cases r <;> rfl

theorem question_option (r : Except E A) (convert : E → F) (k : A → Except F B) :
    (question r convert k).toOption = r.toOption.bind (fun a => (k a).toOption) := by
  cases r <;> rfl

def okOr (err : E) : Option A → Except E A
  | none => .error err
  | some a => .ok a

theorem okOr_option (err : E) (v : Option A) : (okOr err v).toOption = v := by
  cases v <;> rfl

def asRef : Except E A → Except E A
  | .ok a => .ok a
  | .error e => .error e

def optionBranch : Option A → Flow (Option Empty) A
  | some a => .continueWith a
  | none => .breakWith none

/-- RangeFrom<u8>::next advances the left iterator before Zip tries
the next mutable slot. The caller stops at the first None. -/
structure Iterator where
  index : UInt8
  slots : List (Fin 5)
  deriving DecidableEq

def iterAt (i : Nat) : Iterator := ⟨UInt8.ofNat i,(List.finRange 5).drop i⟩

abbrev Pair := UInt8 × Fin 5

def next (it : Iterator) : Option Pair × Iterator :=
  let successor := it.index + 1
  match optionBranch it.slots.head? with
  | .breakWith _ => (none,⟨successor,it.slots⟩)
  | .continueWith slot => (some (it.index,slot),⟨successor,it.slots.tail⟩)

theorem next_at (i : Nat) (hi : i < 6) :
    (iterAt i).index.toNat = i ∧ i+1 < 256 ∧
    (next (iterAt i)).2 = iterAt (i+1) ∧
    (next (iterAt i)).1.isNone = decide (5 ≤ i) ∧
    (next (iterAt i)).1 = (if h : i < 5 then some (UInt8.ofNat i,⟨i,h⟩) else none) := by
  have cases6 : i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 ∨ i = 5 := by omega
  rcases cases6 with rfl | rfl | rfl | rfl | rfl | rfl <;> decide

/-- Model a complete zip with no early error. The same slot is never
returned twice, and a sixth write is impossible. -/
def collectSlots : Nat → Iterator → List Pair
  | 0, _ => []
  | n+1, it =>
    match next it with
    | (none,_) => []
    | (some entry,rest) => entry :: collectSlots n rest

theorem slots_exact :
    collectSlots 6 (iterAt 0) = [(0,0),(1,1),(2,2),(3,3),(4,4)] ∧
    ((collectSlots 6 (iterAt 0)).map Prod.snd).Nodup ∧
    (next (iterAt 5)).1 = none := by decide

inductive Kind where
  | result | flow | slice | flag | iterator (done : Bool)
  deriving DecidableEq

inductive Value (A E : Type) where
  | result (v : Except E A)
  | flow (v : Flow (Except E Empty) A)
  | slice (v : Option A)
  | flag (ne : Bool)
  | iterator (entry : Option Pair)

def kind : Value A E → Kind
  | .result _ => .result
  | .flow _ => .flow
  | .slice _ => .slice
  | .flag _ => .flag
  | .iterator entry => .iterator entry.isNone

/-- MIR dispatches on zero. A slice Option flows through ok_or before
any switch. In contrast, the zip Option is switched on directly. -/
def project : Value A E → Bool
  | .result r => r.toOption.isSome
  | .flow (.continueWith _) => true
  | .flow (.breakWith _) => false
  | .slice xs => xs.isSome
  | .flag ne => !ne
  | .iterator entry => entry.isNone

inductive Op where
  | branch | mapErr | okOr | asRef | work | erase | isErr | move

def transferKind : Op → Kind → Option Kind
  | .branch, .result => some .flow
  | .okOr, .slice => some .result
  | .isErr, .result => some .flag
  | .mapErr, .result | .asRef, .result | .work, .result
  | .erase, .result | .move, .result => some .result
  | _, _ => none

/-- A and E may be sums of the different data and error types of the
called routines. The observer maps its own copy of the borrowed result. -/
structure Calls (A E : Type) where
  call : Site → Nat → Except E A
  slice : Option A
  ne : Site → Bool
  compare : Site → Nat → Bool
  convert : E → E
  work : A → A
  erase : E → E
  failure : Nat → E
  success : Nat → A

def transfer (c : Calls A E) : Op → Value A E → Option (Value A E)
  | .branch, .result r => some (.flow (branch r))
  | .okOr, .slice v => some (.result (okOr (c.failure 1) v))
  | .isErr, .result r => some (.flag (!r.toOption.isSome))
  | .asRef, .result r => some (.result (asRef r))
  | .mapErr, .result r => some (.result (r.mapError c.convert))
  | .work, .result r => some (.result (r.map c.work))
  | .erase, .result r => some (.result (r.mapError c.erase))
  | .move, .result r => some (.result r)
  | _, _ => none

theorem transfer_exact (c : Calls A E) (op : Op) (v : Value A E) :
    (transfer c op v).map kind = transferKind op (kind v) ∧
    (transfer c op v).map project = (transferKind op (kind v)).map fun _ => project v := by
  cases v with
  | result r => cases r <;> cases op <;> exact ⟨rfl,rfl⟩
  | slice v => cases v <;> cases op <;> exact ⟨rfl,rfl⟩
  | _ => cases op <;> exact ⟨rfl,rfl⟩

end Fastpq.Security.RustLib
