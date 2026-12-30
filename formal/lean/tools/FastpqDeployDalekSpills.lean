import FastpqDeployDalekFlow

/-! A nonzero cell records an exact scalar word shared by the two
runs. The cell remains valid until a store overlaps it. Initialization
is a separate obligation of the successful execution proof. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekMachine (Mem State size load store)
open DeployDalekAbstract (unit span)
local notation "cell" => DeployDalekAbstract.slot
set_option maxRecDepth 16000
set_option maxHeartbeats 400000

def Pointers (cells : Nat) (m n : Mem) : Prop :=
  ∀ j, cell cells j ≠ 0 → ∃ v, v < size ∧ cell cells j = v+2 ∧
    (load m (j*8) 8).1 = v ∧ (load n (j*8) 8).1 = v

theorem Pointers.empty (m n : Mem) : Pointers 0 m n := by
  intro j h
  exact False.elim (h (by simp only [DeployDalekAbstract.slot,Nat.zero_div,Nat.zero_mod]))

theorem Pointers.loaded {cells : Nat} {m n : Mem} (h : Pointers cells m n)
    (p : Nat) (aligned : p%8 = 0) (nz : cell cells (p/8) ≠ 0) :
    ∃ v, v < size ∧ cell cells (p/8) = v+2 ∧ (load m p 8).1 = v ∧ (load n p 8).1 = v := by
  have got := h (p/8) nz
  rw [show p/8*8 = p by omega] at got
  exact got

private theorem fits (a : T) (p n i : Nat) : token a p n i < unit^span p n := by
  unfold token
  split
  · rename_i ok
    rw [show span p n = 1 by unfold span;omega,Nat.pow_one,T.x]
    split
    · decide
    · exact Nat.mod_lt _ (show 0 < unit by decide)
  · exact Nat.pow_pos (by decide)

/-- A single aligned scalar can restore a token. Vector stores, partial
overwrites and untracked sources invalidate the whole overlapping cell. -/
theorem spillCell (a : T) (p n i j : Nat) :
    cell (spilled a p n i) j =
      if j*8+8 ≤ p ∨ p+n ≤ j*8 then cell a.cells j else token a p n i := by
  have eq : (j < p/8 ∨ p/8+span p n ≤ j) ↔ (j*8+8 ≤ p ∨ p+n ≤ j*8) := by
    unfold span;omega
  simp only [spilled,DeployDalekAbstract.slot_patch _ _ _ _ _ (fits a p n i),eq]
  split
  · rfl
  · rename_i hit
    by_cases full : n = 8 ∧ p%8 = 0 ∧ 2 ≤ a.x i
    · have z : j-p/8 = 0 := by omega
      rw [z,DeployDalekAbstract.slot,Nat.pow_zero,Nat.div_one]
      have b := fits a p n i
      rw [show span p n = 1 by unfold span;omega,Nat.pow_one] at b
      exact Nat.mod_eq_of_lt b
    · simp only [token,full,↓reduceIte,DeployDalekAbstract.slot,Nat.zero_div,Nat.zero_mod]

theorem Pointers.store {a : T} {s t : State} (h : Pointers a.cells s.mem t.mem)
    (p n i : Nat) (left : p+n ≤ s.mem.size) (right : p+n ≤ t.mem.size)
    (exactValue : 2 ≤ a.x i → s.x i = a.x i-2 ∧ t.x i = a.x i-2 ∧ a.x i-2 < size) :
    Pointers (spilled a p n i) (DeployDalekMachine.access s false p n i).mem
      (DeployDalekMachine.access t false p n i).mem := by
  intro j nz
  rw [spillCell] at nz ⊢
  simp only [DeployDalekMachine.access,Bool.false_eq_true,↓reduceIte]
  by_cases old : j*8+8 ≤ p ∨ p+n ≤ j*8
  · simp only [old,↓reduceIte,DeployDalekMemory.outside _ _ _ _ _ _ old] at nz ⊢
    exact h j nz
  · simp only [old,↓reduceIte,token] at nz ⊢
    split at nz
    · rename_i full
      obtain ⟨xs,xt,bound⟩ := exactValue full.2.2
      have pos : j*8 = p := by omega
      have width := full.1
      simp only [full,pos,and_self,↓reduceIte]
      subst n
      simp only [show ¬ (8:Nat) = 16 by decide,↓reduceIte,xs,xt]
      exact ⟨_,bound,by omega,DeployDalekMemory.loaded _ _ _ left bound,
        DeployDalekMemory.loaded _ _ _ right bound⟩
    · contradiction

#print axioms Pointers.empty
#print axioms Pointers.loaded
#print axioms fits
#print axioms spillCell
#print axioms Pointers.store
end Fastpq.Security.DeployDalekFlow
