import FastpqPermitRows
import FastpqPermitKey
import FastpqPermitQuantity
import FastpqPermitNative

/-! The count and the current write come from the same charged array.
Execute the key predicate, the two canonical decimal comparisons and
consume_matching. After the storage owner returns, run the linked method
that acknowledges the permit, or its drop glue on cancellation. The array
is shared and immutable throughout this borrow. The enclosing plan owns
the two mutable cursor fields exclusively. These are typed Rust calls,
with the linked test code used at the acknowledgement and drop boundary.
TODO: derive these borrows from the native storage caller. -/
namespace Fastpq.Security.PermitExecution
open WritePermits (WorldKey Cursor)
open CaptureLedger (Observation)
open PermitRows (Rows Represents)
open PermitQuantity (Stored)
set_option maxHeartbeats 1500000
set_option maxRecDepth 8192

structure Cell where
  key : WorldKey
  before : Stored
  after : Stored

def encode (r : CaptureLedger.Row) : Cell :=
  ⟨r.key,PermitQuantity.repr r.before,PermitQuantity.repr r.after⟩

def readBack (r : Cell) : CaptureLedger.Row :=
  ⟨r.key,(PermitQuantity.numeric r.before).raw,(PermitQuantity.numeric r.after).raw⟩

def present (a : Cell) (w : Cell) : PermitMir.Calls :=
  ⟨none,PermitKey.eval (PermitKey.bind w.key) a.key,
    some (!PermitQuantity.eq a.before w.before),some (!PermitQuantity.eq a.after w.after)⟩

theorem compare {a b : Cell} (a₁ : PermitQuantity.Valid a.before)
    (a₂ : PermitQuantity.Valid a.after) (b₁ : PermitQuantity.Valid b.before)
    (b₂ : PermitQuantity.Valid b.after) :
    present a b = present (encode (readBack a)) (encode (readBack b)) := by
  simp only [present,encode,readBack,PermitQuantity.compare a₁ b₁,
    PermitQuantity.compare a₂ b₂,PermitQuantity.equals]

def args (rows : Rows Cell) (s : Cursor) (a : Cell) : PermitMir.Calls :=
  let atCursor := PermitRows.read rows s.consumed
  let values := (atCursor.map (fun r => present r a)).getD PermitMir.silent
  {values with length := some (PermitRows.length rows)}

variable {ws : List CaptureLedger.Row} {rows : Rows Cell}

theorem calls (rep : Represents rows (ws.map encode)) (s : Cursor) (a : CaptureLedger.Row) :
    args rows s (encode a) = PermitMir.arguments ws s a := by
  simp only [args,PermitRows.read_eq rep,PermitRows.length_eq rep,List.length_map,
    List.getElem?_map,PermitMir.arguments]
  cases ws[s.consumed]? with
  | none => rfl
  | some w =>
    simp only [Option.map_some,Option.getD_some,present,encode,PermitKey.agrees,
      PermitQuantity.equals,decide_not]

def borrow (rows : Rows Cell) (s : Cursor) (a : CaptureLedger.Row) :=
  PermitMir.run (args rows s (encode a)) 17 PermitMir.consumeCode 0 (PermitMir.init s)

theorem acquired (rep : Represents rows (ws.map encode)) (s : Cursor) (a : CaptureLedger.Row)
    (bound : s.consumed ≤ ws.length) :
    borrow rows s a = some (PermitMir.answer (WritePermits.consume ws s a)) := by
  rw [borrow,calls rep]
  exact PermitMir.consumed a bound

abbrev Exit := Cursor → Bool → Option PermitMir.Answer

/-- The only handoff to the native permit methods is the borrowed branch.
The two cursor fields are the same ones read on entry. -/
def one (dispose : Exit) (rows : Rows Cell) (s : Cursor) (a : Observation) : Option Cursor := do
  let (first,result) ← borrow rows s a.write
  match result with
  | .error _ => some first
  | .borrowed =>
    let (last,r) ← dispose first a.applied
    match r with
    | .ok => some last
    | _ => none
  | _ => none

theorem in_range {s : Cursor} {a w : CaptureLedger.Row} {j : Nat}
    (taken : WritePermits.consume ws s a = .borrowed w j) :
    s = ⟨j,false⟩ ∧ ws[j]? = some w ∧ j < ws.length := by
  obtain ⟨i,f⟩ := s
  cases f with
  | true => contradiction
  | false =>
    unfold WritePermits.consume WritePermits.matching at taken
    simp only [Bool.false_eq_true,↓reduceIte] at taken
    split at taken
    · contradiction
    next hit =>
      split at taken
      · cases taken
        exact ⟨rfl,hit,(List.getElem?_eq_some_iff.mp hit).choose⟩
      · contradiction

theorem normal_return (rep : Represents rows (ws.map encode)) (s : Cursor)
    (a : Observation) (bound : s.consumed ≤ ws.length) :
    one PermitNative.retire rows s a = PermitMir.one ws s a := by
  unfold one PermitMir.one
  rw [acquired rep s _ bound,PermitMir.consumed _ bound]
  cases h : WritePermits.consume ws s a.write with
  | refused => rfl
  | borrowed w j =>
    have width := PermitRows.width rep
    rw [List.length_map] at width
    have lt := (in_range h).2.2
    have fit : (⟨j,false⟩ : Cursor).consumed+1 < 2^64 := by simp;omega
    simp only [PermitMir.answer,bind,Option.bind,PermitNative.refinement _ _ fit]
    rfl

def steps (dispose : Exit) (rows : Rows Cell) : Cursor → List Observation → Option Cursor
  | s,[] => some s
  | s,a::rest => (one dispose rows s a).bind (fun u => steps dispose rows u rest)

theorem same (rep : Represents rows (ws.map encode)) (s : Cursor) (xs : List Observation)
    (bound : s.consumed ≤ ws.length) : steps PermitNative.retire rows s xs = PermitMir.steps ws s xs := by
  have width := PermitRows.width rep
  rw [List.length_map] at width
  induction xs generalizing s with
  | nil => rfl
  | cons a xs ih =>
    rw [steps,PermitMir.steps,normal_return rep _ _ bound,PermitMir.advance width bound]
    exact ih _ (WritePermits.bounded bound [a])

def finalize (dispose : Exit) (rows : Rows Cell) (xs : List Observation) : Option PermitMir.Answer :=
  (steps dispose rows WritePermits.start xs).bind (PermitMir.finish (PermitRows.length rows))

theorem sealed (rep : Represents rows (ws.map encode)) (xs : List Observation) :
    finalize PermitNative.retire rows xs = (PermitMir.steps ws WritePermits.start xs).bind (PermitMir.finish ws.length) := by
  rw [finalize,same rep _ _ (Nat.zero_le _),PermitRows.length_eq rep,List.length_map]

def execute (ws : List CaptureLedger.Row) (xs : List Observation) :=
  (PermitRows.build PermitRows.stride (ws.map encode)).bind (fun r => finalize PermitNative.retire r xs)

theorem agree (few : ws.length ≤ 2*(2^32-1)) (xs : List Observation) :
    execute ws xs = (PermitMir.steps ws WritePermits.start xs).bind (PermitMir.finish ws.length) := by
  obtain ⟨r,made⟩ := PermitRows.prepared (ws := ws.map encode) (by rw [List.length_map];exact few)
  rw [execute,made,Option.bind_some,sealed (PermitRows.built made)]

theorem accepted (few : ws.length ≤ 2*(2^32-1)) (xs : List Observation) :
    (∃ u, execute ws xs = some (u,PermitMir.Tag.ok)) ↔
      xs.map WritePermits.Attempt.write = ws ∧ ∀ a ∈ xs, a.applied = true := by
  rw [agree few,← PermitMir.accepted (by omega : ws.length < 2^64)]
  unfold PermitMir.decision
  cases (PermitMir.steps ws WritePermits.start xs).bind (PermitMir.finish ws.length) with
  | none => simp
  | some pair =>
    obtain ⟨s,t⟩ := pair
    cases t <;> simp

end Fastpq.Security.PermitExecution
