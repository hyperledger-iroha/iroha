import FastpqDeployDalekSteps
import FastpqDeployDalekSquareBound

/-! The loop writes a fixed set of scalar registers. Instantiate the fresh
names with their final values, preserving the input names at the other
registers and all memory locations. -/
namespace Fastpq.Security.DeployDalekSimulation
open DeployDalekDecode (Op reg decode)
open DeployDalekAbstract (A)
open DeployDalekMachine (State size half)
set_option maxRecDepth 20000
set_option maxHeartbeats 3000000

variable {a : A} {σ : Env} {s : State}
variable {abs : DeployDalekAbstract.Calls} {real : DeployDalekCalls.Calls}

open DeployDalekAbstract (erase)
open DeployDalekLoop (Frame)
open DeployDalekReturn (sized other changed)

def copy (s t : State) : Nat → State
  | 0 => s
  | n+1 => if n = 8 ∨ n = 9 ∨ n = 18 then copy s t n
    else (copy s t n).base n (t.raw n)

theorem Models.copy (m : Models a σ s) (t : State) (n : Nat) :
    Sim a σ ((List.range n).foldlM erase a) (DeployDalekSimulation.copy s t n) := by
  induction n with
  | zero => exact m.same
  | succ n ih =>
    rw [List.range_succ,List.foldlM_append]
    refine Sim.bind ih ?_
    intro b τ _ mt
    rw [DeployDalekSimulation.copy]
    simp only [List.foldlM_cons,List.foldlM_nil,bind_pure,erase]
    split
    · exact mt.same
    · exact mt.fresh _ _

variable {t : State}

theorem shape (s t : State) (n : Nat) :
    (copy s t n).g.size = s.g.size ∧ (copy s t n).mem = s.mem ∧
    (copy s t n).ok = s.ok := by
  induction n with
  | zero => exact ⟨rfl,rfl,rfl⟩
  | succ n ih =>
    rw [copy]
    split
    · exact ih
    · exact ⟨(sized ..).trans ih.1,ih.2⟩

theorem low (frame : Frame s t) (platform : t.raw 18 = s.raw 18)
    (width : s.g.size = 32) (bound : ∀ i, i < 32 → t.raw i < size)
    (n i : Nat) (hi : i < 32) :
    (copy s t n).raw i = if i < n then t.raw i else s.raw i := by
  induction n with
  | zero => simp only [copy,Nat.not_lt_zero,↓reduceIte]
  | succ n ih =>
    rw [copy]
    by_cases e : n = i
    · subst n
      simp only [Nat.lt_succ_self,↓reduceIte]
      split
      · rw [ih]
        simp only [Nat.lt_irrefl,↓reduceIte]
        rename_i special
        rcases special with rfl|rfl|rfl
        · exact (frame.2.2.2.2 8 (by decide)).symm
        · exact (frame.2.2.2.2 9 (by decide)).symm
        · exact platform.symm
      · rw [changed _ _ _ (by rw [(shape ..).1,width];exact hi),Nat.mod_eq_of_lt (bound i hi)]
    · have hi' : i < n+1 ↔ i < n := by omega
      simp only [hi']
      split
      · exact ih
      · rw [other _ _ _ _ e];exact ih

theorem Models.transport (m : Models a σ s) (width : t.g.size = 32)
    (ok : t.ok = s.ok) (mem : t.mem = s.mem)
    (eq : ∀ i, i < 32 → s.raw i = t.raw i) : Models a σ t := by
  refine m.rebind rfl rfl rfl ok (width.trans m.width.symm) mem ?_
  intro i hi
  rw [← eq i hi]
  exact m.regs i hi

theorem Models.after (m : Models a σ s) (frame : Frame s t) (platform : t.raw 18 = s.raw 18)
    (bound : ∀ i, i < 32 → t.raw i < size) :
    Sim a σ ((List.range 21).foldlM erase a) t := by
  intro b hb
  obtain ⟨τ,e,mt⟩ := m.copy t 21 hb
  have f := shape s t 21
  refine ⟨τ,e,mt.transport (frame.1.trans m.width) (frame.2.1.trans f.2.2.symm)
    (frame.2.2.1.trans f.2.1.symm) ?_⟩
  intro i hi
  rw [low frame platform m.width bound _ i hi]
  split
  · rfl
  · exact (frame.2.2.2.2 i (by omega)).symm

theorem Models.repeated (m : Models a σ s) (n : Nat)
    (frame : Frame s (DeployDalekCalls.repeatBody n s)) :
    Sim a σ ((List.range 21).foldlM erase a) (DeployDalekCalls.repeatBody n s) :=
  m.after frame (DeployDalekSquare.platform s n)
    (DeployDalekSquare.bounded s n m.width (fun i h => (m.regs i h).2.1))

#print axioms Models.copy
#print axioms low
#print axioms Models.repeated
end Fastpq.Security.DeployDalekSimulation
