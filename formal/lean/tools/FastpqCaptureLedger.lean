import FastpqWritePermits

/-! Typed writes as observed by Core. The caller provides the mutation
requests, never their preimages. Missing balances read as zero. Live
definition lookup supplies the incarnation and the old supply. The model
projects numeric values in 10⁻²⁸ units and keeps physical balance presence
separate. A failed capture does not undo the original business write. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_storage.rs::pub(super) fn write_balance(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_storage.rs::pub(super) fn write_supply(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_storage.rs::pub(super) fn retire_definition(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::fn visit_ports<'a>(
namespace Fastpq.Security.CaptureLedger
open WritePermits (WorldKey Write Attempt)
open FundedTape (Op Tape)
open TransferWire (Definition)
open GrantLookup (Key)
open SourceAdmission (Hash)
set_option maxHeartbeats 1300000
set_option maxRecDepth 8192

abbrev Row := Write WorldKey
abbrev Observation := Attempt WorldKey

structure World where
  balances : Key → Option Nat
  supply : Definition → Nat
  token : Definition → Option Hash

def amount (w : World) (k : Key) := (w.balances k).getD 0

def project (w : World) : WorldKey → Nat
  | .balance k => amount w k
  | .supply d => w.supply d
  | .retire a => w.supply a.definition

def set {K V : Type} [DecidableEq K] (f : K → V) (k : K) (v : V) :=
  fun j => if j = k then v else f j

inductive Mutation where
  | balance (k : Key) (after : Option Nat)
  | supply (d : Definition) (after : Nat)
  | retire (d : Definition)

def mutate (w : World) : Mutation → Option (Row × World)
  | .balance k after =>
    some (⟨.balance k,amount w k,after.getD 0⟩,{w with balances := set w.balances k after})
  | .supply d after =>
    match w.token d with
    | none => none
    | some _ => some (⟨.supply d,w.supply d,after⟩,{w with supply := set w.supply d after})
  | .retire d =>
    match w.token d with
    | none => none
    | some i => some (⟨.retire ⟨d,i⟩,w.supply d,0⟩,
        {w with supply := set w.supply d 0,token := set w.token d none})

/-- Observe the actual storage calls. The Boolean records whether the
mutation owner reached the permit acknowledgement. Only the successful
path can be sealed. Storage rollback belongs to the enclosing transaction. -/
def observe (w : World) : List (Mutation × Bool) → Option (List Observation × World)
  | [] => some ([],w)
  | (m,ack)::xs => do
    let (r,u) ← mutate w m
    let (rs,v) ← observe u xs
    return (⟨r,ack⟩::rs,v)

inductive Writes : World → List Row → World → Prop
  | nil (w) : Writes w [] w
  | cons {w u v m r rs} (one : mutate w m = some (r,u)) (tail : Writes u rs v) :
    Writes w (r::rs) v

variable {w u v : World} {rs xs ys : List Row} {events : List (Mutation × Bool)}
  {observed : List Observation}

theorem reads {m r} (ok : mutate w m = some (r,v)) :
    project w r.key = r.before ∧ project v r.key = r.after := by
  cases m with
  | balance k n => cases ok; simp [project,amount,set]
  | supply d n =>
    simp only [mutate] at ok
    split at ok <;> cases ok
    simp [project,set]
  | retire d =>
    simp only [mutate] at ok
    split at ok <;> cases ok
    simp [project,set]

theorem recorded (ok : observe w events = some (observed,v)) :
    Writes w (observed.map Attempt.write) v := by
  induction events generalizing w observed with
  | nil => cases ok; exact .nil _
  | cons a xs ih =>
    obtain ⟨m,ack⟩ := a
    rw [observe] at ok
    obtain ⟨⟨r,x⟩,one,rest⟩ := Option.bind_eq_some_iff.mp ok
    obtain ⟨⟨tail,z⟩,more,last⟩ := Option.bind_eq_some_iff.mp rest
    cases last
    exact .cons one (ih more)

theorem sealed (ok : observe w events = some (observed,v))
    (pass : WritePermits.accepted rs observed = true) :
    Writes w rs v ∧ ∀ a ∈ observed, a.applied = true := by
  obtain ⟨eq,all⟩ := WritePermits.exact_writes pass
  rw [← eq]
  exact ⟨recorded ok,all⟩

theorem split {w v : World} (ok : Writes w (xs ++ ys) v) :
    ∃ m, Writes w xs m ∧ Writes m ys v := by
  induction xs generalizing w with
  | nil => exact ⟨w,.nil _,ok⟩
  | cons a xs ih =>
    cases ok with
    | cons one tail =>
      obtain ⟨m,x,y⟩ := ih tail
      exact ⟨m,.cons one x,y⟩

theorem balance {k a b} (ok : Writes w (⟨.balance k,a,b⟩::rs) v) :
    ∃ m, amount w k = a ∧ amount m k = b ∧
      (∀ j, j ≠ k → m.balances j = w.balances j) ∧
      m.supply = w.supply ∧ m.token = w.token ∧ Writes m rs v := by
  cases ok with
  | @cons _ m _ act _ _ one tail =>
    refine ⟨m,(reads one).1,(reads one).2,?_,?_,?_,tail⟩ <;>
      cases act <;> simp only [mutate] at one <;>
      try split at one
    all_goals cases one
    all_goals first | rfl | exact fun j ne => by simp [set,ne]

theorem supply {k a b} (ok : Writes w (⟨.supply k,a,b⟩::rs) v) :
    ∃ m, w.supply k = a ∧ m.supply k = b ∧
      (∀ j, j ≠ k → m.supply j = w.supply j) ∧
      m.balances = w.balances ∧ m.token = w.token ∧ Writes m rs v := by
  cases ok with
  | @cons _ m _ act _ _ one tail =>
    refine ⟨m,(reads one).1,(reads one).2,?_,?_,?_,tail⟩ <;>
      cases act <;> simp only [mutate] at one <;>
      try split at one
    all_goals cases one
    all_goals first | rfl | exact fun j ne => by simp [set,ne]

theorem retired {a} (ok : Writes w [⟨.retire a,0,0⟩] v) :
    w.token a.definition = some a.token ∧ w.supply a.definition = 0 ∧
    v = {w with supply := set w.supply a.definition 0,token := set w.token a.definition none} := by
  cases ok with
  | @cons _ _ _ act _ _ one tail =>
    cases tail
    cases act <;> simp only [mutate] at one <;> try split at one
    all_goals simp only [Option.some.injEq,Prod.mk.injEq,Write.mk.injEq,
      WorldKey.retire.injEq,reduceCtorEq,false_and] at one
    all_goals try contradiction
    obtain ⟨⟨rfl,z,_⟩,rfl⟩ := one
    exact ⟨by assumption,z,rfl⟩

/-- Core merges the two storage writes of a self-transfer. Both arithmetic
legs remain in the archived effect. Retirement consumes one erasure. -/
def visit : Op → List Row
  | .transfer i l j r q =>
    if i = j ∧ l = r then [⟨.balance l,q.before₀.raw,q.after₁.raw⟩]
    else [⟨.balance l,q.before₀.raw,q.after₀.raw⟩,⟨.balance r,q.before₁.raw,q.after₁.raw⟩]
  | .mint _ k q | .burn _ k q =>
    [⟨.balance k,q.before₀.raw,q.after₀.raw⟩,⟨.supply k.definition,q.before₁.raw,q.after₁.raw⟩]
  | .retire a => [⟨.retire a,0,0⟩]

def plan (t : Tape) := t.flatMap (fun e => visit e.op)

theorem concat (xs ys : Tape) : plan (xs ++ ys) = plan xs ++ plan ys :=
  List.flatMap_append

theorem self (i k q) :
    visit (.transfer i k i k q) = [⟨.balance k,q.before₀.raw,q.after₁.raw⟩] := by
  simp [visit]

end Fastpq.Security.CaptureLedger
