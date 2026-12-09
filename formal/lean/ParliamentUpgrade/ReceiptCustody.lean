import ParliamentUpgrade.Enactment

/-! Admission into a block's bounded G3 receipt list and the paired World transaction.
The list is newest-first, the reverse of the Rust append order. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub const RUNTIME_ENACTMENT_RESULTS_PER_BLOCK_V1:
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub const RUNTIME_ENACTMENT_RECEIPT_MAX_BYTES_V1:
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn fits(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/runtime_enactment.rs::pub fn admit(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::pub(super) fn inspect_result_capacity(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/world_pass/runtime_upgrade.rs::fn produce(

namespace ParliamentUpgrade.ReceiptCustody
open Enactment

structure Block where
  height : Nat
  time : Nat
  /-- Length of the complete original canonical frame, including its attempt-state digest. -/
  frameLen : Receipt → Option Nat
  /-- World storage admitted the original transaction and custody allocation succeeded. -/
  canStore : Receipt → Bool

def admits (b : Block) (held : List Receipt) (r : Receipt) : Bool :=
  decide (0 < r.atPass.height ∧ r.atPass.height = b.height ∧ r.atPass.time = b.time ∧
    held.head?.all (·.atPass.position < r.atPass.position) ∧ r.attempt ∉ held.map Receipt.attempt ∧
    (b.frameLen r).any (· ≤ 1024) ∧ held.length < 16 ∧ b.canStore r)

/-- All outcomes published by this pass use the same bounded custody as the World receipt. -/
def withCustody (b : Block) (held : List Receipt) (c : Context) : Context :=
  { c with admitReceipt := admits b held }

inductive Reachable (b : Block) : List Receipt → Prop
  | empty : Reachable b []
  | add {held r} : Reachable b held → admits b held r = true → Reachable b (r :: held)

structure Valid (b : Block) (held : List Receipt) : Prop where
  capacity : held.length ≤ 16
  attempts : (held.map Receipt.attempt).Nodup
  positions : held.Pairwise fun a p => p.atPass.position < a.atPass.position
  blockBound : ∀ r ∈ held, r.atPass.height = b.height ∧ r.atPass.time = b.time ∧
    ∃ bytes, b.frameLen r = some bytes ∧ bytes ≤ 1024

theorem reachable_valid {b held} (h : Reachable b held) : Valid b held := by
  induction h with
  | empty => exact ⟨by decide, by decide, .nil, by simp⟩
  | @add held r _ admitted ih =>
    obtain ⟨_, height, time, pos, unique, frame, capacity, _⟩ := of_decide_eq_true admitted
    refine ⟨by simp; omega, List.nodup_cons.mpr ⟨unique, ih.attempts⟩, .cons ?_ ih.positions, ?_⟩
    · intro p hp
      cases held with
      | nil => cases hp
      | cons last rest =>
        simp only [List.head?_cons, Option.all_some, decide_eq_true_eq] at pos
        rcases List.mem_cons.mp hp with rfl | mem
        · exact pos
        · exact Nat.lt_trans (List.pairwise_cons.mp ih.positions |>.1 p mem) pos
    · intro p hp
      rcases List.mem_cons.mp hp with rfl | mem
      · exact ⟨height, time, by simpa [Option.any_eq_true] using frame⟩
      · exact ih.blockBound p mem

/-- A visible status or business effect has an admitted receipt at the same position. -/
theorem execution_enters_custody {b held c cert rows after} (old : Reachable b held)
    (ok : execute (withCustody b held c) cert rows = some after) :
    ∃ receipt, after.receipt = some receipt ∧ after.terminal = some receipt.verdict ∧
      receipt.attempt = cert.attempt ∧ receipt.atPass = c.atPass ∧ Reachable b (receipt :: held) := by
  obtain ⟨_, v, r, _, _, _, entered, rfl⟩ := committed_iff.mp ok
  exact ⟨_, rfl, rfl, rfl, rfl, .add old entered⟩

/-- This position can be retried without publishing a receipt, terminal status or effect. -/
theorem full_has_no_effect {b held} (full : 16 ≤ held.length) (c cert rows) :
    execute (withCustody b held c) cert rows = none := by
  cases h : execute (withCustody b held c) cert rows with
  | none => rfl
  | some after =>
    obtain ⟨_, v, _, _, _, _, entered, _⟩ := committed_iff.mp h
    have bound := (of_decide_eq_true (show admits b held ⟨cert.attempt, c.atPass, v⟩ = true from entered)).2.2.2.2.2.2.1
    omega

end ParliamentUpgrade.ReceiptCustody
