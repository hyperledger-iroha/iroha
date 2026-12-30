import ParliamentUpgrade.CertificateHeaderSource

/-! Facts about the certificate's native header that must hold before a jury certificate
can be accepted. The qualified purpose is tied to the current release's optional record. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::fn validate_context<I: checked::Identities>(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::fn validate_attempt_parts(

namespace ParliamentUpgrade.CertificateHeaderRust
open Parliament

/-- A missing attempt identity, including a local identity-encoder refusal, cannot
validate. A present head binds its subject, version, and nonzero root. -/
theorem context_valid_iff (calls : Calls) (h : Header) (rows : Rows) :
    contextValid calls h rows = true ↔
      h.content ≠ 0 ∧ h.attempt ≠ 0 ∧ h.effect ≠ 0 ∧ calls.attemptId h.content h.sequence = some h.attempt ∧
      h.sequence.toNat ≤ h.policy.sortition.maxGovernanceRetries.toNat ∧ rows ≠ [] ∧
      (match h.expectedHead with
       | .absent subject => subject ≠ 0
       | .present subject version root => subject ≠ 0 ∧ version ≠ 0 ∧ root ≠ 0) := by
  cases head : h.expectedHead <;> cases id : calls.attemptId h.content h.sequence <;>
    simp [contextValid, head, id, ExpectedHead.valid] <;> grind

/-- Required roles and sortition size targets are views of exactly the same frozen list. -/
theorem targets_roles (h : Header) : (h.targets.map fun kv => kv.1.val) = h.requiredRoles := by
  simp [Header.targets, Header.requiredRoles, Policy.roles, List.map_map, Function.comp_def]

theorem policy_requirements {p : Policy} (ok : p.valid = true) :
    p.roles.Pairwise (· < ·) ∧ p.required ≠ [] ∧ (∀ r ∈ p.required, r.valid = true) ∧
    (p.required.any (fun r => bindingRole r.role) = true →
      8 ∈ p.roles ∧ 9 ∈ p.roles ∧ ∃ b, p.binding = some b ∧ b.valid = true) ∧
    p.sortition.maxGovernanceRetries.toNat = 16 ∧ p.lifecycle.enactmentDelay ≤ 604800000 := by
  have order : CertificateRust.windowsAll (fun a b => decide (a < b)) p.roles = true := by
    simpa only [← Nat.not_le] using (show CertificateRust.windowsAll (fun a b => decide (¬ a ≥ b)) p.roles = true from by
      simp only [Policy.valid, Bool.and_eq_true] at ok; grind)
  have sorted := (CertificateRust.windows_iff_pairwise ..).mp order
  simp only [Policy.valid, Bool.and_eq_true] at ok
  obtain ⟨⟨⟨⟨⟨⟨_, nonempty⟩, _⟩, rows⟩, binding⟩, sort⟩, life⟩ := ok
  refine ⟨sorted, by simpa using nonempty, (List.all_eq_true.mp rows), ?_, ?_, ?_⟩
  · intro jury
    cases b : p.binding <;> simp_all
  · simp only [Sortition.valid, decide_eq_true_eq] at sort
    exact sort.2.2.2.2.2.2.2.2.2.2.2
  · simp [Lifecycle.valid] at life
    exact life.2

/-- The successful body policy uses the selected header's risk and target, the
frozen binding profile and duration, and the same V1 profile identifier as the header. -/
theorem ballot_policy_projection {h : Header} {risk role p} (ok : h.ballotPolicy risk role = some p) :
    p.body = role ∧ p.risk = risk ∧ bindingRole role = true ∧ h.policy.valid = true ∧
    p.target = (h.policy.required.find? (fun r => r.role == role)).map (fun r => r.target.toNat) ∧
    ∃ b, h.policy.binding = some b ∧ p.duration = b.casting ∧ p.profile = b.profile := by
  cases br : bindingRole role <;> cases hb : h.policy.binding <;> cases hp : h.policy.valid <;>
    simp [Header.ballotPolicy, br, hb, hp, guard, failure] at ok ⊢
  subst p
  simp

private theorem preamble_passed {calls h rows e} (ok : validate calls h rows = some e) :
    preamble calls h rows = true := by
  cases hp : preamble calls h rows <;> simp_all [validate, CertificateRust.validateCertificate, guard, failure]

theorem rust_header_certificate_refines {calls h rows e} (ok : validate calls h rows = some e) :
    certificateOK (decide (h.risk.val = 3)) e = true := CertificateRust.rust_raw_certificate_refines ok

/-- The earliest permissible closing anchor for certification and the governance-clock
delay are checked in the body scan. Every accepted header supplies its own retry ceiling,
content/attempt binding, nonzero effect and strictly ordered required roles to that scan. -/
theorem rust_header_checked {calls h rows e} (ok : validate calls h rows = some e) :
    purposeValid h.purpose = true ∧ h.policy.valid = true ∧
    calls.attemptId h.content h.sequence = some h.attempt ∧ h.content ≠ 0 ∧ h.attempt ≠ 0 ∧ h.effect ≠ 0 ∧
    h.sequence.toNat ≤ 16 ∧ h.requiredRoles.Pairwise (· < ·) ∧ h.delay ≤ 604800000 ∧
    certificateOK (decide (h.risk.val = 3)) e = true := by
  have header := preamble_passed ok
  simp only [preamble, Bool.and_eq_true] at header
  have rules := policy_requirements header.1.2
  have ctx := (context_valid_iff ..).mp header.2
  refine ⟨header.1.1, header.1.2, ctx.2.2.2.1, ctx.1, ctx.2.1, ctx.2.2.1, ?_, rules.1,
    rules.2.2.2.2.2, rust_header_certificate_refines ok⟩
  have cap := rules.2.2.2.2.1
  have bound := ctx.2.2.2.2.1
  omega

private theorem bind_witness {x : Option α} {fn : α → Option β} {v : β} :
    (x >>= fn) = some v ↔ ∃ a, x = some a ∧ fn a = some v := by
  cases x <;> simp

/-- In the same successful execution, every validated binding height is at most the
certifying closure height. Adding this header's frozen delay to the certifying timestamp
fits Rust's checked u64 operation. The public-role list is projected from this header. -/
theorem rust_certification_chronology {calls h raw e} (ok : validate calls h raw = some e) :
    e.requiredPublic = h.requiredRoles.filter (· < 8) ∧
    e.certifiedTime + h.delay < 2^64 ∧
    ∃ rows, raw.mapM (fun (s, payload) =>
      CertificateRust.validateBody (bodyCalls calls h) h.content h.attempt h.risk s payload) = some rows ∧
      ∀ r ∈ rows, r.resultHeight ≤ e.certifiedHeight := by
  simp only [validate, CertificateRust.validateCertificate, bind_witness, Option.pure_def, Option.some.injEq] at ok
  obtain ⟨_, _, rows, hm, ⟨p, n, c⟩, hs, rfl⟩ := ok
  simp only [CertificateRust.validate, bind_witness, Option.pure_def, Option.some.injEq] at hs
  obtain ⟨_, _, ⟨j, narrow⟩, _, confirm, _, _, hg, eq⟩ := hs
  cases eq
  have passed : CertificateRust.finish rows j narrow c h.delay = true := by
    by_cases hp : CertificateRust.finish rows j narrow c h.delay = true
    · exact hp
    · simp [guard, hp, failure] at hg
  simp only [CertificateRust.finish, Bool.and_eq_true, Bool.not_eq_true', List.any_eq_false,
    decide_eq_true_eq, Nat.not_lt] at passed
  exact ⟨rfl, passed.2, rows, hm, passed.1.2⟩

end ParliamentUpgrade.CertificateHeaderRust
