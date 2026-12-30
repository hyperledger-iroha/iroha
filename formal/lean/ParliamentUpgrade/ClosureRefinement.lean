import ParliamentUpgrade.BindingRefinement

/-! A closure supplies raw counters and its recorded outcome to the production binding.
The decision is recomputed by the compiled decision program before hashing the full record. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/closure.rs::fn validate_under_tier(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/closure.rs::pub fn validate(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/certificate.rs::pub fn validate(

namespace ParliamentUpgrade.BindingRust
open Parliament

private theorem guarded {p : Prop} [Decidable p] (x : Option α) :
    ((guard p : Option Unit) >>= fun _ => x) = some v ↔ p ∧ x = some v := by
  by_cases h : p <;> simp [guard, h, failure]

private theorem add64_eq (a b c : Nat) : add64 a b = some c ↔ a + b < 2^64 ∧ c = a + b := by
  by_cases h : a + b < 2^64 <;> simp [add64, h, eq_comm]

/-- Successful closure validation agrees in both directions on its timestamps, count,
outcome and narrow flag. This covers u64 height/time overflow and every u32 tally. -/
theorem tier_refines (r : BallotRecord) (risk : Fin 4) :
    underTier r risk = some () ↔
    closureDue r.openingHeight r.openingTime r.clockHeight r.clockTime r.duration r.closeHeight r.closeTime ∧
    r.deadline = r.clockTime + r.duration ∧ r.tally.turnout = r.accepted.toNat ∧
    decideBallot (BallotRust.modelBody r.body) (decide (risk.val = 3)) r.tally = some (r.outcome, r.narrow) := by
  simp only [underTier, BallotRust.rust_decision_refines, guarded, add64_eq, closureDue, decide_eq_true_eq]
  change _ ↔ _ ∧ _ ∧ _ ∧ decideBallot _ _ r.tally = _
  cases h : decideBallot (BallotRust.modelBody r.body) (decide (risk.val = 3)) r.tally with
  | none => simp [BallotRecord.tally] at h; simp [h, BallotRecord.tally]
  | some pair =>
    obtain ⟨out, narrow⟩ := pair
    simp only [BallotRecord.tally] at h
    by_cases ho : out = r.outcome <;> by_cases hn : narrow = r.narrow <;>
      simp [h, BallotRecord.tally, Tally.turnout, guard, ho, hn, failure] <;> grind only

/-- A ballot accepted as a certificate body has an approved result from the actual jury
code and a matching full-record hash from the canonical codec. -/
theorem closure_approval {r p root hash} (accepted : validateApproval r p root hash = some ()) :
    decideBallot (BallotRust.modelBody r.body) (decide (p.risk.val = 3)) r.tally =
      some (.approved, r.narrow) ∧ hash r = some root := by
  cases hv : validateClosure r p with
  | none => simp [validateApproval, hv] at accepted
  | some u =>
    cases u
    have out : r.outcome = .approved := by
      by_cases yes : r.outcome = .approved
      · exact yes
      · simp [validateApproval, hv, guard, yes, failure] at accepted
    have exactHash : hash r = some root := by
      cases hh : hash r with
      | none => simp [validateApproval, hv, guard, out, failure, hh] at accepted
      | some v =>
        by_cases eq : v = root
        · simp [eq]
        · simp [validateApproval, hv, guard, out, failure, hh, eq] at accepted
    simp only [validateClosure, guarded] at hv
    obtain ⟨_, _, _, _, _, _, counted⟩ := hv
    exact ⟨by simpa only [out] using ((tier_refines r p.risk).mp counted).2.2.2, exactHash⟩

end ParliamentUpgrade.BindingRust
