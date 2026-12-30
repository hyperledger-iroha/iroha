import FastpqDeployTapeDigitGrant

/-! The 64-bit completed EffectCustody row. A retired parser leaves its
niche word. Each absent charge has only its niche word initialized. A
present charge stores alignment, byte count and the original refund route.
The inactive bytes are never read by the completed projection. -/

-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::struct EffectCustody {
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::custody.quantities[i] = Some(charge);
-- Rust: crates/iroha_data_model/src/fastpq/execution_effect/admitted.rs::custody.parser = None;
-- Rust: crates/iroha_allocation/src/lib.rs::impl Drop for AllocationCharge {
namespace Fastpq.Security.DeployTapeCells
open DeployTapeDigitGrant (Lease acquire)
open DeployResult (Image)
open DeployContext (encode read64 readWritten)
open DeployTapeStorage (Memory view same)
set_option maxRecDepth 8192
set_option maxHeartbeats 480000

abbrev Charges := Fin 5 → Option Lease

def entry : Option Lease → Image
  | none => fun i => if i < 8 then encode 0 i else none
  | some w => fun i => if i < 8 then encode 8 i
    else if i < 16 then encode w.bytes (i-8)
    else if i < 24 then encode w.owner (i-16) else none

def start (k : Fin 5) := 1048 + 24*k.val

def image (xs : Charges) : Image := fun p =>
  if p < 8 then encode (2^64-1) p
  else if p < 1048 then none
  else
    let off := p-1048
    if h : off/24 < 5 then entry (xs ⟨off/24,h⟩) (off%24) else none

theorem position (xs : Charges) (k : Fin 5) (i : Nat) (lt : i < 24) :
    image xs (start k + i) = entry (xs k) i := by
  obtain ⟨div,rem⟩ := DeployTapeStorage.offsets 24 k.val i lt
  have hi : (24*k.val+i)/24 < 5 := div.symm ▸ k.isLt
  simp only [image,start,show ¬1048+(24*k.val+i) < 8 by omega,
    show ¬1048+(24*k.val+i) < 1048 by omega,↓reduceIte,
    Nat.add_assoc,Nat.add_sub_cancel_left,hi,↓reduceDIte,rem]
  rw [show (⟨(24*k.val+i)/24,hi⟩ : Fin 5) = k from Fin.ext div]

def Written (m : Image) (row : Nat) (xs : Charges) : Prop :=
  ∀ i, i < 1168 → m (row+i) = image xs i

def Fits (w : Lease) := w.bytes < 2^64 ∧ w.owner < 2^64

theorem fits {x : DeployTapeBacking.Input} {n : Nat} {w : Lease}
    (paid : acquire x n = .ok w) : Fits w := by
  obtain ⟨low,_,_,rfl,_⟩ := DeployTapeDigitGrant.grant paid
  exact ⟨by dsimp;omega,x.routeFits⟩

variable {m : Image} {a : Nat} {xs : Charges} {k : Fin 5} {w : Lease}

theorem absentParser (h : Written m a xs) : read64 m a = 2^64-1 := by
  apply readWritten _ _ _ _ _ (by decide)
  intro i lt
  rw [h i (by omega)]
  simp only [image,lt,↓reduceIte]

theorem atCell (h : Written m a xs) (k : Fin 5) (i : Nat) (lt : i < 24) :
    m (a+start k+i) = entry (xs k) i := by
  rw [Nat.add_assoc,h (start k+i) (by unfold start;omega),position xs k i lt]

theorem missing (h : Written m a xs) (no : xs k = none) :
    read64 m (a+start k) = 0 := by
  apply readWritten _ _ _ _ _ (by decide)
  intro i lt
  rw [atCell h k i (by omega),no]
  simp only [entry,lt,↓reduceIte]

theorem present (h : Written m a xs) (has : xs k = some w) (valid : Fits w) :
    read64 m (a+start k) = 8 ∧ read64 m (a+start k+8) = w.bytes ∧
    read64 m (a+start k+16) = w.owner := by
  refine ⟨readWritten _ _ _ _ ?_ (by decide),readWritten _ _ _ _ ?_ valid.1,
    readWritten _ _ _ _ ?_ valid.2⟩
  · intro i lt
    rw [atCell h k i (by omega),has]
    simp only [entry,lt,↓reduceIte]
  · intro i lt
    rw [Nat.add_assoc,atCell h k (8+i) (by omega),has]
    simp only [entry,show ¬8+i < 8 by omega,show 8+i < 16 by omega,
      ↓reduceIte,Nat.add_sub_cancel_left]
  · intro i lt
    rw [Nat.add_assoc,atCell h k (16+i) (by omega),has]
    simp only [entry,show ¬16+i < 8 by omega,show ¬16+i < 16 by omega,
      show 16+i < 24 by omega,↓reduceIte,Nat.add_sub_cancel_left]

#print axioms position
#print axioms fits
#print axioms absentParser
#print axioms atCell
#print axioms missing
#print axioms present
end Fastpq.Security.DeployTapeCells
