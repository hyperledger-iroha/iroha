import Iroha.Isi.Custody.EscrowTypes

/-! Conditional escrow predicates, ordered opening validation, and single-use oracle evidence.
Timestamps and amounts are the natural-number images of the typed wire values. -/
namespace Iroha.Isi.Custody.Escrow

def Value.valid : Value → Bool
  | .text s => s.utf8ByteSize > 0 && s.utf8ByteSize ≤ 1024
  | _ => true

def Predicate.matchesValue : Predicate → Value → Bool
  | .equals v, x => v == x
  | .quantityAtMost m, .quantity q => q ≤ m
  | _, _ => false

structure ConditionsScan where
  ids : List String := []
  sequences : List Nat := []
  oracles : Nat := 0
  deadline : Option Nat := none

def scanCondition (l : Ledger) (now : Nat) (s : ConditionsScan) (c : Condition) :
    Option ConditionsScan := do
  guard (!s.ids.contains c.id)
  let s := {s with ids := c.id :: s.ids}
  match c with
  | .oracle _ who pred seqNo =>
    guard (s.oracles + 1 < 2^32)
    guard (!s.sequences.contains seqNo)
    guard (l.account who)
    if let .equals v := pred then guard v.valid
    return {s with oracles := s.oracles + 1, sequences := seqNo :: s.sequences}
  | .within _ duration =>
    guard s.deadline.isNone
    guard (now + duration < 2^64)
    return {s with deadline := some (now + duration)}

def deadline (l : Ledger) (now endAt : Nat) (cs : List Condition) : Option Nat := do
  let scan ← cs.foldlM (scanCondition l now) {}
  guard (scan.oracles != 0)
  guard (scan.sequences.mergeSort == (List.range scan.oracles).map (· + 1))
  let e := min endAt (scan.deadline.getD endAt)
  guard (now < e)
  return e

def pendingSeq (c : ConditionState) : Option Nat :=
  match c.condition with
  | .oracle _ _ _ n => if c.satisfied.isNone then some n else none
  | _ => none

def isWindow (c : ConditionState) : Bool :=
  match c.condition with | .within .. => true | _ => false

structure Evidence where
  id : String
  value : Value
  hash : Option Nat

structure OracleAt where
  index : Nat
  state : ConditionState
  who : AccountId
  pred : Predicate
  seqNo : Nat

def findOracle (r : Row) (id : String) : Option OracleAt := do
  let i ← r.conditions.findIdx? (fun x => x.condition.id == id)
  let s ← r.conditions[i]?
  let .oracle _ who pred n := s.condition | none
  return ⟨i,s,who,pred,n⟩

def evidenceAfter (r : Row) (atOracle : OracleAt) (a : AccountId) (now : Nat) (e : Evidence) : Row :=
  let recorded := {atOracle.state with
    satisfied := some now
    attestation := some ⟨a,e.value,e.hash,now⟩}
  let cs := r.conditions.set atOracle.index recorded
  let allOracles := cs.all (fun s => isWindow s || s.satisfied.isSome)
  let cs := if allOracles then cs.map (fun s =>
    if isWindow s then {s with satisfied := some now} else s) else cs
  {r with conditions := cs}

def allSatisfied (r : Row) : Bool := r.conditions.all (·.satisfied.isSome)

def closed (r : Row) (st : Status) (now : Nat) : Row :=
  {r with status := st, remaining := 0, closed := some now}

theorem matched_quantity_bound {q m} (h : Predicate.matchesValue (.quantityAtMost m) (.quantity q)) :
    q ≤ m := of_decide_eq_true h

theorem no_mixed_quantity_match (m : Nat) (s : String) :
    Predicate.matchesValue (.quantityAtMost m) (.text s) = false := rfl

end Iroha.Isi.Custody.Escrow
