import FastpqCaptureLedger
import FastpqWriteOrder

/-! A complete account removal writes the supply first. Core prepares the
balance and supply in canonical order and exchanges the two writes, the
projection indices and the corresponding lifecycle entries. The original
preparation checks the burn arithmetic. The exchange checks the identity
of the account, its full starting amount, a zero balance result and the
matching supply key. It imposes no extra equation on the supply values. -/
-- Rust: crates/iroha_core/src/state/fastpq_quantity_write_plan.rs::pub(super) fn order_supply_before_complete_removal(
-- Rust: crates/iroha_core/src/state/fastpq_quantity_capture.rs::pub(crate) fn prepare_quantity_removal_candidate(
namespace Fastpq.Security.RemovalOrder
open CaptureLedger (World Writes mutate set amount)
open WritePermits (WorldKey Cursor Error start)
open GrantLookup (Key)
open TransferWire (Definition)
set_option maxHeartbeats 800000

abbrev Rows := List CaptureLedger.Row

/-- Physical order for a fresh plan whose projection index is canonical. -/
def ordering (removal : Option (Key × Nat)) (rows : Rows) : Option Rows :=
  match removal with
  | none => some rows
  | some (k,a) =>
    match rows with
    | [b,s] =>
      if b.key = .balance k ∧ b.before = a ∧ b.after = 0 ∧ s.key = .supply k.definition then
        some [s,b]
      else none
    | _ => none

variable {rows physical : Rows} {k : Key} {a b x y : Nat} {w v : World}

theorem ordering_iff : ordering (some (k,a)) rows = some physical ↔
    ∃ x y, rows = [⟨.balance k,a,0⟩,⟨.supply k.definition,x,y⟩] ∧
      physical = [⟨.supply k.definition,x,y⟩,⟨.balance k,a,0⟩] := by
  constructor
  · intro ok
    unfold ordering at ok
    simp only at ok
    split at ok
    · next bal sup =>
      split at ok
      · next checks =>
        cases ok
        obtain ⟨p,q,r,s⟩ := checks
        exact ⟨sup.before,sup.after,by rw [← p,← q,← r,← s],by rw [← p,← q,← r,← s]⟩
      · contradiction
    · contradiction
  · rintro ⟨i,j,rfl,rfl⟩
    simp [ordering]

structure Plan where
  writes : Rows
  order : List Nat
  lifecycles : Option (List FundedKey.Asset)
  cursor : Cursor

inductive Result where
  | refused (error : Error) (plan : Plan)
  | ready (plan : Plan)

def poison (p : Plan) := {p with cursor := {p.cursor with failed := true}}

/-- Each retained port has one lifecycle entry when the slice is present.
The successful branch has exactly two ports, so reversal exchanges them. -/
def swapped (p : Plan) (out : Rows) : Plan :=
  {p with writes := out, order := [1,0], lifecycles := p.lifecycles.map List.reverse}

def attempt (p : Plan) (id : Key) (q : Nat) : Result :=
  if p.cursor.failed || p.cursor.consumed != 0 then .refused .exhausted (poison p)
  else if p.order ≠ [0,1] then .refused .mismatch (poison p)
  else match ordering (some (id,q)) p.writes with
    | none => .refused .mismatch (poison p)
    | some out => .ready (swapped p out)

variable {p u : Plan} {err : Error}

theorem fresh (c : Cursor) : (c.failed || c.consumed != 0) = false ↔ c = start := by
  cases c
  simp [start,and_comm]

theorem exhausted : attempt p k a = .refused .exhausted (poison p) ↔ p.cursor ≠ start := by
  by_cases h : p.cursor = start
  · by_cases idx : p.order = [0,1]
    · cases ho : ordering (some (k,a)) p.writes <;> simp [attempt,h,start,idx,ho]
    · simp [attempt,h,start,idx]
  · have busy : (p.cursor.failed || p.cursor.consumed != 0) = true := by
      cases eq : (p.cursor.failed || p.cursor.consumed != 0) with
      | false => exact False.elim (h ((fresh _).mp eq))
      | true => rfl
    simp [attempt,busy,h]

theorem ready : attempt p k a = .ready u ↔
    p.cursor = start ∧ p.order = [0,1] ∧
    ∃ out, ordering (some (k,a)) p.writes = some out ∧ u = swapped p out := by
  by_cases h : p.cursor = start
  · by_cases idx : p.order = [0,1]
    · cases ho : ordering (some (k,a)) p.writes <;> simp [attempt,h,start,idx,ho,eq_comm]
    · simp [attempt,h,start,idx]
  · rw [exhausted.mpr h]
    simp [h]

theorem mismatch : attempt p k a = .refused .mismatch (poison p) ↔
    p.cursor = start ∧ (p.order ≠ [0,1] ∨ ordering (some (k,a)) p.writes = none) := by
  by_cases h : p.cursor = start
  · by_cases idx : p.order = [0,1]
    · cases ho : ordering (some (k,a)) p.writes <;> simp [attempt,h,start,idx,ho]
    · simp [attempt,h,start,idx]
  · rw [exhausted.mpr h]
    simp [h]

theorem poisoned (fail : attempt p k a = .refused err u) :
    u = poison p ∧ WritePermits.finish u.writes u.cursor = some .mismatch ∧
      ∀ id q, attempt u id q = .refused .exhausted u := by
  have same : u = poison p := by
    unfold attempt at fail
    split at fail
    · cases fail; rfl
    · split at fail
      · cases fail; rfl
      · split at fail <;> cases fail
        rfl
  subst u
  exact ⟨rfl,rfl,fun _ _ => rfl⟩

theorem exchanged (pass : attempt p k a = .ready u) :
    u.cursor = start ∧ u.order = [1,0] ∧
      (∀ i j, p.lifecycles = some [i,j] → u.lifecycles = some [j,i]) ∧
      (p.lifecycles = none → u.lifecycles = none) ∧
      ∀ id q, attempt u id q = .refused .mismatch (poison u) := by
  obtain ⟨fresh_,_,out,_,rfl⟩ := ready.mp pass
  exact ⟨fresh_,rfl,fun i j h => by simp [swapped,h],fun h => by simp [swapped,h],
    fun _ _ => mismatch.mpr ⟨fresh_,.inl (by simp [swapped])⟩⟩

def freshPlan (rank : WorldKey → Nat) (rs : Rows) (ls : Option (List FundedKey.Asset)) : Plan :=
  ⟨rs,(WriteOrder.keyOrder (fun row => rank row.key) rs).map Fin.val,ls,start⟩

theorem canonical {rank : WorldKey → Nat} (ls : Option (List FundedKey.Asset))
    (lt : rank (.balance k) < rank (.supply k.definition)) :
    ordering (some (k,a)) rows = some physical ↔
      ∃ out, attempt (freshPlan rank rows ls) k a = .ready out ∧ out.writes = physical := by
  constructor
  · intro ordered
    refine ⟨_,ready.mpr ⟨rfl,?_,physical,ordered,rfl⟩,rfl⟩
    obtain ⟨i,j,rfl,_⟩ := ordering_iff.mp ordered
    have idx := WriteOrder.supply_first (rank := fun r : CaptureLedger.Row => rank r.key)
      (balance := ⟨.balance k,a,0⟩) (supply := ⟨.supply k.definition,i,j⟩) lt
    simp only [freshPlan,idx.1]
    rfl
  · rintro ⟨out,pass,rfl⟩
    obtain ⟨_,_,rs,ok,rfl⟩ := ready.mp pass
    exact ok

theorem projections {rank : WorldKey → Nat}
    (lt : rank (.balance k) < rank (.supply k.definition))
    (ok : ordering (some (k,a)) rows = some physical) :
    WriteOrder.ordered (fun r => rank r.key) physical =
      WriteOrder.ordered (fun r => rank r.key) rows := by
  obtain ⟨i,j,rfl,rfl⟩ := ordering_iff.mp ok
  exact (WriteOrder.supply_first (rank := fun r : CaptureLedger.Row => rank r.key)
    (balance := ⟨.balance k,a,0⟩) (supply := ⟨.supply k.definition,i,j⟩) lt).2.2

private theorem at_balance :
    Writes w (⟨.balance k,a,b⟩ :: rows) v ↔
    ∃ n : Option Nat, amount w k = a ∧ n.getD 0 = b ∧
      Writes {w with balances := set w.balances k n} rows v := by
  constructor
  · intro run
    cases run with
    | @cons _ _ _ act _ _ one tail =>
      cases act <;> simp only [mutate] at one <;> try split at one
      all_goals simp only [Option.some.injEq,Prod.mk.injEq,WritePermits.Write.mk.injEq,
        WorldKey.balance.injEq,reduceCtorEq,false_and] at one
      all_goals try contradiction
      obtain ⟨⟨rfl,rfl,rfl⟩,rfl⟩ := one
      exact ⟨_,rfl,rfl,tail⟩
  · rintro ⟨n,rfl,rfl,rest⟩
    exact .cons (m := .balance k n) rfl rest

private theorem at_supply {d : Definition} :
    Writes w (⟨.supply d,x,y⟩ :: rows) v ↔
    (∃ token, w.token d = some token) ∧ w.supply d = x ∧
      Writes {w with supply := set w.supply d y} rows v := by
  constructor
  · intro run
    cases run with
    | @cons _ _ _ act _ _ one tail =>
      cases act <;> simp only [mutate] at one <;> try split at one
      all_goals simp only [Option.some.injEq,Prod.mk.injEq,WritePermits.Write.mk.injEq,
        WorldKey.supply.injEq,reduceCtorEq,false_and] at one
      all_goals try contradiction
      obtain ⟨⟨rfl,rfl,rfl⟩,rfl⟩ := one
      exact ⟨⟨_,by assumption⟩,rfl,tail⟩
  · rintro ⟨⟨i,token⟩,rfl,rest⟩
    exact .cons (m := .supply d y) (by simp [mutate,token]) rest

/-- The balance mutation retains its exact optional representation,
including deletion. It changes neither supply nor the live token. -/
theorem commute (ok : Writes w [⟨.supply k.definition,x,y⟩,⟨.balance k,a,b⟩] v) :
    Writes w [⟨.balance k,a,b⟩,⟨.supply k.definition,x,y⟩] v := by
  obtain ⟨live,old,rest⟩ := at_supply.mp ok
  obtain ⟨n,before,after,done⟩ := at_balance.mp rest
  exact at_balance.mpr ⟨n,before,after,at_supply.mpr ⟨live,old,done⟩⟩

theorem original {removal : Option (Key × Nat)}
    (reordered : ordering removal rows = some physical) (done : Writes w physical v) :
    Writes w rows v := by
  rcases removal with _|⟨id,q⟩
  · cases reordered
    exact done
  · obtain ⟨_,_,rfl,rfl⟩ := ordering_iff.mp reordered
    exact commute done

end Fastpq.Security.RemovalOrder
