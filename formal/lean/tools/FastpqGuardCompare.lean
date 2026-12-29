import FastpqGuardPower
import FastpqGuardPack
import FastpqBorrowedKey

/-! Each of five field tests uses four 64-bit comparisons. CCMP clears
Z on a failed preceding equality. Check the encodings at the conditional
branches in both roots, both zero tests and the final CSET. -/
namespace Fastpq.Security.GuardCompare
open StrictField (Fp)
open NoritoProof (Bytes)
open ScalarWords (load value)
open BorrowedKey (ccmp)
set_option maxRecDepth 8192
set_option maxHeartbeats 700000

def chain : List UInt64 → List UInt64 → Bool
  | [a,b,c,d],[e,f,g,h] => ccmp (ccmp (ccmp (a == e) b f) c g) d h
  | _,_ => false

theorem equal_words (xs ys : List UInt64) (l : xs.length = 4) (r : ys.length = 4) :
    chain xs ys = true ↔ xs = ys := by
  obtain _|⟨a,_|⟨b,_|⟨c,_|⟨d,_|⟨_,_⟩⟩⟩⟩⟩ := xs <;>
    simp only [List.length_cons,List.length_nil] at l <;> try omega
  obtain _|⟨e,_|⟨f,_|⟨g,_|⟨h,_|⟨_,_⟩⟩⟩⟩⟩ := ys <;>
    simp only [List.length_cons,List.length_nil] at r <;> try omega
  simp only [chain,ccmp,Bool.and_eq_true,beq_iff_eq,List.cons.injEq,and_true,and_assoc]

theorem equal_bytes (xs ys : Bytes) (l : xs.length = 32) (r : ys.length = 32) :
    chain (load 4 xs) (load 4 ys) = (xs == ys) := by
  rw [Bool.eq_iff_iff,equal_words _ _ (ScalarWords.count ..) (ScalarWords.count ..),beq_iff_eq]
  constructor
  · intro same
    have eq := congrArg value same
    rw [ScalarWords.read 4 xs l,ScalarWords.read 4 ys r] at eq
    have left := (CompactFields.write_little xs).1
    have right := (CompactFields.write_little ys).1
    rw [l,eq] at left
    rw [r] at right
    exact left.symm.trans right
  · rintro rfl; rfl

def run (x y : Fp) := chain (load 4 (GuardPack.run x)) (load 4 (GuardPack.run y))

theorem width (x : Fp) : (FiatPoint.bytes x).length = 32 := by
  rw [FiatPoint.bytes_eq,StrictField.toBytes_eq x.tight,CompactFields.width]

theorem correct (x y : Fp) : run x y = FiatPoint.equal x y := by
  rw [run,GuardPack.correct,GuardPack.correct]
  exact equal_bytes _ _ (width x) (width y)

def sequence := [0xeb0a011f,0xfa4b0120,0xfa4e0180,0xfa4f01a0]

theorem sites :
    (GuardText.strict.drop 98).take 4 = sequence ∧
    (GuardText.strict.drop 114).take 4 = sequence ∧
    (GuardText.root.drop 35).take 4 = sequence ∧
    (GuardText.root.drop 84).take 4 = sequence ∧
    (GuardText.preimage.drop 158).take 5 = sequence ++ [0x1a9f17e0] := by decide +kernel

end Fastpq.Security.GuardCompare
