import ParliamentUpgrade.Parliament
import ParliamentUpgrade.Enactment

/-! The proposal identity carried by each closing jury. Core checks the original stored
proposal at creation and restore, and compares each closure to that attempt before recording
it. Identity functions denote canonical Rust encodings and domain-separated hashes. They
can refuse on local failure. All results are stated as equality of computed identifiers. -/

-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_proposal_bindings(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn check_closure(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::fn validate_restored_bodies(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/ballot_lifecycle.rs::fn check_board_identity(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::pub fn closure_mismatch(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/digests.rs::pub fn proposal_digest_v1(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/identity.rs::pub fn checked_anonymous_governance_attempt_id_v1(
-- Rust: crates/iroha_data_model/src/governance/types.rs::impl ProposalContentId {
-- Rust: crates/iroha_data_model/src/governance/types.rs::pub fn checked_effect_preimage_hash_v1(

namespace ParliamentUpgrade.BallotBinding

structure Claims where
  network : Nat
  attempt : Nat
  content : Nat
  digest : Nat
  deriving DecidableEq

structure BoundJury where
  jury : Parliament.Jury
  claims : Claims

structure Bodies where
  requiredPublic : List Nat
  findings : List Parliament.Finding
  policy : BoundJury
  confirmation : Option BoundJury

def Bodies.evidence (b : Bodies) : Parliament.Evidence :=
  ⟨b.requiredPublic, b.findings, b.policy.jury, b.confirmation.map BoundJury.jury⟩

structure Fingerprints where
  content : Nat
  digest : Nat
  effect : Nat
  deriving DecidableEq

/-- The signed operator, attempt sequence, and remaining canonical payload inputs omitted
by the shared change-set projection (including Cancel's proposed time and frozen notice).
The final three values are stored with the attempt. -/
structure Origin where
  operator : Nat
  sequence : Nat
  extra : Nat
  content : Nat
  digest : Nat
  effect : Nat

def Origin.fingerprints (o : Origin) : Fingerprints := ⟨o.content, o.digest, o.effect⟩

/-- Computations over the full stored proposal and over its content ID and attempt sequence.
The execution context provides the same functions independently of claimant-supplied IDs. -/
structure Hashes where
  fingerprint : Nat → Enactment.Action → Nat → Option Fingerprints
  attemptId : Nat → Nat → Option Nat

structure AuthenticatedContext extends Enactment.Context where
  hashes : Hashes

/-- Match every closing jury to its network and to the same canonical content, digest
and attempt. Require the stored effect hash to match the original effect preimage. -/
def check (c : AuthenticatedContext) (o : Origin) (attempt : Nat)
    (action : Enactment.Action) (b : Bodies) : Bool :=
  let expected : Claims := ⟨c.network, attempt, o.content, o.digest⟩
  decide (o.content ≠ 0 ∧ o.digest ≠ 0 ∧ o.effect ≠ 0 ∧ attempt ≠ 0 ∧
    c.hashes.fingerprint o.operator action o.extra = some o.fingerprints ∧
    c.hashes.attemptId o.content o.sequence = some attempt ∧
    b.policy.claims = expected) &&
    b.confirmation.all (fun jury => jury.claims == expected)

structure Verified (c : AuthenticatedContext) (o : Origin) (attempt : Nat)
    (action : Enactment.Action) (b : Bodies) : Prop where
  content : o.content ≠ 0
  digest : o.digest ≠ 0
  effect : o.effect ≠ 0
  attemptNonzero : attempt ≠ 0
  original : c.hashes.fingerprint o.operator action o.extra = some o.fingerprints
  identity : c.hashes.attemptId o.content o.sequence = some attempt
  policy : b.policy.claims = ⟨c.network, attempt, o.content, o.digest⟩
  confirmation : ∀ jury, b.confirmation = some jury →
    jury.claims = ⟨c.network, attempt, o.content, o.digest⟩

theorem check_iff {c o attempt action bodies} :
    check c o attempt action bodies = true ↔ Verified c o attempt action bodies := by
  simp only [check, Bool.and_eq_true, decide_eq_true_eq]
  constructor
  · rintro ⟨⟨hc, hd, he, ha, orig, key, policy⟩, confirm⟩
    refine ⟨hc, hd, he, ha, orig, key, policy, ?_⟩
    intro jury h
    simpa [h] using confirm
  · intro v
    refine ⟨⟨v.content, v.digest, v.effect, v.attemptNonzero, v.original, v.identity, v.policy⟩, ?_⟩
    cases h : bodies.confirmation with
    | none => rfl
    | some j => simp [v.confirmation j h]

end ParliamentUpgrade.BallotBinding
