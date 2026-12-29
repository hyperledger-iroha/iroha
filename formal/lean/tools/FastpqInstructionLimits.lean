import FastpqInstructionDebit

/-! Exact resource limits for a compact transfer on the ordinary synchronous
path. A refusal preserves the completed operations preceding its failing gate
or counter walk. -/
namespace Fastpq.Security.InstructionLimits
open InstructionDebit
open InstructionShape (sizes)
open PaymentScalars (Bases)
open FieldDebit (Tls)
open Fastpq.Security.Runtime (Address Store)
set_option maxHeartbeats 1400000
set_option maxRecDepth 8192

def eligible (bases : Bases) (grant : Nat → Bool) (s : Tls)
    (width : Nat) (regional : Bool) (native : Nat) : Prop :=
  let e := extra width regional
  250 + e ≤ SignatureCharge.limit s ∧
  214 + e ≤ SignatureCharge.ceiling s.thread.store (Runtime.visible s.active.chain) ∧
  PaymentScalars.depth bases (if regional then 5 else 3) s = true ∧
  grant 16 = true ∧ grant 50 = true ∧ (8 < native → grant native = true)

private theorem gates {bases grant s} {w n : Nat} (regional : Bool) (hw : w ≤ 64) :
    checks (policy bases grant s) (program (sizes w regional n)) = true ↔
      eligible bases grant s w regional n := by
  cases regional <;> by_cases big : 8 < n <;>
    simp only [program,inside,field,owned,sequence,vector,magnitude,sizes,extra,big,checks,
      policy,eligible,PaymentScalars.depth,List.cons_append,List.nil_append,
      Bool.false_eq_true,↓reduceIte,Bool.and_eq_true,decide_eq_true_eq,true_implies,
      false_implies,and_true] <;>
    constructor <;> simp only [and_imp] <;> intros <;>
      repeat' first | apply And.intro | assumption | omega

theorem valid_iff {x : TransferWire.Fields} {bases grant ptr s} (ok : TransferWire.Valid x) :
    valid bases grant ptr (TransferWire.encode x) s = true ↔
      eligible bases grant s x.amount.width x.scope.isSome (InstructionShape.cost x) := by
  rw [valid,InstructionShape.encoded ok,gates _ ok.2.2.1.1]

private theorem decision {a b : Bool × Store} {p : Bool}
    (h : ∀ t, a = (true,t) ↔ b = (true,t) ∧ p = true) :
    a.1 = true ↔ b.1 = true ∧ p = true := by
  constructor
  · intro ok
    obtain ⟨paid,admitted⟩ := (h a.2).mp (Prod.ext ok rfl)
    exact ⟨congrArg Prod.fst paid,admitted⟩
  · rintro ⟨paid,admitted⟩
    exact congrArg Prod.fst ((h b.2).mpr ⟨Prod.ext paid rfl,admitted⟩)

theorem effect_iff {bases grant ptr bs s} :
    (effect bases grant ptr bs s).1 = true ↔
      CompoundDebit.Fits (CompoundDebit.total (attempts bs)) s.thread.store s.active.ids ∧
      valid bases grant ptr bs s = true := by
  have uniq : s.active.ids.Nodup := Runtime.layers_nodup _ _
  rw [← CompoundDebit.run_iff uniq]
  exact decision fun _ => success

theorem accepted {x : TransferWire.Fields} {bases grant ptr s} (ok : TransferWire.Valid x) :
    (effect bases grant ptr (TransferWire.encode x) s).1 = true ↔
      CompoundDebit.Fits (price x.amount.width x.scope.isSome (InstructionShape.cost x))
        s.thread.store s.active.ids ∧
      eligible bases grant s x.amount.width x.scope.isSome (InstructionShape.cost x) := by
  rw [effect_iff,charges ok,valid_iff ok]

/-- A policy check writes nothing. A refused debit can leave an earlier
owner charged. Use the store returned by reserve in that case. -/
def refused (p : Gate → Bool) (ids : List Address) (u t : Store) : Op → Prop
  | .inl g => p g = false ∧ t = u
  | .inr d => Runtime.reserve d.1 d.2 u ids = (false,t)

private theorem first_failure {p : Gate → Bool} {ids : List Address}
    {ops : List Op} {st t : Store} (bad : walk p ids ops st = (false,t)) :
    ∃ pre op tail u, ops = pre ++ op::tail ∧ walk p ids pre st = (true,u) ∧
      refused p ids u t op := by
  induction ops generalizing st with
  | nil => cases bad
  | cons op ops ih =>
    cases op with
    | inl g =>
      cases test : p g
      · simp only [walk,test,Bool.false_eq_true,↓reduceIte,Prod.mk.injEq,true_and] at bad
        exact ⟨[],.inl g,ops,st,rfl,rfl,test,bad.symm⟩
      · simp only [walk,test,↓reduceIte] at bad
        obtain ⟨pre,op,tail,u,eq,paid,fail⟩ := ih bad
        exact ⟨.inl g::pre,op,tail,u,by rw [eq,List.cons_append],by simp [walk,test,paid],fail⟩
    | inr d =>
      rw [walk] at bad
      cases step : Runtime.reserve d.1 d.2 st ids with
      | mk yes v =>
        rw [step] at bad
        cases yes
        · cases bad
          exact ⟨[],.inr d,ops,st,rfl,rfl,step⟩
        · obtain ⟨pre,op,tail,u,eq,paid,fail⟩ := ih bad
          exact ⟨.inr d::pre,op,tail,u,by rw [eq,List.cons_append],by simp [walk,step,paid],fail⟩

private theorem through {p : Gate → Bool} {ids : List Address} {pre : List Op}
    {st u : Store} (ok : walk p ids pre st = (true,u)) (suffix : List Op) :
    walk p ids (pre ++ suffix) st = walk p ids suffix u := by
  induction pre generalizing st with
  | nil => cases ok; rfl
  | cons op ops ih =>
    rw [List.cons_append]
    cases op with
    | inl g =>
      cases test : p g
      · simp [walk,test] at ok
      · simp only [walk,test,↓reduceIte] at ok ⊢
        exact ih ok
    | inr d =>
      rw [walk] at ok ⊢
      cases step : Runtime.reserve d.1 d.2 st ids with
      | mk yes v =>
        rw [step] at ok
        cases yes
        · cases ok
        · exact ih ok

/-- Exact stopping point on a canonical child. In particular the byte
reservation preceding an allocator rejection is part of the paid prefix. -/
theorem refusal {bases grant ptr bs s t} :
    effect bases grant ptr bs s = (false,t) ↔
    ∃ pre op tail u,
      program (InstructionShape.read bs) = pre ++ op::tail ∧
      CompoundDebit.run (debits pre) s.thread.store s.active.ids = (true,u) ∧
      checks (policy bases grant s) pre = true ∧
      refused (policy bases grant s) s.active.ids u t op := by
  constructor
  · intro bad
    obtain ⟨pre,op,tail,u,eq,paid,fail⟩ := first_failure bad
    obtain ⟨done,tests⟩ := walk_iff.mp paid
    exact ⟨pre,op,tail,u,eq,done,tests,fail⟩
  · rintro ⟨pre,op,tail,u,eq,done,tests,fail⟩
    rw [effect,eq,through (walk_iff.mpr ⟨done,tests⟩)]
    cases op with
    | inl g =>
      obtain ⟨stop,rfl⟩ := fail
      simp [walk,stop]
    | inr d =>
      unfold refused at fail
      simp [walk,fail]

end Fastpq.Security.InstructionLimits
