import ParliamentUpgrade.SealRustSource

/-! Every seal accepted by the certificate validator binds the immutable request to
the policy target, future pulse, canonical election retry and sealed roster. -/
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::impl AnonymousSealedBodyV1 {
-- Rust: crates/iroha_data_model/src/governance/types.rs::impl SortitionRequestV1 {

namespace ParliamentUpgrade.SealRust
open CertificateRust

/-- Admission of the immutable draw request, including the optional same-session
consumption floor. The certificate only uses the nonempty, floor-free instance. -/
structure RequestValid (ids : Identities) (id : Nat) (r : RequestPreimage)
    (consumed : Option Nat) (allowEmpty : Bool) : Prop where
  identifiers : id ≠ 0 ∧ r.attempt ≠ 0 ∧ r.election ≠ 0 ∧ r.candidateRoot ≠ 0 ∧ r.beaconSession ≠ 0
  canonical : ids.request r = some id
  pool : (allowEmpty = true ∨ 0 < r.candidates.toNat) ∧ r.candidates.toNat ≤ 65536
  target : 0 < r.target.toNat ∧ r.target.toNat ≤ 1000
  pulse : 0 < r.requestHeight ∧ r.requestHeight < r.pulseHeight
  fresh : ∀ h ∈ consumed, h < r.pulseHeight

theorem requestValid_iff (ids id r consumed allowEmpty) :
    requestValid ids id r consumed allowEmpty = true ↔ RequestValid ids id r consumed allowEmpty := by
  cases consumed <;> cases allowEmpty <;> simp [requestValid] <;> constructor
  all_goals
    first
    | rintro ⟨ids', canonical, pool, target, pulse, fresh⟩
      simp_all
      omega
    | intro guards
      constructor <;> simp_all <;> omega

structure SealValid (ids : Identities) (p : Policy) (attempt : Nat) (s : SealInput) (f : Fields) : Prop where
  request : RequestValid ids s.request (preimage s f) none false
  identifiers : s.instanceId ≠ 0 ∧ s.election ≠ 0 ∧ s.pulseId ≠ 0 ∧ f.roster ≠ 0 ∧ f.assignment ≠ 0
  bound : f.requestAttempt = attempt ∧ f.requestElection = s.election ∧ f.requestRole = s.role
  seats : ∃ target, p.targets.lookup s.role = some target ∧ f.target.toNat = target.toNat ∧
    0 < s.seats.toNat ∧ s.seats.toNat ≤ target.toNat ∧ s.seats.toNat ≤ f.candidates.toNat
  retry : s.sequence ≤ p.maxRetries
  election : ids.election attempt s.role s.sequence = some s.election
  roster : ids.body s.election f.roster = some s.instanceId

theorem validSeal_iff (ids p attempt s f) :
    validSeal ids p attempt s f = true ↔ SealValid ids p attempt s f := by
  unfold validSeal
  cases lookup : p.targets.lookup s.role with
  | none =>
    simp only [Bool.false_eq_true, false_iff]
    rintro ⟨_, _, _, ⟨t, ht, _⟩, _⟩
    simp [lookup] at ht
  | some t =>
    simp [beq_iff_eq, requestValid_iff]
    constructor
    · intro h
      constructor
      all_goals grind [requestValid_iff]
    · rintro ⟨request, ids', bound, ⟨t', ht, target, positive, seats, count⟩, retry, election, roster⟩
      rw [lookup] at ht
      cases ht
      grind [requestValid_iff]

private theorem validateBody_seal {h content attempt risk s v b}
    (ok : validateBody h content attempt risk s v = some b) :
    h.validSeal attempt s = true ∧ s.pulseHeight < s.height := by
  unfold validateBody at ok
  by_cases hs : h.validSeal attempt s <;> by_cases ht : s.pulseHeight < s.height
  · exact ⟨hs, ht⟩
  all_goals simp [hs, ht, guard, failure] at ok

private theorem mapped_input {α β : Type} {rows : List α} {f : α → Option β} {result : List β}
    (mapped : rows.mapM f = some result) : ∀ r ∈ rows, ∃ x, f r = some x := by
  induction rows generalizing result with
  | nil => simp
  | cons a rs ih =>
    cases head : f a <;> cases tail : rs.mapM f <;> simp_all [List.mapM_cons]

/-- A successful certificate implies the concrete seal contract for each input row.
The result height follows the future pulse identified by that row's request. -/
theorem certificate_seals {h ids p fields content attempt risk preamble required rows delay evidence}
    (ok : validateCertificate (bodyCalls h ids p fields) content attempt risk preamble
      required rows delay = some evidence) :
    ∀ s payload, (s, payload) ∈ rows → SealValid ids p attempt s (fields s.payload) ∧
      s.requestHeight < s.pulseHeight ∧ s.pulseHeight < s.height := by
  have chain := Option.bind_eq_some_iff.mp ok
  obtain ⟨_, _, afterGuard⟩ := chain
  obtain ⟨_, mapped, _⟩ := Option.bind_eq_some_iff.mp afterGuard
  intro s payload mem
  obtain ⟨row, accepted⟩ := mapped_input mapped _ mem
  have ⟨passes, before⟩ := validateBody_seal accepted
  have valid := (validSeal_iff ..).mp passes
  exact ⟨valid, valid.request.pulse.2, before⟩

end ParliamentUpgrade.SealRust
