import FastpqDispatchNative
import Fastpq.Security.Linker

/-! Compare the two ordinary Core call sites with the signed arm64 linker.
The symbol addresses can move independently. A direct BL cannot reach
every placement. For aligned code, a call outside its signed immediate
range requires a linker veneer or rejection.
TODO: derive the symbol placements from the node's final load commands
and cover linker-generated veneers. -/

-- Rust: crates/iroha_core/src/executor.rs::pub fn execute_instruction(
-- Rust: crates/iroha_core/src/executor.rs::fn execute_instruction_with_profile_and_contract_runtime_context(
namespace Fastpq.Security.DispatchLink
open DispatchNative
set_option maxHeartbeats 800000

/-- Adapters accept exactly an unpatched BL at aligned symbol addresses.
The general linker works in signed byte offsets. Both encoders agree,
including the half-open bounds and backward calls. -/
theorem patch (word pc target : Nat) :
    relocate word pc target =
      if word = 0x94000000 ∧ pc % 4 = 0 ∧ target % 4 = 0 then
        Link.patch pc target else none := by
  simp only [relocate, Link.patch, Bool.and_eq_true, beq_iff_eq, Nat.blt_eq, Nat.ble_eq,
    show (2:Nat)^27 = 134217728 from rfl, show (2:Nat)^28 = 268435456 from rfl,
    show (2:Nat)^26 = 67108864 from rfl]
  split <;> split <;> try split
  all_goals first | rfl | contradiction | (apply congrArg some; omega) | omega

/-- Decode a successful patch in the instruction machine as well as
in the signed linker. A backward branch cannot underflow the model. -/
theorem correct {word pc target w : Nat} (h : relocate word pc target = some w) :
    word = 0x94000000 ∧ pc % 4 = 0 ∧ target % 4 = 0 ∧
    w / 2^26 = 37 ∧ destination pc w = target ∧ Link.landing pc w = target := by
  rw [patch] at h
  split at h
  · rename_i valid
    obtain ⟨opcode, lands⟩ := Link.correct h
    refine ⟨valid.1, valid.2.1, valid.2.2, opcode, ?_, lands⟩
    simp only [Link.landing] at lands
    simp only [destination, Nat.blt_eq, show (2:Nat)^27 = 134217728 from rfl,
      show (2:Nat)^28 = 268435456 from rfl, show (2:Nat)^26 = 67108864 from rfl]
    split at lands <;> split <;> omega
  · contradiction

def Call (words : List Nat) (index base target : Nat) : Prop :=
  let pc := base + 4 * index
  ∃ w, words[index]?.bind (fun x => relocate x pc target) = some w ∧
    Link.patch pc target = some w ∧ w / 2^26 = 37 ∧ destination pc w = target

private theorem placed {words : List Nat} {index : Nat}
    (raw : words[index]? = some 0x94000000) (base target : Nat) :
    Call words index base target ↔
      base % 4 = 0 ∧ target % 4 = 0 ∧
      target < base + 4 * index + 2^27 ∧ base + 4 * index ≤ target + 2^27 := by
  simp only [Call, raw, Option.bind_some]
  constructor
  · rintro ⟨w,h,_⟩
    simp only [relocate, Bool.and_eq_true, beq_iff_eq, Nat.blt_eq, Nat.ble_eq] at h
    split at h
    · omega
    · contradiction
  · intro fits
    have ok : (relocate 0x94000000 (base + 4*index) target).isSome = true := by
      simp only [relocate, Bool.and_eq_true, beq_iff_eq, Nat.blt_eq, Nat.ble_eq]
      split
      · rfl
      · rename_i bad
        exact False.elim (bad ⟨⟨⟨⟨trivial, by omega⟩, fits.2.1⟩, fits.2.2.1⟩, fits.2.2.2⟩)
    obtain ⟨w,h⟩ := Option.isSome_iff_exists.mp ok
    obtain ⟨_,_,_,t,d,_⟩ := correct h
    refine ⟨w, h, ?_, t, d⟩
    rw [patch] at h
    split at h
    · exact h
    · contradiction

/-- Exact placement criterion for both direct edges. No ordering of the
three symbols or common slide is required. -/
theorem adapters (entry inner policy : Nat) :
    Call direct 5 entry inner ∧ Call profile 8 inner policy ↔
      entry % 4 = 0 ∧ inner % 4 = 0 ∧ policy % 4 = 0 ∧
      inner < entry + 20 + 2^27 ∧ entry + 20 ≤ inner + 2^27 ∧
      policy < inner + 32 + 2^27 ∧ inner + 32 ≤ policy + 2^27 := by
  rw [placed (words := direct) (index := 5) rfl, placed (words := profile) (index := 8) rfl]
  omega

#print axioms patch
#print axioms correct
#print axioms adapters

end Fastpq.Security.DispatchLink
