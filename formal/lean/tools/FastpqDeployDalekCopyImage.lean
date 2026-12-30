import FastpqDeployDalekMemory
import FastpqDeployDalekReturn

/-! A vector copy carries a list of destination offsets already covered.
Every marked byte equals the byte in the original source interval.
All remaining bytes outside the destination retain the original image. -/
namespace Fastpq.Security.DeployDalekCopy
open DeployDalekMachine (State Mem load store write bytes)
open DeployDalekMemory (Ready ready loadEq loadValue readWritten writeSize writeKept storeEq)
open DecoderRefinement (writeLE)
local notation "rd" => DeployDalekMachine.read
set_option maxHeartbeats 450000
set_option maxRecDepth 14000

theorem width (m : Mem) (p n : Nat) : (bytes m p n).length = n := by
  simp only [bytes,List.length_map,List.length_range]

theorem word (m : Mem) (p : Nat) :
    writeLE 16 (load m p 16).1 = bytes m p 16 ∧ (load m p 16).1 < 2^128 := by
  have eq := CompactFields.write_little (bytes m p 16)
  rw [width] at eq
  rw [loadValue]
  exact eq

theorem copyRead (m t : Mem) (p d n j : Nat)
    (init : Ready m p n) (room : d+n ≤ t.size) (hj : j < n) :
    rd (write t d (bytes m p n)) (d+j) = rd m (p+j) := by
  rw [readWritten _ _ _ _ (by rw [width];exact room) (by rw [width];exact hj),
      List.getElem?_eq_getElem (by rw [width];exact hj)]
  have h := init j hj
  simp only [bytes,List.getElem_map,List.getElem_range]
  cases e : rd m (p+j) with
  | some b => rfl
  | none => rw [e] at h;cases h

theorem sameMemory {m t : Mem} (size : m.size = t.size) (h : ∀ i, rd m i = rd t i) :
    m = t := by
  apply Array.ext size
  intro i a b
  have e := h i
  simp only [DeployDalekMachine.read,a,b,↓reduceIte,
    Array.getElem?_eq_getElem a,Array.getElem?_eq_getElem b,Option.join_some] at e
  exact e

structure Image (m : Mem) (p d n : Nat) (t : Mem) (xs : List Nat) : Prop where
  size : t.size = m.size
  other : ∀ i, i < d ∨ d+n ≤ i → rd t i = rd m i
  placed : ∀ j, j ∈ xs → ∀ i, d+j ≤ i → i < d+j+16 → rd t i = rd m (p+(i-d))

variable {m t : Mem} {p d n : Nat} {xs : List Nat}

theorem Image.start (m : Mem) (p d n : Nat) : Image m p d n m [] :=
  ⟨rfl,fun _ _ => rfl,fun j h => by cases h⟩

theorem Image.add (a : Image m p d n t xs) (init : Ready m p n)
    (room : d+n ≤ m.size) (j : Nat) (lo : j+16 ≤ n) :
    Image m p d n (store t (d+j) 16 (load m (p+j) 16).1) (j::xs) := by
  rw [storeEq,(word m (p+j)).1]
  refine ⟨(writeSize ..).trans a.size,?_,?_⟩
  · intro i hi
    rw [writeKept _ _ _ _ (by rw [width];omega),a.other i hi]
  intro k hk i h₁ h₂
  by_cases hit : d+j ≤ i ∧ i < d+j+16
  · have same := copyRead m t (p+j) (d+j) 16 (i-(d+j))
      (init.slice j 16 lo) (by rw [a.size];omega) (by omega)
    rw [show d+j+(i-(d+j)) = i by omega,show p+j+(i-(d+j)) = p+(i-d) by omega] at same
    exact same
  · rcases List.mem_cons.mp hk with eq|h
    · omega
    rw [writeKept _ _ _ _ (by rw [width];omega)]
    exact a.placed k h i h₁ h₂

theorem Image.finish (a : Image m p d n t xs) (init : Ready m p n)
    (room : d+n ≤ m.size)
    (all : ∀ j, j < n → ∃ k ∈ xs, k ≤ j ∧ j < k+16) :
    t = write m d (bytes m p n) := by
  apply sameMemory (a.size.trans (writeSize ..).symm)
  intro i
  by_cases hit : d ≤ i ∧ i < d+n
  · obtain ⟨k,hk,left,right⟩ := all (i-d) (by omega)
    have eq := copyRead m m p d n (i-d) init room (by omega)
    rw [show d+(i-d) = i by omega] at eq
    exact (a.placed k hk i (by omega) (by omega)).trans eq.symm
  rw [a.other i (by omega),writeKept _ _ _ _ (by rw [width];omega)]

#print axioms Image.add
#print axioms Image.finish
end Fastpq.Security.DeployDalekCopy
