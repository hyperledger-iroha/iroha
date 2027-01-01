import FastpqCarriedAdmission

/-! A pair of 128-bit vectors may overwrite part of an earlier pair.
Extending the byte copy from the start of the new store gives the same
memory as issuing that store after a longer, overlapping prefix. -/
namespace Fastpq.Security.PendingCopy.Bytes
open ImportMemory (Memory copy)
open PlatformMemory (load store)
set_option maxHeartbeats 400000
set_option maxRecDepth 12000

/-- All source bytes for this pair precede the first destination address. -/
theorem read (m : Memory) (d p i j : Nat) (sep : p+(j+32) ≤ d) :
    load (copy m d p i) (p+j) 32 = load m (p+j) 32 := by
  unfold load
  apply congrArg DecoderRefinement.little
  apply List.map_congr_left
  intro k h
  have := List.mem_range.mp h
  have keep : ImportMemory.Outside m (copy m d p i) d i := ImportMemory.outside _ _ _ _
  exact keep _ (by omega)

/-- Extending the forward byte loop never revisits a lower destination. -/
private theorem earlier (m : Memory) (d p i j x : Nat) (le : j ≤ i) (lt : x < d+j) :
    copy m d p i x = copy m d p j x := by
  unfold copy
  induction i with
  | zero => rw [show j = 0 by omega]
  | succ i ih =>
    by_cases eq : j = i+1
    · rw [eq]
    simp only [ImportMemory.loop,show x ≠ d+i by omega,↓reduceIte]
    exact ih (by omega)

/-- The overlap can range from zero bytes through all 32 bytes. The
memory equality also accounts for the bytes outside the destination. -/
theorem write (m : Memory) (d p i j : Nat) (sep : p+(j+32) ≤ d)
    (lo : j ≤ i) (hi : i ≤ j+32) :
    store (copy m d p i) (d+j) 32 (load m (p+j) 32) = copy m d p (j+32) := by
  have chunk := PlatformMemory.copyChunk m d p j 32 (.inl sep)
  rw [read m d p j j sep] at chunk
  rw [← chunk]
  funext x
  by_cases hit : d+j ≤ x ∧ x < d+j+32
  · simp only [store,hit,and_self,↓reduceIte]
  · have outside := show x < d+j ∨ d+j+32 ≤ x by omega
    rw [PlatformMemory.store_outside _ _ _ _ x outside,
      PlatformMemory.store_outside _ _ _ _ x outside]
    rcases outside with left | right
    · exact earlier m d p i j x lo left
    · have before : ImportMemory.Outside m (copy m d p j) d j := ImportMemory.outside _ _ _ _
      have after : ImportMemory.Outside m (copy m d p i) d i := ImportMemory.outside _ _ _ _
      exact (after x (by omega)).trans (before x (by omega)).symm

#print axioms read
#print axioms write
end Fastpq.Security.PendingCopy.Bytes
