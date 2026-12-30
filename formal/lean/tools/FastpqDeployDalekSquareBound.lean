import FastpqDeployDalekLoop

/-! Scalar width through the linked Dalek squaring loop. The branch
status checks change no register, even for a mismatched counter. -/
namespace Fastpq.Security.DeployDalekSquare
open DeployDalekMachine (State size op)
open DeployDalekDecode (decode reg)
open DeployDalekLoop (quiet plain)
open DeployDalekCalls (noneLeft next body repeatBody)
set_option maxRecDepth 24000
set_option maxHeartbeats 600000

private def Words (s : State) : Prop :=
  s.g.size = 32 ∧ ∀ i, i < 32 → s.raw i < size

private theorem putWords (s : State) (d x : Nat) (h : Words s) (hd : d < 31) :
    Words (s.put d x) := by
  simp only [State.put,show d ≠ 31 by omega,↓reduceIte,State.base,Words,
    Array.size_setIfInBounds,h.1,true_and]
  intro i hi
  by_cases he : i = d
  · subst i
    simp only [State.raw,Array.getElem?_setIfInBounds_self,show d < s.g.size by
      rw [h.1];exact hi]
    exact Nat.mod_lt _ (by decide)
  · simp only [State.raw,Array.getElem?_setIfInBounds_ne (Ne.symm he)]
    exact h.2 i hi

private theorem nextWords (p w : Nat) (s : State) (h : Words s) (ok : quiet w = true) :
    Words (next noneLeft p w s) := by
  simp only [quiet,Bool.and_eq_true,decide_eq_true_eq] at ok
  obtain ⟨⟨⟨⟨kind,_⟩,_⟩,_⟩,d⟩ := ok
  have put (v : Nat) := putWords s (reg w 0) v h (by omega)
  unfold next
  generalize decode w = k at kind ⊢
  cases k <;> try cases kind
  all_goals simp only [op]; exact put _

private theorem blockWords (p : Nat) (s : State) (xs : List (Nat × Nat)) (h : Words s)
    (ok : xs.all (fun wi => quiet wi.1) = true) :
    Words (xs.foldl (fun q (w,i) => next noneLeft (p+4*i) w q) s) := by
  induction xs generalizing s with
  | nil => exact h
  | cons wi xs ih =>
    obtain ⟨w,i⟩ := wi
    simp only [List.all_cons,Bool.and_eq_true] at ok
    exact ih _ (nextWords (p+4*i) w s h ok.1) ok.2

private theorem subsWords (s : State) (h : Words s) : Words (DeployDalekLoop.subs s) :=
  putWords s 1 ((s.x 1%DeployDalekMachine.half + DeployDalekMachine.half-1)%DeployDalekMachine.half)
    h (by decide)

private theorem checkWords (s : State) (b : Bool) (h : Words s) : Words (s.check b) := h

private theorem bodyWords (s : State) (h : Words s) : Words (body s) := by
  have hw : Words (DeployDalekLoop.prefixState s) :=
    blockWords (DeployDalekLoop.pc 5) s DeployDalekLoop.rows h DeployDalekLoop.checked.1
  rw [DeployDalekLoop.countdown]
  exact subsWords _ hw

private theorem repeatedWords (s : State) (n : Nat) (h : Words s) :
    Words (repeatBody n s) := by
  induction n generalizing s with
  | zero => exact h
  | succ n ih =>
    rw [repeatBody]
    exact ih _ (checkWords _ _ (bodyWords s h))

theorem bounded (s : State) (n : Nat) (width : s.g.size = 32)
    (init : ∀ i, i < 32 → s.raw i < size) :
    ∀ i, i < 32 → (DeployDalekCalls.repeatBody n s).raw i < size :=
  (repeatedWords s n ⟨width,init⟩).2

/-- macOS preserves X18 as a platform register. Check every arithmetic
destination separately from the wider live-register set in Loop.Frame. -/
def noPlatform (w : Nat) := plain (decode w) && reg w 0 != 18

theorem destinations : DeployDalekLoop.rows.all (fun wi => noPlatform wi.1) = true := by
  decide +kernel

private theorem nextPlatform (p w : Nat) (s : State) (ok : noPlatform w = true) :
    (next noneLeft p w s).raw 18 = s.raw 18 := by
  simp only [noPlatform,Bool.and_eq_true,bne_iff_ne] at ok
  obtain ⟨kind,d⟩ := ok
  have keep (v : Nat) : (s.put (reg w 0) v).raw 18 = s.raw 18 := by
    unfold State.put
    split
    · rfl
    · simp only [State.raw,State.base,Array.getElem?_setIfInBounds_ne d]
  unfold next
  generalize decode w = k at kind ⊢
  cases k <;> try cases kind
  all_goals simp only [op]; exact keep _

private theorem blockPlatform (p : Nat) (s : State) (xs : List (Nat × Nat))
    (ok : xs.all (fun wi => noPlatform wi.1) = true) :
    (xs.foldl (fun q (w,i) => next noneLeft (p+4*i) w q) s).raw 18 = s.raw 18 := by
  induction xs generalizing s with
  | nil => rfl
  | cons wi xs ih =>
    obtain ⟨w,i⟩ := wi
    simp only [List.all_cons,Bool.and_eq_true] at ok
    exact (ih _ ok.2).trans (nextPlatform (p+4*i) w s ok.1)

private theorem subsPlatform (s : State) :
    (DeployDalekLoop.subs s).raw 18 = s.raw 18 := by
  simp only [DeployDalekLoop.subs,State.put,State.base,State.raw,Nat.reduceEqDiff,
    ↓reduceIte,Array.getElem?_setIfInBounds_ne (by decide : 1 ≠ 18)]

private theorem bodyPlatform (s : State) (b : Bool) :
    ((body s).check b).raw 18 = s.raw 18 := by
  have check (u : State) : (u.check b).raw 18 = u.raw 18 := rfl
  rw [check,DeployDalekLoop.countdown,subsPlatform]
  exact blockPlatform (DeployDalekLoop.pc 5) s DeployDalekLoop.rows destinations

theorem platform (s : State) (n : Nat) :
    (DeployDalekCalls.repeatBody n s).raw 18 = s.raw 18 := by
  induction n generalizing s with
  | zero => rfl
  | succ n ih =>
    rw [repeatBody]
    exact (ih _).trans (bodyPlatform s _)

#print axioms destinations
#print axioms platform
#print axioms bounded
end Fastpq.Security.DeployDalekSquare
