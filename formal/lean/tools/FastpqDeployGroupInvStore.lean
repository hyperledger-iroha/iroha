import FastpqDeployGroupInvMemory
import FastpqDeployGroupInvBank

/-! Two consecutive STPs update four aligned scratch words. The same
statement serves the initial constants and the two cofactor reductions.
Only the four words in the interval are replaced in the bank. -/
namespace Fastpq.Security.DeployGroup.Inversion
open IteratorMapping (Process)
open GroupScan (Field unpack)
open InvOperands (Words)
open InvColumns (Bank)
open DeployPadReturn (patch patch_read)
open DecoderRefinement (writeLE)
open PlatformProcess (allow)
set_option maxRecDepth 22000
set_option maxHeartbeats 1200000

def fieldOf (w : Words) : Field :=
  ((w.w0.toNat,w.w1.toNat),(w.w2.toNat,w.w3.toNat))

theorem fieldOf_eq {w : Words} (fit : InvOperands.Fits w) :
    GroupWords.Fits (fieldOf w) ∧ asWords (fieldOf w) = w := by
  obtain ⟨a,b,c,d⟩ := fit
  constructor
  · simp only [GroupWords.Fits,fieldOf]
    omega
  · simp only [asWords,fieldOf,Int.toNat_of_nonneg a.1,Int.toNat_of_nonneg b.1,
      Int.toNat_of_nonneg c.1,Int.toNat_of_nonneg d.1]

variable {base off : Nat} {m : Process} {b : Bank} {f : Field}

private theorem read_eq (read : getField m (base+off) = some f) :
    InvColumns.read (image base m) off = asWords f := by
  cases x : allow m false (base+off) 16 <;> cases y : allow m false (base+off+16) 16 <;>
    simp only [getField,x,y,guard,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
      Option.bind_some,Option.some.injEq] at read
  all_goals first | contradiction | (rw [← read]; simp only [InvColumns.read,asWords,image,Nat.add_assoc])

private theorem update {t : Process}
    (maps : Maps base m b) (aligned : off % 8 = 0)
    (read : getField t (base+off) = some f)
    (apart : ∀ j, j+8 ≤ off ∨ off+32 ≤ j → image base t j = image base m j) :
    Maps base t (InvColumns.write b off (asWords f)) := by
  rw [← read_eq read]
  intro j ok
  simp only [InvColumns.write,InvColumns.put,InvColumns.read]
  repeat' first | split | (subst j; rfl)
  have sep : j+8 ≤ off ∨ off+32 ≤ j := by unfold slot at ok; omega
  exact (apart j sep).trans (maps j ok)

theorem store_eq (r : Rights base m) (maps : Maps base m b) (aligned : off % 8 = 0)
    (inside : off+32 ≤ 128) (fit : GroupWords.Fits f) :
    ∃ t, putField m (base+off) f = some t ∧ Effect base m t ∧
      Maps base t (InvColumns.write b off (asWords f)) := by
  have wr := r.2 true off 32 inside
  have e := effect_patch r inside (.inr rfl) (unpack f)
  have hit := patch_read (m:=m) (p:=base+off) (v:=writeLE 32 (unpack f))
    (by rw [CompactFields.width]; exact wr)
  rw [CompactFields.width] at hit
  exact ⟨_,putField_eq fit wr,e,update maps aligned
    (getField_eq fit ((e.rights r).2 false off 32 inside) hit) (fun _ sep => image_away _ sep)⟩

/-- A weak reduction writes four words from the selected registers. -/
theorem store_words {w : Words} (r : Rights base m) (maps : Maps base m b)
    (aligned : off % 8 = 0) (inside : off+32 ≤ 128) (fit : InvOperands.Fits w) :
    ∃ t, putField m (base+off) (fieldOf w) = some t ∧ Effect base m t ∧
      Maps base t (InvColumns.write b off w) := by
  have h := store_eq r maps aligned inside (fieldOf_eq fit).1
  rwa [(fieldOf_eq fit).2] at h

#print axioms fieldOf_eq
#print axioms store_eq
#print axioms store_words
end Fastpq.Security.DeployGroup.Inversion
