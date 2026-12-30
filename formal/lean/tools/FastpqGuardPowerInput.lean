import FastpqGuardPreMemory

/-! Successful field input reads preserve all five little-endian words.
The exact width comes from the caller's stack slice. No initialization
by the field writer is required. -/
namespace Fastpq.Security.GuardPowerInput
open NoritoProof (Bytes)
open DecoderRefinement (writeLE little)

theorem payload {bs : Bytes} {x : StrictField.Fp} (len : bs.length = 40)
    (ok : GuardPre.parse bs = some x) : bs = GuardPre.bytes x := by
  have same : x.raw = GuardConstants.read bs := by
    simp only [GuardPre.parse] at ok
    split at ok
    · cases ok; rfl
    · contradiction
  have limb (i : Nat) (fits : i+8 ≤ 40) :
      writeLE 8 (little ((bs.drop i).take 8)) = (bs.drop i).take 8 := by
    have width : ((bs.drop i).take 8).length = 8 := by
      rw [List.length_take,List.length_drop]; omega
    have h := (CompactFields.write_little ((bs.drop i).take 8)).1
    rw [width] at h
    exact h
  unfold GuardPre.bytes
  rw [same]
  simp only [GuardConstants.read]
  rw [limb 0 (by decide),limb 8 (by decide),limb 16 (by decide),
      limb 24 (by decide),limb 32 (by decide),List.drop_zero,
      ← List.take_add,← List.take_add,← List.take_add,← List.take_add,
      List.take_of_length_le (by omega)]

theorem raw {s : WideStack.Stack} {p : Nat} {x : StrictField.Fp}
    (ok : GuardPre.read s p = some x) : WideStack.get s p 40 = GuardPre.bytes x :=
  payload (KeyStoreOps.width s p 40) ok

theorem raw_iff {s : WideStack.Stack} {p : Nat} {x : StrictField.Fp} :
    GuardPre.read s p = some x ↔ WideStack.get s p 40 = GuardPre.bytes x := by
  refine ⟨raw,fun hx => ?_⟩
  rw [GuardPre.read,hx,GuardPre.roundtrip]

#print axioms payload
#print axioms raw
#print axioms raw_iff
end Fastpq.Security.GuardPowerInput
