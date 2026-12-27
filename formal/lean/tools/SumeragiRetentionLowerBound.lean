import Sumeragi.RetentionLowerBound

/-! A small executable projection and kernel-checked positive and negative controls. -/
open Sumeragi Sumeragi.RetentionLowerBound
open Sumeragi.ExclusionTrace (H value abc abd)

open Sumeragi.BodyRetention

-- The cut hypotheses have an explicit model with no lock and no extra pins.
private def record (n : Nat) : Decision :=
  ⟨none, none, fun _ => false, fun b => if b < n then some b else none⟩

private theorem records {n p : Nat} (small : p < 2) :
    ∀ t v x, (H n false).events p t = .prepare v x → Tracked (record n) v x := by
  intro t v x sig
  by_cases lt : t < 2*n
  · by_cases even : t % 2 = 0
    · have eq : t/2 = v ∧ value (t/2) = x := by
        simpa [H, ExclusionTrace.localEvent, show p < 3 by omega, lt, even, small] using sig
      obtain ⟨rfl, rfl⟩ := eq
      exact ⟨t/2, by simp [record, value, show t/2 < n by omega], Nat.le_refl _⟩
    simp [H, ExclusionTrace.localEvent, show p < 3 by omega, lt, even] at sig
  simp [H, ExclusionTrace.localEvent, show p < 3 by omega, lt] at sig

private theorem intact (n : Nat) :
    ∀ b s, (record n).signed b = some s → releasable (record n) b = false →
    b ∈ List.range n := by
  intro b s signed _
  by_cases lt : b < n
  · exact List.mem_range.mpr lt
  simp [record, lt] at signed

-- The third honest member has an empty store. Even a cooperating D would
-- still need a fresh slot at A or B. This is the modeled cut only.
example :
    ¬ ∃ q : Quorum ExclusionTrace.c, ∀ p ∈ q,
      (if p < 2 then List.range 4090 else []).length < 4096 - 6 := by
  have cut := blocked (fun _ => record 4090) (fun p => if p < 2 then List.range 4090 else [])
    (by intro p hp v x lock; cases lock) (fun _ hp => records hp)
    (by intro p hp; simp only [if_pos hp]; exact intact _)
  exact cut.2.2

-- Coverage is sharp and concerns distinct bodies, not the number of list entries.
example : Covers 3 [2, 0, 1] := by
  apply (exactCoverage _).mpr
  intro k lt
  simp
  omega

example : ¬ Covers 3 [0, 0, 2] := by
  intro h
  have needed := (exactCoverage _).mp h 1 (by decide)
  simp at needed

example : ¬ Covers 4091 (List.range 4090) :=
  finiteLimit 4090 _ (by simp)

example : ∀ x, ¬ PrepareQC (H 32 false) 0 x := ExclusionTrace.tooFew

example : (laterTC (n:=32) (k:=0) (by decide)).high = some (0, value 0) := rfl
example : (laterTC (n:=32) (k:=31) (by decide)).high = some (31, value 31) := rfl

def main : IO Unit := do
  let n := 32
  for k in [:n] do
    if h : k < n then
      let alt := disclosed n k
      for p in [:3] do
        for t in [:2*n] do
          unless alt.events p t == (H n false).events p t do
            throw (IO.userError "honest signing prefix changed")
      for p in [0, 1, 3] do
        unless abd.bitmap p && alt.events p (2*k) == .prepare k (value k) do
          throw (IO.userError "missing original Prepare")
      unless alt.events 3 (2*n) == .timeout n (some k) &&
          (laterTC h).high == some (k, value k) do
        throw (IO.userError "delayed TC lost the old high")
      for e in [:n] do
        if he : e < n then
          let old := emptyTC (k:=k) he
          unless old.high == none do
            throw (IO.userError "prior TC already disclosed the high")
          for p in [:3] do
            unless abc.bitmap p && old.signers.bitmap p &&
                alt.events p (2*e+1) == .timeout e none do
              throw (IO.userError "missing honest empty-high timeout")
  IO.println "32 distinct delayed-high alternatives, 6144 matching honest event slots, 1024 earlier empty-high TCs"
