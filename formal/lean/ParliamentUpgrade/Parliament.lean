import ParliamentUpgrade.ParliamentCorpus
import ParliamentUpgrade.ParliamentFindings

/-! Decision projection of the validated anonymous Parliament certificate.
Identities stand for authenticated values. Seals, immutable policy including its ordered
public body sequence, endorsements, and the closure records' chronology, counts and
cryptographic bindings must be validated by their respective producers. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/certificate.rs::impl AnonymousBallotCertificateBindingV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::fn validate_public_finding_using<
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::pub fn confirms(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::impl AnonymousParliamentBodyBindingV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::impl AnonymousGovernanceCertificateV1 {
-- Rust: crates/iroha_core/src/governance/parliament_anonymous.rs::pub fn close_ballot<F>(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/election.rs::fn exclude_policy_jury(
-- Rust: crates/iroha_core/src/governance/parliament_anonymous/election.rs::pub(super) fn register_confirmation(

namespace ParliamentUpgrade.Parliament

/-- The assignment identifiers and counts carried by a public finding for a sealed body.
The endorsement digest and assignment eligibility are authenticated inputs. -/
structure Finding where
  role : Nat
  seats : Nat
  claimedQuorum : Nat
  endorsements : Nat
  assignments : List Nat
  resultHeight : Nat
  deriving Repr

def Finding.check (f : Finding) : Bool :=
  decide (0 < f.seats ∧ f.claimedQuorum = quorum f.seats ∧
    f.endorsements = quorum f.seats ∧ f.assignments.length = f.endorsements ∧
    0 ∉ f.assignments ∧ f.assignments.Pairwise (· < ·))

/-- Public findings have exactly the least two-thirds quorum, made up of distinct
nonzero assignments. Adding an extra endorsement invalidates the witness. -/
theorem finding_exact_quorum {f : Finding} (h : f.check = true) :
    f.assignments.length = quorum f.seats ∧ f.assignments.Nodup ∧ 0 ∉ f.assignments := by
  obtain ⟨_, _, count, len, nz, ordered⟩ := of_decide_eq_true h
  exact ⟨len.trans count, ordered.imp (fun lt => Nat.ne_of_lt lt), nz⟩

/-- The counts and draw/closure metadata of a jury. The body role comes from its
certificate slot. The result position and time are taken from the closing block. -/
structure Jury where
  tally : Tally
  pulse : Nat
  requestHeight : Nat
  sequence : Nat
  resultHeight : Nat
  resultTime : Nat
  resultPosition : Nat
  deriving Repr

/-- The Confirmation draw is registered with the narrow Policy closure. A retry
registers strictly later. Its sortition pulse must differ from the Policy pulse. -/
def freshConfirmation (p c : Jury) : Bool :=
  decide (p.pulse ≠ c.pulse ∧
    (if c.sequence = 0 then c.requestHeight = p.resultHeight else p.resultHeight < c.requestHeight))

/-- The eligible snapshot Core passes to Confirmation sortition. -/
def confirmationCandidates (eligible policyMembers : List Nat) : List Nat :=
  eligible.filter (fun x => !policyMembers.contains x)

theorem confirmation_seats_disjoint {eligible policyMembers seated : List Nat}
    (draw : ∀ x ∈ seated, x ∈ confirmationCandidates eligible policyMembers) :
    ∀ x ∈ seated, x ∈ eligible ∧ x ∉ policyMembers := by
  intro x hx
  simpa [confirmationCandidates] using draw x hx

/-- Slot projection from a canonical certificate and its frozen policy.
The policy's public roles are supplied in canonical order. Each jury is bound to the
same network, attempt and proposal by the checked identifiers and closure validation. -/
structure Evidence where
  requiredPublic : List Nat
  findings : List Finding
  policy : Jury
  confirmation : Option Jury
  deriving Repr

def Evidence.certifying (e : Evidence) := e.confirmation.getD e.policy
def Evidence.certifiedHeight (e : Evidence) := e.certifying.resultHeight
def Evidence.certifiedTime (e : Evidence) := e.certifying.resultTime
def Evidence.certifiedPosition (e : Evidence) := e.certifying.resultPosition

def publicFindingsOK (e : Evidence) : Bool :=
  decide (e.findings.map Finding.role = e.requiredPublic) &&
  e.findings.all (fun f => f.check && decide (f.resultHeight ≤ e.certifiedHeight))

def confirmationOK (emergency : Bool) (p : Jury) (c : Option Jury) (narrow : Bool) : Bool :=
  match narrow, c with
  | false, none => true
  | true, some jury =>
    freshConfirmation p jury &&
    decide (p.resultHeight ≤ jury.resultHeight) &&
    match decideBallot .confirmation emergency jury.tally with
    | some (.approved, _) => true
    | _ => false
  | _, _ => false

def certificateOK (emergency : Bool) (e : Evidence) : Bool :=
  publicFindingsOK e &&
    match decideBallot .policy emergency e.policy.tally with
    | some (.approved, narrow) => confirmationOK emergency e.policy e.confirmation narrow
    | _ => false

/-- Complete characterization against independent decision rules. Once the public
findings are valid, a wide approval finishes at Policy, and a narrow approval needs
a second approval from a fresh draw. These conditions suffice on the projected data. -/
theorem certificate_iff (emergency : Bool) (e : Evidence) :
    certificateOK emergency e = true ↔
      publicFindingsOK e = true ∧ ApprovalRule .policy emergency e.policy.tally ∧
      (match e.confirmation with
      | none => narrowMargin e.policy.tally = false
      | some c => narrowMargin e.policy.tally = true ∧ freshConfirmation e.policy c = true ∧
        e.policy.resultHeight ≤ c.resultHeight ∧ ApprovalRule .confirmation emergency c.tally) := by
  have classification (body : Body) (t : Tally) :
      (∃ n, decideBallot body emergency t = some (.approved, n)) ↔
      ApprovalRule body emergency t := by
    constructor
    · rintro ⟨n, hn⟩
      exact ((approval_iff ..).mp hn).1
    · intro h
      exact ⟨_, (approval_iff ..).mpr ⟨h, rfl⟩⟩
  cases h : decideBallot .policy emergency e.policy.tally with
  | none =>
    have hn : ¬ApprovalRule .policy emergency e.policy.tally := by
      simp [← classification, h]
    simp [certificateOK, h, hn]
  | some decision =>
    rcases decision with ⟨outcome, narrow⟩
    cases outcome with
    | noQuorum | rejected =>
      have hn : ¬ApprovalRule .policy emergency e.policy.tally := by
        simp [← classification, h]
      simp [certificateOK, h, hn]
    | approved =>
      obtain ⟨hr, hm⟩ := (approval_iff ..).mp h
      cases hc : e.confirmation with
      | none => cases narrow <;> simp [certificateOK, confirmationOK, hc, h, hr, hm]
      | some c =>
        have classC := classification .confirmation c.tally
        cases d : decideBallot .confirmation emergency c.tally with
        | none => cases narrow <;> simp_all [certificateOK, confirmationOK]
        | some value =>
          rcases value with ⟨o, _⟩
          cases o <;> cases narrow <;> simp_all [certificateOK, confirmationOK]

theorem certificate_policy_approved {emergency e} (h : certificateOK emergency e = true) :
    ∃ narrow, decideBallot .policy emergency e.policy.tally = some (.approved, narrow) :=
  ⟨_, (approval_iff ..).mpr ⟨((certificate_iff ..).mp h).2.1, rfl⟩⟩

/-- Every required public body has a checked finding no later than certification. -/
theorem certificate_has_required_finding {emergency e} (h : certificateOK emergency e = true)
    {role} (required : role ∈ e.requiredPublic) :
    ∃ f ∈ e.findings, f.role = role ∧ f.check = true ∧ f.resultHeight ≤ e.certifiedHeight := by
  have hf := ((certificate_iff ..).mp h).1
  simp [publicFindingsOK, List.all_eq_true] at hf
  rw [← hf.1, List.mem_map] at required
  obtain ⟨f, member, hr⟩ := required
  exact ⟨f, member, hr, hf.2 f member⟩

theorem certificate_narrow_needs_confirmation {emergency e}
    (h : certificateOK emergency e = true) (narrow : narrowMargin e.policy.tally = true) :
    ∃ c, e.confirmation = some c ∧ freshConfirmation e.policy c = true ∧
      ApprovalRule .confirmation emergency c.tally := by
  have hc := ((certificate_iff ..).mp h).2.2
  cases eq : e.confirmation with
  | none => simp [eq, narrow] at hc
  | some c =>
    simp [eq, narrow] at hc
    exact ⟨c, rfl, hc.1, hc.2.2⟩

-- At exactly five percent the strict inequality does not call for Confirmation.
example : decideBallot .policy false ⟨60, 21, 19, 0⟩ = some (.approved, false) := by decide
-- The adjacent quorate tally does require Confirmation.
example : decideBallot .policy false ⟨60, 21, 20, 0⟩ = some (.approved, true) := by decide

end ParliamentUpgrade.Parliament
