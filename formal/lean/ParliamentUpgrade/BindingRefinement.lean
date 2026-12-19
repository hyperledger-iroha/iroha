import ParliamentUpgrade.BindingRust

/-! Refinement for the scalar observations of Core's creation/restore and closing
jury checks. The two canonical digests and the effect hash may fail independently. -/

-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_bindings(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn check_closure(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::pub fn closure_mismatch(

namespace ParliamentUpgrade.BindingRust
open BallotBinding

private theorem guarded {p : Prop} [Decidable p] (k : Unit → Option α) :
    ((guard p : Option Unit) >>= k) = some v ↔ p ∧ k () = some v := by
  by_cases h : p <;> simp [guard, h, failure]

private theorem bind_ok {x : Option α} {k : α → Option β} :
    (x >>= k) = some v ↔ ∃ a, x = some a ∧ k a = some v := by
  cases x <;> simp

private theorem guard_returns (p : Prop) [Decidable p] (u : Unit) :
    (guard p : Option Unit) = some u ↔ p := by
  cases u
  by_cases h : p <;> simp [guard, h, failure]

/-- Core accepts only the fingerprints recomputed from the stored proposal and the
attempt identifier derived from that content and the stored retry sequence. -/
theorem origin_and_subject_checked {d h o a id} (ok : bindings d h o a id = some ()) :
    o.content ≠ 0 ∧ o.digest ≠ 0 ∧ o.effect ≠ 0 ∧ id ≠ 0 ∧
    d.model.fingerprint o.operator a o.extra = some o.fingerprints ∧
    d.model.attemptId o.content o.sequence = some id ∧ h.calculatedSubject = some h.headSubject := by
  simp only [bindings, guarded] at ok
  simp only [bind_ok, guard_returns, exists_const] at ok
  obtain ⟨_, _, _, _, nz, u, p, _⟩ := ok
  cases u
  simp only [proposal, guarded] at p
  simp only [bind_ok, guard_returns, exists_const] at p
  obtain ⟨_, content, hc, rfl, attempt, ha, rfl, digest, hd, eqd, effect, he, eqe, subject, got, same, _⟩ := p
  exact ⟨nz.2.1, nz.2.2.2.1, nz.2.2.1, nz.1, by simp [Digests.model, hc, hd, he, Origin.fingerprints, eqd, eqe], ha, by simpa only [same] using got⟩

theorem origin_checked {d h o a id} (ok : bindings d h o a id = some ()) :
    o.content ≠ 0 ∧ o.digest ≠ 0 ∧ o.effect ≠ 0 ∧ id ≠ 0 ∧
    d.model.fingerprint o.operator a o.extra = some o.fingerprints ∧
    d.model.attemptId o.content o.sequence = some id := by
  obtain ⟨co, di, ef, attempt, fp, idOk, _⟩ := origin_and_subject_checked ok
  exact ⟨co, di, ef, attempt, fp, idOk⟩

/-- The seal supplies attempt and content. Core independently checks the network and
the proposal digest before accepting the closure. -/
theorem closure_checked {h s o id network k} (ok : closure h s o id network k = some ()) :
    k.claims = ⟨network, id, o.content, o.digest⟩ := by
  simp only [closure, bind_ok, guard_returns, exists_const] at ok
  obtain ⟨u, joined, net, digest, _⟩ := ok
  cases u
  simp only [matchesSeal, guarded] at joined
  obtain ⟨content, attempt, _⟩ := joined
  obtain ⟨fields, rest⟩ := k
  cases fields
  simp_all

/-- Map every closure to the claims it actually carries. The witness of a Confirmation
closure is required exactly when that body occurs in the stored evidence. -/
def checkedJury (h : ClosureCalls) (o : Origin) (id network : Nat) (j : BoundJury) : Prop :=
  ∃ s k, closure h s o id network k = some () ∧ j.claims = k.claims

theorem rust_bindings_refine (d : Digests) (h : Inputs) (calls : ClosureCalls)
    (ctx : Enactment.Context) (o : Origin) (a : Enactment.Action) (id : Nat) (b : Bodies)
    (origin : bindings d h o a id = some ())
    (policy : checkedJury calls o id ctx.network b.policy)
    (confirmation : ∀ j, b.confirmation = some j → checkedJury calls o id ctx.network j) :
    BallotBinding.check ⟨ctx, d.model⟩ o id a b = true := by
  obtain ⟨co, di, ef, atId, fp, key⟩ := origin_checked origin
  obtain ⟨_, _, ok, claims⟩ := policy
  refine check_iff.mpr ⟨co, di, ef, atId, fp, key, claims.trans (closure_checked ok), ?_⟩
  intro j hj
  obtain ⟨_, _, accepted, same⟩ := confirmation j hj
  exact same.trans (closure_checked accepted)

end ParliamentUpgrade.BindingRust
