import Fastpq.Security.TraceCalls

/-! The scheduler parameters cover all interleavings of the translated
workers. Recover one sequence of turns for each level of each tree from
a completed trace. The correspondence preserves order and multiplicity. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn verify_parallel_with<
-- Rust: crates/fastpq_prover/src/backend/merkle_multiproof.rs::fn reconstruct<

namespace Fastpq.Security.TraceCalls
open Oracle VerifierSchedule VerifierLog MerkleExecution

theorem turns {workers : List Table} {d : Table} (done : Drain workers d) :
    ∃ order, interleave order workers = d := by
  induction done with
  | done empty => exact ⟨[],empty⟩
  | @emit before head lane after rest _ ih =>
    obtain ⟨order,h⟩ := ih
    refine ⟨before.length :: order,?_⟩
    rw [interleave,List.drop_left,List.take_left]
    exact congrArg (head :: ·) h

abbrev Jobs := Nat → Nat → Option (Nat × List Nat)

private theorem level_choice {ctx t l xs before after d}
    (done : Level ctx t l xs before after d) :
    ∃ choice, ∀ (s : Scheduler) id, s id l (jobs xs).length = choice →
      emit s id ctx t l xs before after = d := by
  cases done with
  | serial h =>
    refine ⟨none,?_⟩
    intro s id eq
    simp only [emit,eq,h,Option.getD_some]
  | @parallel w workers d h finished =>
    obtain ⟨order,run⟩ := turns finished
    refine ⟨some (w,order),?_⟩
    intro s id eq
    rw [List.append_assoc] at h
    simp only [emit,eq,h,Option.getD_some,run]

private theorem choices {ctx t h l xs before d} (run : Upper ctx t h l xs before d) :
    ∃ plan : Jobs, ∀ (s : Scheduler) id, (∀ k, l ≤ k → s id k = plan k) →
      lift s id ctx t h l xs before = d := by
  induction run with
  | root => exact ⟨fun _ _ => none,fun _ _ _ => rfl⟩
  | @step h l xs before d rest done _ ih =>
    obtain ⟨front,first⟩ := level_choice done
    obtain ⟨behind,later⟩ := ih
    refine ⟨fun k => if k = l then fun _ => front else behind k,?_⟩
    intro s id eq
    rw [lift,first s id (by simp [eq l (Nat.le_refl _)]),later s id]
    intro k hk
    simp [eq k (by omega),show k ≠ l by omega]

private theorem plan {ctx t h xs d} (run : Opening ctx t h xs d) :
    ∃ job : Jobs, ∀ (s : Scheduler) id, s id = job → tree s id ctx t h xs = d := by
  obtain ⟨_,ok,rfl⟩ := run
  obtain ⟨job,done⟩ := choices ok
  refine ⟨job,?_⟩
  intro s id eq
  rw [tree,done s id (by intros; rw [eq])]

private theorem plans {K : Type} {ctx ts j rs d} (run : Layers (F := K) ctx ts j rs d) :
    ∃ schedule : Scheduler, ∀ s : Scheduler, (∀ k, j+2 ≤ k → s k = schedule k) →
      rounds s ctx ts j rs = d := by
  induction run with
  | done => exact ⟨fun _ _ _ => none,fun _ _ => rfl⟩
  | @step i r rs d rest auth _ ih =>
    obtain ⟨head,first⟩ := plan auth
    obtain ⟨tail,later⟩ := ih
    refine ⟨fun k => if k = i+2 then head else tail k,?_⟩
    intro s eq
    rw [rounds,first s (i+2) (by simp [eq _ (Nat.le_refl _)]),later s]
    intro k hk
    simp [eq k (by omega),show k ≠ i+2 by omega]

theorem exact {K : Type} (s : Attempt K) (q : Receipt) (d : Table) :
    Execution s q d ↔ ∃ schedule, record schedule s q = d := by
  constructor
  · rintro ⟨_,_,_,row,pair,fris,rfl⟩
    obtain ⟨a,ha⟩ := plan row
    obtain ⟨b,hb⟩ := plan pair
    obtain ⟨c,hc⟩ := plans fris
    let sched : Scheduler := fun i => if i = 0 then a else if i = 1 then b else c i
    refine ⟨sched,?_⟩
    rw [record,ha sched 0 rfl,hb sched 1 rfl,hc sched]
    intro k hk
    simp only [sched,if_neg (show k ≠ 0 by omega),if_neg (show k ≠ 1 by omega)]
  · rintro ⟨sched,rfl⟩
    exact execution sched s q

end Fastpq.Security.TraceCalls
