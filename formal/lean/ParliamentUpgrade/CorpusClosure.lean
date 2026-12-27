import ParliamentUpgrade.CorpusClosureSource

/-! The closure builder takes its counters, digest and decision from the same board.
A successful return certifies the accepted entries by an independent recount. -/

-- Rust: crates/iroha_parliament_ballot/src/corpus.rs::pub fn build_closure_record_v1(

namespace ParliamentUpgrade.CorpusClosure
open CorpusRust Parliament BindingRust

private theorem guard_bind {q : Prop} [Decidable q] (v : Option α) :
    ((guard q : Option Unit) >>= fun _ => v) = some a ↔ q ∧ v = some a := by
  by_cases h : q <;> simp [guard, h, failure]

private theorem exact32 {k : Nat} (h : k < 2^32) : (UInt32.ofNat k).toNat = k := by
  change k % (2^32) = k
  exact Nat.mod_eq_of_lt h

private theorem build_fields {pack p s out} (success : build pack p s = some out) :
    ∃ deadline decision, belongs s p.ctx ∧ out = assemble pack p s deadline decision ∧
      validateClosure out.record p.policy = some () := by
  unfold build at success
  by_cases same : belongs s p.ctx
  · simp only [same, guard, pure, bind] at success
    cases time : add64 p.clockTime p.policy.duration with
    | none => simp [time] at success
    | some deadline =>
      cases decision : (BallotRust.decisionIR p.role.val p.policy.risk.val p.ctx.seats.toNat
        s.aye s.nay s.abstain).bind BallotRust.project with
      | none => simp [time, decision] at success
      | some d =>
        cases valid : validateClosure (assemble pack p s deadline d).record p.policy with
        | none => simp [time, decision, valid] at success
        | some u =>
          cases u
          simp [time, decision, valid] at success
          subst out
          exact ⟨_, _, same, rfl, valid⟩
  · simp [same, guard, failure] at success

/-- Each tally in a closure returned by Rust is the recount of its board. The corpus
root commits to those same raw entries and the originating attempt is preserved. -/
theorem builder_refines {h b pack p out} (coherent : Coherent h b)
    (success : build pack p b.state = some out) :
    let entries := (project b).entries
    out.record.aye.toNat = countChoice .aye entries ∧
    out.record.nay.toNat = countChoice .nay entries ∧
    out.record.abstain.toNat = countChoice .abstain entries ∧
    out.record.accepted.toNat = entries.length ∧
    journalRoot h b.state.ctx b.journal.reverse = some out.extra.corpusRoot ∧
    out.extra.content = p.content ∧ out.extra.attempt = p.attempt ∧ out.record.seats = b.state.ctx.seats ∧
    decideBallot (BallotRust.modelBody p.role) (decide (p.policy.risk.val = 3))
      ((project b).tally b.state.ctx.seats.toNat) = some (out.record.outcome, out.record.narrow) := by
  obtain ⟨deadline, decision, same, rfl, valid⟩ := build_fields success
  have inv := reachable_corpus_invariant coherent.reachable
  have sum := inv.conserved
  have bound := inv.bounded
  have width := b.state.ctx.seats.toNat_lt
  change b.state.aye + b.state.nay + b.state.abstain = (project b).entries.length at sum
  have a : b.state.aye < 2^32 := by omega
  have n : b.state.nay < 2^32 := by omega
  have x : b.state.abstain < 2^32 := by omega
  have m : (project b).entries.length < 2^32 := by omega
  have secs := same.2.2.2.2
  have tier : underTier (assemble pack p b.state deadline decision).record p.policy.risk = some () := by
    simp only [validateClosure, guard_bind] at valid
    exact valid.2.2.2.2.2.2
  have decided := ((tier_refines _ _).mp tier).2.2.2
  simp only [assemble, BallotRecord.tally, exact32 a, exact32 n, exact32 x] at decided
  exact ⟨(exact32 a).trans inv.aye, (exact32 n).trans inv.nay, (exact32 x).trans inv.abstain,
    (by simpa only [assemble, accepted_exact coherent] using exact32 m),
    coherent.digest, rfl, rfl, secs.symm, by simpa only [Corpus.tally, project, secs] using decided⟩

end ParliamentUpgrade.CorpusClosure
