import FastpqDeployBindLoad

/-! First-use order for the two imports differs from file order.
Compute both slots after each distinct request. These are pointer
stores in the model, without a claim about synchronization in dyld. -/
namespace Fastpq.Security.DeployBind
open DeployMach (image endVM fileSize)
open DeployMachFix (Resolver Plan plan pinned trace write)
open DeployFile (place)
open DecoderRefinement (writeLE)
open WideStack (Stack get)
set_option maxRecDepth 24000
set_option maxHeartbeats 1300000
variable {disk : Stack} {s : Nat} {p : Plan}

def onDemand (n : Nat) : List Nat :=
  if n = 0 then [] else if n ≤ 5 then [0x117e8c4f0] else [0x117e8c4f0,0x117e8c288]

def afterCopy (s : Nat) (m : Stack) (f : Resolver) := write s f m 0x117e8c4f0

def zeroPC (s : Nat) (m : Stack) (f : Resolver) (n : Nat) :=
  if n ≤ 5 then s+0x11209e860 else (f (s+0x117e8c288) (afterCopy s m f)).toNat

def copyPC (s : Nat) (m : Stack) (f : Resolver) (n : Nat) :=
  if n = 0 then s+0x11209ebfc else (f (s+0x117e8c4f0) m).toNat

private theorem allowed (scan : plan = some p) (n : Nat) : ∀ x ∈ onDemand n, x ∈ p.later := by
  have eq := Option.some.inj (scan.symm.trans DeployMachFix.scanned)
  rw [eq]
  have a := List.mem_of_getElem? records.slots.1
  have b := List.mem_of_getElem? records.slots.2.1
  unfold onDemand
  split
  · simp
  · split <;> simp [a,b]

private theorem updated (s : Nat) (m : Stack) (f : Resolver) (n : Nat)
    (z : get m (s+0x117e8c288) 8 = writeLE 8 (s+0x11209e860))
    (c : get m (s+0x117e8c4f0) 8 = writeLE 8 (s+0x11209ebfc)) :
    get (trace s m f (onDemand n)) (s+0x117e8c288) 8 = writeLE 8 (zeroPC s m f n) ∧
    get (trace s m f (onDemand n)) (s+0x117e8c4f0) 8 = writeLE 8 (copyPC s m f n) := by
  have keep : get (afterCopy s m f) (s+0x117e8c288) 8 = writeLE 8 (s+0x11209e860) :=
    Eq.trans (AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega)) z
  have first : get (afterCopy s m f) (s+0x117e8c4f0) 8 =
      writeLE 8 (f (s+0x117e8c4f0) m).toNat :=
    AffineFrame.read _ _ _ _ (CompactFields.width ..)
  unfold onDemand zeroPC copyPC
  split
  · subst n; exact ⟨z,c⟩
  · split
    · exact ⟨keep,first⟩
    · exact ⟨AffineFrame.read _ _ _ _ (CompactFields.width ..),
        Eq.trans (AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega)) first⟩

theorem demand (scan : plan = some p) (ok : check fileSize disk = true)
    (page : s%16384 = 0) (fits : s+endVM ≤ 2^64) (initial : Stack) (f : Resolver) (n : Nat) :
    let raw := place disk s image initial
    let m := before p s raw f
    State disk (trace s m f (onDemand n)) s (binderAt p s raw f)
      (zeroPC s m f n) (copyPC s m f n) := by
  obtain ⟨a,b⟩ := data ok initial s
  obtain ⟨z,c⟩ := helpers scan s _ f fits a b
  obtain ⟨u,v⟩ := updated _ _ _ n z c
  have text := preserved scan (DeployFile.segmentMap disk s initial) f (allowed scan n)
  have cap : s+0x118d08000 ≤ 2^64 := fits
  refine stateOf ok page fits text u ?_ v ?_
    ((binderKept scan _ _ f (allowed scan n)).trans (binderValue scan _ _ _))
  · unfold zeroPC; split
    · omega
    · exact UInt64.toNat_lt _
  · unfold copyPC; split
    · omega
    · exact UInt64.toNat_lt _

#print axioms demand
end Fastpq.Security.DeployBind
