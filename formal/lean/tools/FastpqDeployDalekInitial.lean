import FastpqDeployDalekSimulation

/-! The abstract initial register and byte maps agree with the
concrete frames for every key and every staged point of the required
width. No value constraints on their bytes are needed. -/
namespace Fastpq.Security.DeployDalekSimulation
open DeployDalekMachine (State Mem size write)
open DeployDalekAbstract (A mask)
open DeployDalekCalls (top)
open NoritoProof (Bytes)
set_option maxRecDepth 20000
set_option maxHeartbeats 450000

private theorem noSlots (m : Mem) : Saved (fun _ => 0) size 0 m := by
  intro j h
  exact False.elim (h (by simp only [DeployDalekAbstract.slot,Nat.zero_div,Nat.zero_mod]))

private theorem filled (m : Mem) (p : Nat) (b : Bytes) (h : p+b.length ≤ m.size) :
    Init (mask p b.length) (write m p b) := by
  intro i hi
  rw [DeployDalekAbstract.marked,decide_eq_true_eq] at hi
  have d := DeployDalekMemory.written m p b h (i-p) (by omega)
  rw [Nat.add_sub_of_le hi.1] at d
  exact d

private theorem blank (p : Nat) (b : Bytes) (h : p+b.length ≤ 2560) :
    Models ({bits := mask p b.length} : A) (fun _ => 0)
      ({mem := write ({} : State).mem p b} : State) := by
  refine ⟨Nat.le_refl _,show size < DeployDalekAbstract.unit by decide,rfl,
    show ({} : State).g.size = 32 by decide,?_,?_,?_,noSlots _⟩
  · exact (DeployDalekMemory.writeSize ({} : State).mem p b).trans (by decide)
  · intro i hi
    change Den _ size (DeployDalekAbstract.slot 0 i)
      ((Array.replicate 32 (0:Nat))[i]?.getD 0)
    simp only [DeployDalekAbstract.slot,Nat.zero_div,Nat.zero_mod,Array.getElem?_replicate,
      hi,↓reduceIte,Option.getD_some]
    exact ⟨by decide,by decide,rfl⟩
  · exact filled _ _ _ (by simpa only [show ({} : State).mem.size = 2560 by decide] using h)

private theorem exactPut {a : A} {σ : Env} {s : State} (m : Models a σ s) (i x : Nat)
    (small : x < size) : Models (a.put i x) σ (s.put i x) := by
  have d := m.const x
  rw [Nat.mod_eq_of_lt small] at d
  exact m.put _ _ _ (by rw [Nat.mod_eq_of_lt small];exact d)

theorem initial (p : Nat) (b : Bytes) (h : p+b.length ≤ 2560) :
    Models (DeployDalekAbstract.initial p b.length) (fun _ => 0)
      (DeployDalekCalls.initial b p) := by
  have m := blank p b h
  have n := m.base 31 top top (m.const top)
  have lt : p < size := Nat.lt_of_le_of_lt (by omega : p ≤ 2560) (by decide)
  exact exactPut (exactPut n 0 p lt) 30 0x100000004 (by decide)

theorem keyFrame (key : Bytes) (h : key.length = 32) :
    Models DeployDalekAbstract.keyFrame (fun _ => 0) (DeployDalekCalls.keyFrame key) := by
  have m := initial (top+336) key (by rw [h];decide)
  rw [h] at m
  exact exactPut m 8 (top+168) (by decide)

theorem pointFrame (p : Bytes) (h : p.length = 160) :
    Models DeployDalekAbstract.pointFrame (fun _ => 0) (DeployDalekCalls.pointFrame p) := by
  have m := initial top p (by rw [h];decide)
  rw [h] at m
  exact m

#print axioms noSlots
#print axioms filled
#print axioms blank
#print axioms exactPut
#print axioms initial
#print axioms keyFrame
#print axioms pointFrame
end Fastpq.Security.DeployDalekSimulation
