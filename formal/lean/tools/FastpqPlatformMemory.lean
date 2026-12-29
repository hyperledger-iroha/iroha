import FastpqImportMemory

/-! The platform routines read a complete word before storing it. Prove
that replacing a disjoint byte loop by these little-endian operations
preserves the entire memory, even at unaligned addresses. -/
namespace Fastpq.Security.PlatformMemory
open ImportMemory (Memory copy zero Outside)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 180000

def load (m : Memory) (p n : Nat) : Nat := little (ImportMemory.read m p n)

def store (m : Memory) (p n value : Nat) : Memory := fun a =>
  if p ≤ a ∧ a < p+n then (writeLE n value)[a-p]?.getD 0 else m a

private theorem width (m : Memory) (p n : Nat) : (ImportMemory.read m p n).length = n := by
  simp [ImportMemory.read]

theorem load_lt (m : Memory) (p n : Nat) : load m p n < 256^n := by
  have h := (CompactFields.write_little (ImportMemory.read m p n)).2
  rw [width] at h
  exact h

theorem store_outside (m : Memory) (p n value : Nat) : Outside m (store m p n value) p n := by
  intro a h
  simp only [store,show ¬(p ≤ a ∧ a < p+n) by omega,↓reduceIte]

theorem stored (m : Memory) (p n value : Nat) :
    ImportMemory.read (store m p n value) p n = writeLE n value := by
  apply List.ext_getElem
  · rw [width,CompactFields.width]
  · intro j hj hv
    rw [width] at hj
    simp only [ImportMemory.read,List.getElem_map,List.getElem_range,store,
      show p ≤ p+j ∧ p+j < p+n by omega,and_self,↓reduceIte,Nat.add_sub_cancel_left,
      List.getElem?_eq_getElem hv,Option.getD_some]

theorem load_store (m : Memory) (p n value : Nat) (h : value < 256^n) :
    load (store m p n value) p n = value := by
  rw [load,stored,CompactFields.little_write _ _ h]

private theorem preserved {s t : Memory} {d n : Nat} (h : Outside s t d n)
    (p k : Nat) (sep : p+k ≤ d ∨ d+n ≤ p) :
    ImportMemory.read t p k = ImportMemory.read s p k := by
  apply List.map_congr_left
  intro j hj
  have := List.mem_range.mp hj
  exact h _ (by omega)

private theorem splitRead (m : Memory) (d i n : Nat) :
    ImportMemory.read m d (i+n) =
      ImportMemory.read m d i ++ ImportMemory.read m (d+i) n := by
  simp only [ImportMemory.read,List.range_add,List.map_append,List.map_map,Function.comp_def,
    Nat.add_assoc]

private theorem chunk (s a b : Memory) (d i n value : Nat)
    (ha : Outside s a d i) (hb : Outside s b d (i+n))
    (inside : ImportMemory.read b d (i+n) = ImportMemory.read a d i ++ writeLE n value) :
    store a (d+i) n value = b := by
  have kept := store_outside a (d+i) n value
  have eq : ImportMemory.read (store a (d+i) n value) d (i+n) =
      ImportMemory.read b d (i+n) := by
    rw [splitRead,preserved kept d i (.inl (Nat.le_refl _)),stored,inside]
  funext x
  by_cases hit : d ≤ x ∧ x < d+(i+n)
  · have h := List.getElem_of_eq eq (i := x-d) (by rw [width];omega)
    simp only [ImportMemory.read,List.getElem_map,List.getElem_range,Nat.add_sub_of_le hit.1] at h
    exact h
  · rw [kept x (by omega),ha x (by omega),hb x (by omega)]

theorem copyChunk (s : Memory) (d p i n : Nat) (sep : p+(i+n) ≤ d ∨ d+(i+n) ≤ p) :
    store (copy s d p i) (d+i) n (load (copy s d p i) (p+i) n) = copy s d p (i+n) := by
  refine chunk s _ _ _ _ _ _ ?_ ?_ ?_
  · exact ImportMemory.outside _ _ _ _
  · exact ImportMemory.outside _ _ _ _
  have old : Outside s (copy s d p i) d i := ImportMemory.outside _ _ _ _
  have bytes := (CompactFields.write_little (ImportMemory.read s (p+i) n)).1
  rw [width] at bytes
  rw [ImportMemory.copied _ _ _ _ sep,ImportMemory.copied _ _ _ _ (by omega),load,
    preserved old _ _ (by omega),bytes,splitRead]

theorem zeroChunk (s : Memory) (d i n : Nat) :
    store (zero s d i) (d+i) n 0 = zero s d (i+n) := by
  refine chunk s _ _ _ _ _ _ ?_ ?_ ?_
  · exact ImportMemory.outside _ _ _ _
  · exact ImportMemory.outside _ _ _ _
  have z : writeLE n 0 = List.replicate n 0 := by
    induction n with
    | zero => rfl
    | succ j ih => rw [writeLE,List.replicate_succ,show 0/256 = 0 by rfl,ih];rfl
  rw [ImportMemory.zeroed,ImportMemory.zeroed,z]
  induction i with
  | zero => simp
  | succ j ih => rw [Nat.succ_add,List.replicate_succ,List.replicate_succ,ih,List.cons_append]

end Fastpq.Security.PlatformMemory
