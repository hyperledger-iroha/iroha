import ParliamentUpgrade.BallotPrograms
import ParliamentUpgrade.ParliamentBallot

/-! All-input refinement of the compiled Rust jury decision. The observation tags cover
all ten native bodies and four risk tiers. Each malformed tally retains its Rust error
class until projection to the abstract decision. The outer Option of the generated IR
records defined execution within the checked integer fragment. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/outcome.rs::pub fn decide(
-- Rust: crates/iroha_data_model/src/governance/types.rs::pub const fn parliament_quorum_seats_v1(

namespace ParliamentUpgrade.BallotRust
open ParliamentUpgrade.Parliament

/-- Input tags are assigned by the Rust observation wrapper's exhaustive variant table. -/
def modelBody (tag : Fin 10) : Body :=
  if tag.val ≤ 7 then .publicBody else if tag.val = 8 then .policy else .confirmation

/-- Result tags preserve every Rust decision (including its narrow flag) and distinguish
a non-binding body, an invalid seat count and an excess corpus in validation order. -/
def expectedTag (b : Body) (emergency : Bool) (t : Tally) : Nat :=
  match decideBallot b emergency t with
  | none => if b = .publicBody then 0 else if t.seats < 3 ∨ 1000 < t.seats then 1 else 2
  | some (.approved, narrow) => if narrow then 6 else 5
  | some (.rejected, narrow) => if narrow then 9 else 7
  | some (.noQuorum, narrow) => if narrow then 10 else 8

def project : Nat → Option (Outcome × Bool)
  | 5 => some (.approved, false)
  | 6 => some (.approved, true)
  | 7 => some (.rejected, false)
  | 8 => some (.noQuorum, false)
  | 9 => some (.rejected, true)
  | 10 => some (.noQuorum, true)
  | _ => none

private theorem project_expected (b emergency t) :
    project (expectedTag b emergency t) = decideBallot b emergency t := by
  cases h : decideBallot b emergency t with
  | none =>
    simp only [expectedTag, h]
    split <;> first | rfl | split <;> rfl
  | some p =>
    rcases p with ⟨o, n⟩
    cases o <;> cases n <;> simp [expectedTag, h, project]

/-- The compiler simplifies the quotient/remainder formula to a subtraction. Its return
range holds even at the maximum u32 seat count. -/
theorem rust_quorum_of_lt {s : Nat} (hs : s < 2^32) : quorumIR s = some (quorum s) := by
  simp [quorumIR, quorum, Nat.div_le_self]
  omega

theorem rust_quorum_refines (s : UInt32) : quorumIR s.toNat = some (quorum s.toNat) :=
  rust_quorum_of_lt s.toNat_lt

private theorem wrapped_seat_test {s : Nat} (hs : s < 65536) :
    (s + 65533) % 65536 < 998 ↔ 3 ≤ s ∧ s ≤ 1000 := by omega

set_option maxRecDepth 8192 in
/-- The compiled Rust program returns the specified decision or the precise rejection class
for every input in the native domain. Overflow, count mismatch and IR failure are unreachable. -/
theorem rust_decision_exact (body : Fin 10) (risk : Fin 4) (seats : UInt16) (aye nay abstain : UInt32) :
    decisionIR body.val risk.val seats.toNat aye.toNat nay.toNat abstain.toNat =
      some (expectedTag (modelBody body) (decide (risk.val = 3))
        ⟨seats.toNat, aye.toNat, nay.toNat, abstain.toNat⟩) := by
  have hs : seats.toNat < 65536 := seats.toNat_lt
  have ha : aye.toNat < 4294967296 := aye.toNat_lt
  have hn : nay.toNat < 4294967296 := nay.toNat_lt
  have hx : abstain.toNat < 4294967296 := abstain.toNat_lt
  have hb : body.val < 256 := by have := body.isLt; omega
  have hr : risk.val < 256 := by have := risk.isLt; omega
  have he : risk.val > 2 ↔ risk.val = 3 := by have := risk.isLt; omega
  have hq : seats.toNat - seats.toNat / 3 = quorum seats.toNat := by unfold quorum; omega
  simp only [decisionIR, hb, hr, hs, ha, hn, hx, and_self, if_true, wrapped_seat_test hs,
    expectedTag, decideBallot, validTally, modelBody, Tally.turnout, narrowMargin]
  simp only [Bool.not_eq_true', decide_eq_false_iff_not, decide_eq_true_eq,
    Bool.and_eq_true, Bool.and_true, Bool.and_false,
    Nat.zero_le, true_and, he, hq]
  have hqle : quorum seats.toNat ≤ seats.toNat := by rw [← hq]; omega
  have hm : max (quorum seats.toNat) 3 < 9223372036854775808 := by omega
  have hd : (aye.toNat - nay.toNat) * 100 < 9223372036854775808 := by omega
  have hv : (aye.toNat + nay.toNat) * 5 < 9223372036854775808 := by omega
  have hsLarge : seats.toNat < 9223372036854775808 := by omega
  have haLarge : aye.toNat < 9223372036854775808 := by omega
  have hnLarge : nay.toNat < 9223372036854775808 := by omega
  have hxLarge : abstain.toNat < 9223372036854775808 := by omega
  have hadd : aye.toNat + nay.toNat < 9223372036854775808 := by omega
  have hsum : aye.toNat + nay.toNat + abstain.toNat < 9223372036854775808 := by omega
  have hdiff : aye.toNat - nay.toNat < 9223372036854775808 := by omega
  simp [Nat.add_comm nay.toNat aye.toNat, haLarge, hnLarge, hxLarge, hsLarge, hadd, hsum,
    hdiff, hm, hd, hv, Nat.div_le_self, Nat.mul_comm 100, Nat.mul_comm 5]
  by_cases hPublic : body.val ≤ 7
  · simp [hPublic, Nat.not_lt.mpr hPublic]
  by_cases hSeats : 3 ≤ seats.toNat ∧ seats.toNat ≤ 1000
  · have h15 : seats.toNat < 32768 := by omega
    have h15q : seats.toNat / 3 < 32768 := by omega
    simp [hPublic, hSeats.1, hSeats.2, h15, h15q]
    grind
  · have hbad : seats.toNat < 3 ∨ 1000 < seats.toNat := by omega
    by_cases hPolicy : body.val = 8 <;> simp [hPublic, hPolicy, hSeats, hbad] <;> grind

/-- Forward simulation at the abstract outcome boundary includes both successful and
erroneous calls. The exact-result theorem separately guarantees defined execution. -/
theorem rust_decision_refines (body : Fin 10) (risk : Fin 4) (seats : UInt16) (aye nay abstain : UInt32) :
    (decisionIR body.val risk.val seats.toNat aye.toNat nay.toNat abstain.toNat).bind project =
      decideBallot (modelBody body) (decide (risk.val = 3))
        ⟨seats.toNat, aye.toNat, nay.toNat, abstain.toNat⟩ := by
  rw [rust_decision_exact]
  exact project_expected ..

end ParliamentUpgrade.BallotRust
