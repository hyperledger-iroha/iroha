import FastpqDeployDalekMemory

/-! A second stack may initialize more cells of the private frame.
It agrees with every observed byte of the first stack. Equal sizes
also put the start of external literal lookup at the same address. -/
namespace Fastpq.Security.DeployDalekExtension
open DeployDalekMachine (Mem load bytes store write)
open DeployDalekMemory (Ready ready setRead setOther loadEq storeEq)
open NoritoProof (Bytes)
local notation "readByte" => DeployDalekMachine.read
set_option maxRecDepth 16000
set_option maxHeartbeats 400000

structure Ext (m n : Mem) : Prop where
  size : m.size = n.size
  read : ∀ p b, readByte m p = some b → readByte n p = some b

variable {m n t : Mem}

theorem Ext.refl (m : Mem) : Ext m m := ⟨rfl,fun _ _ h => h⟩

theorem Ext.trans (h : Ext m n) (g : Ext n t) : Ext m t :=
  ⟨h.size.trans g.size,fun p b r => g.read p b (h.read p b r)⟩

theorem Ext.same (h : Ext m n) (p : Nat) (ok : (readByte m p).isSome = true) :
    readByte n p = readByte m p := by
  cases r : readByte m p with
  | none => rw [r] at ok;cases ok
  | some b => exact h.read p b r

/-- An out-of-bounds write updates neither array, even at an address
where a read would resolve to a literal. -/
theorem Ext.set (h : Ext m n) (p : Nat) (b : UInt8) :
    Ext (m.setIfInBounds p (some b)) (n.setIfInBounds p (some b)) := by
  refine ⟨by rw [Array.size_setIfInBounds,Array.size_setIfInBounds,h.size],?_⟩
  intro i x r
  by_cases hit : p = i
  · subst i
    by_cases fit : p < m.size
    · rw [setRead _ _ _ fit] at r
      rw [setRead _ _ _ (h.size ▸ fit),r]
    · have miss : ¬p < n.size := h.size ▸ fit
      simp only [DeployDalekMachine.read,Array.size_setIfInBounds,miss,fit,↓reduceIte] at r ⊢
      exact r
  · rw [setOther _ _ _ _ hit] at r ⊢
    exact h.read i x r

theorem Ext.seq (h : Ext m n) (p : Nat) (xs : List (UInt8 × Nat)) :
    Ext (xs.foldl (fun a (b,i) => a.setIfInBounds (p+i) (some b)) m)
      (xs.foldl (fun a (b,i) => a.setIfInBounds (p+i) (some b)) n) := by
  induction xs generalizing m n with
  | nil => exact h
  | cons item xs ih => exact ih (h.set (p+item.2) item.1)

theorem Ext.write (h : Ext m n) (p : Nat) (bs : Bytes) :
    Ext (write m p bs) (write n p bs) :=
  h.seq p bs.zipIdx

theorem Ext.store (h : Ext m n) (p width x : Nat) :
    Ext (store m p width x) (store n p width x) := by
  rw [storeEq,storeEq]
  exact h.write _ _

theorem Ext.load (h : Ext m n) (p width : Nat) (ok : (DeployDalekMachine.load m p width).2 = true) :
    load n p width = load m p width :=
  loadEq _ _ _ _ fun i hi => h.same _ ((ready ..).mp ok i hi)

theorem Ext.bytes (h : Ext m n) (p width : Nat) (ok : (DeployDalekMachine.load m p width).2 = true) :
    bytes n p width = bytes m p width := by
  unfold DeployDalekMachine.bytes
  apply List.map_congr_left
  intro i hi
  rw [h.same _ ((ready ..).mp ok i (List.mem_range.mp hi))]

theorem Ext.loaded (h : Ext m n) (p width : Nat) (init : Ready m p width) :
    (DeployDalekMachine.load n p width).2 = true := by
  have ok := (ready ..).mpr init
  rw [h.load _ _ ok,ok]

theorem empty (n : Mem) (h : n.size = 2560) : Ext (Array.replicate 2560 none) n := by
  refine ⟨Array.size_replicate.trans h.symm,?_⟩
  intro p b r
  simp only [DeployDalekMachine.read,Array.size_replicate,h,Array.getElem?_replicate] at r ⊢
  split at r
  · cases r
  · rename_i miss
    simp only [miss,↓reduceIte]
    exact r

#print axioms Ext.refl
#print axioms Ext.trans
#print axioms Ext.same
#print axioms Ext.set
#print axioms Ext.seq
#print axioms Ext.write
#print axioms Ext.store
#print axioms Ext.load
#print axioms Ext.bytes
#print axioms Ext.loaded
#print axioms empty
end Fastpq.Security.DeployDalekExtension
