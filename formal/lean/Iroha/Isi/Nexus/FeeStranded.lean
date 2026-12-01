import Iroha.Isi.Nexus.FeeValue

/-! # Finding: a funded program that cannot activate keeps its vault forever

A new program is `staged`. It can be funded, but it can be paused only after it was active, and only
a paused or closing program can be withdrawn from. One staged revision blocks every other one, so a
revision whose budget cannot be met leaves no way out. -/

namespace Iroha.Isi.Nexus.Fee

/-- Some budget of the revision is not met by the vault. -/
def Revision.unready (s : State) (p : ProgramId) (v : Revision) : Prop :=
  ∃ b ∈ v.budgets, s.balance p b.asset < b.reserve + b.perTx

theorem stranded_counterexample {w w' : W} {p : ProgramId} {r : Program} {n : Nat} {v : Revision}
    (hp : w.fam.programs.get p = some r) (hl : r.lifecycle = .staged) (hs : r.staged = some n)
    (hv : w.fam.revisions.get (p, n) = some v) (hu : v.unready w.fam p) :
    (∀ a, (Pause.exec a p).run w ≠ .ok ((), w')) ∧
    (∀ a, (BeginClose.exec a p).run w ≠ .ok ((), w')) ∧
    (∀ a, (Close.exec a p).run w ≠ .ok ((), w')) ∧
    (∀ K a d q, (Withdraw.exec K a p d q).run w ≠ .ok ((), w')) ∧
    (∀ a m, m.program = p → (Stage.exec a m).run w ≠ .ok ((), w')) ∧
    (∀ a m q, (Activate.exec a p m q).run w ≠ .ok ((), w')) := by
  refine ⟨fun a h => ?_, fun a h => ?_, fun a h => ?_, fun K a d q h => ?_, fun a m hm h => ?_,
    fun a m q h => ?_⟩
  · obtain ⟨_, x, hx, e, _⟩ := (Pause.ok_iff ..).1 h
    rw [hp] at hx; cases hx; rw [hl] at e; cases e
  · obtain ⟨_, x, hx, e, _⟩ := (BeginClose.ok_iff ..).1 h
    rw [hp] at hx; cases hx; rw [hl] at e; cases e
  · obtain ⟨_, x, hx, hg, _⟩ := (Close.ok_iff ..).1 h
    rw [hp] at hx; cases hx
    have := hg.nth 0 rfl
    rw [hl] at this; cases this
  · obtain ⟨_, x, hx, hg, _⟩ := (Withdraw.ok_iff ..).1 h
    rw [hp] at hx; cases hx
    have := hg.nth 0 rfl
    rw [hl] at this; cases this
  · obtain ⟨_, x, hx, hg, _⟩ := (Stage.ok_iff ..).1 h
    rw [hm, hp] at hx; cases hx
    have := hg.nth 1 rfl
    rw [hs] at this; cases this
  · obtain ⟨x, hx, hf⟩ := Activate.funded h
    obtain ⟨_, y, hy, hm, _⟩ := (Activate.ok_iff ..).1 h
    rw [hp] at hy; cases hy
    rw [hs] at hm; cases hm
    rw [hv] at hx; cases hx
    obtain ⟨b, hb, hlt⟩ := hu
    have := hf b hb
    omega

end Iroha.Isi.Nexus.Fee
