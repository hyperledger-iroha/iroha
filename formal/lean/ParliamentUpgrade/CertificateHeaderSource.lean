import ParliamentUpgrade.CertificateRefinement

/-! Generated from the Rust certificate header and the frozen attempt policy.
Digest identifiers have their unsigned big-endian representation, with zero for
the all-zero byte array. Duration, capacity and bond quantities use exact naturals. -/

-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::impl FrozenParliamentAttemptPolicyV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::impl FrozenBallotPolicyV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate.rs::impl AnonymousGovernanceCertificateV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::impl ParliamentBallotPurposeV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/candidate_testing.rs::impl ParliamentCandidateTestingPolicyV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/purpose.rs::impl ParliamentNetworkBootstrapV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/bytes.rs::impl ProofProfileIdV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::fn validate_attempt_parts(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::pub fn check_body_size(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::impl FrozenSortitionPolicyV1 {
-- Rust: crates/iroha_data_model/src/parameter/parliament_lifecycle.rs::pub(crate) fn check_sortition_fields(
-- Rust: crates/iroha_data_model/src/parameter/parliament_lifecycle.rs::fn is_integral_bond(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::impl FrozenLifecyclePolicyV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::impl FrozenBindingAttemptPolicyV1 {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/policy.rs::impl BallotCapacityCommitmentV1 {
-- Rust: crates/iroha_data_model/src/parameter/parliament_ballot.rs::impl ParliamentBallotParametersV1 {
-- Rust: crates/iroha_data_model/src/parameter/parliament_ballot.rs::fn check_range(
-- Rust: crates/iroha_data_model/src/parameter/parliament_ballot.rs::pub fn reserved_ballot_slots_v1(
-- Rust: crates/iroha_data_model/src/parameter/parliament_ballot.rs::pub fn reserved_ballot_wire_bytes_v1(
-- Rust: crates/iroha_data_model/src/parameter/parliament_ballot.rs::pub fn parliament_ballot_capacity_v1(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate/checked.rs::impl Identities for Installed {
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/governance_certificate/checked.rs::impl Identities for Checked {

namespace ParliamentUpgrade.CertificateHeaderRust

inductive Purpose
  | candidate (version profile : Nat)
  | qualified (digest : Nat)
  | bootstrap (authorization plan : Nat)

def profileV1 : Nat := 100988685125528030482068368266942466051071181610013331329515948164155626041792216611511392193722575064841070353995333552080095148833394556407071013460520
def bootstrapAuthority : Nat := 48484838253797758925936469683099511408714103860455800321581461656244315160096
def bootstrap2536Authority : Nat := 113381929192663466130812654693083892701330490414193247906074050634774113135158
def committed2536Authority : Nat := 11316811022742049540376392198527910888771994212196218003207342876777081702464
def committed2536Plan : Nat := 34067429695378073219971945419149970515593800988914106528264848901099689792091

def purposeValid : Purpose → Bool
  | .candidate version profile => decide (version = 1 ∧ profile = profileV1)
  | .qualified _ => false
  | .bootstrap auth plan => decide (
      ((auth = bootstrapAuthority ∨ auth = bootstrap2536Authority) ∧ plan ≠ 0) ∨
      (auth = committed2536Authority ∧ plan = committed2536Plan))

/-- The historical authorization accepts only the plan in the committed receipt. -/
theorem committed2536_exact (plan : Nat) :
    purposeValid (.bootstrap committed2536Authority plan) = true ↔ plan = committed2536Plan := by
  have a : committed2536Authority ≠ bootstrapAuthority := by decide
  have b : committed2536Authority ≠ bootstrap2536Authority := by decide
  simp [purposeValid, a, b]

inductive ExpectedHead
  | absent (subject : Nat)
  | present (subject version root : Nat)

def ExpectedHead.valid : ExpectedHead → Bool
  | .absent subject => decide (subject ≠ 0)
  | .present subject version root => decide (subject ≠ 0 ∧ version ≠ 0 ∧ root ≠ 0)

structure RequiredBody where
  role : Fin 10
  anonymous : Bool
  target : UInt16
  alternates : UInt16

def bindingRole (r : Fin 10) := decide (8 ≤ r.val)

def RequiredBody.valid (r : RequiredBody) :=
  let minimum := if bindingRole r.role then 3 else 1
  decide (r.anonymous = bindingRole r.role ∧ minimum ≤ r.target.toNat ∧
    r.target.toNat ≤ 1000 ∧ r.alternates.toNat ≤ 1000)

structure Sortition where
  delay : Nat
  crossBodyCap : Nat
  maxSortitionRetries : UInt32
  redraws : Nat
  /-- The pair (scale, mantissa) of the canonical nonnegative Rust Quantity. -/
  bondScale : Nat
  bond : Nat
  cadence : Nat
  maxGovernanceRetries : UInt32

def Sortition.valid (s : Sortition) := decide (
  1 ≤ s.delay ∧ s.delay ≤ 65536 ∧
  1 ≤ s.crossBodyCap ∧ s.crossBodyCap ≤ 10 ∧
  s.maxSortitionRetries.toNat ≤ 16 ∧ s.redraws ≤ 16 ∧
  s.bondScale = 0 ∧ 0 < s.bond ∧ s.bond < 2^128 ∧
  3 ≤ s.cadence ∧ s.cadence ≤ 65536 ∧
  s.maxGovernanceRetries.toNat = 16)

structure Lifecycle where
  /-- Qualification, invitation, orientation, evidence, questions, responses, deliberation, public finding. -/
  windows : Vector Nat 8
  enactmentDelay : Nat

def Lifecycle.valid (c : Lifecycle) :=
  c.windows.toList.all (fun ms => decide (1 ≤ ms ∧ ms ≤ 604800000)) &&
  decide (¬ c.enactmentDelay > 604800000)

structure BindingPolicy where
  profile : Nat
  notice : Nat
  casting : Nat
  stamp : Nat
  maxAttempts : Nat
  work : Nat
  bytes : Nat
  slots : Nat
  reservedBytes : Nat
  cadence : Nat

/-- Budget bounds ensure the native quotient fits u32. The wide multiplication in
the native capacity rule takes two u64 inputs into a u128 result. -/
def BindingPolicy.valid (b : BindingPolicy) :=
  let inputSize := 425984
  let wireSize := 263168
  let slots := min b.work (b.bytes / inputSize)
  let perBlock := min (min (min b.work (b.bytes / inputSize)) b.slots) (b.reservedBytes / wireSize)
  let opportunities := b.casting / b.cadence - 1
  decide (b.profile = profileV1 ∧ b.notice ≤ 604800000 ∧
    60000 ≤ b.casting ∧ b.casting ≤ 604800000 ∧
    28 ≤ b.stamp ∧ b.stamp ≤ 32 ∧
    1 ≤ b.maxAttempts ∧ b.maxAttempts ≤ 16 ∧
    1 ≤ b.work ∧ b.work ≤ 8 ∧
    425984 ≤ b.bytes ∧ b.bytes ≤ 3407872 ∧
    b.slots = slots ∧ b.reservedBytes = slots * wireSize ∧ 0 < b.cadence ∧
    0 < b.casting / b.cadence ∧ 0 < perBlock ∧ ¬ opportunities * perBlock < 1000 * b.maxAttempts)

structure Policy where
  version : Nat
  required : List RequiredBody
  sortition : Sortition
  lifecycle : Lifecycle
  binding : Option BindingPolicy

def Policy.roles (p : Policy) := p.required.map (fun r => r.role.val)

def Policy.valid (p : Policy) : Bool :=
  decide (p.version = 1) && !p.required.isEmpty &&
  CertificateRust.windowsAll (fun lhs rhs => decide (¬ lhs ≥ rhs)) p.roles &&
  p.required.all RequiredBody.valid &&
  (if p.required.any (fun r => bindingRole r.role) then
    p.roles.contains 8 && p.roles.contains 9 && p.binding.any BindingPolicy.valid
   else p.binding.isNone) && p.sortition.valid && p.lifecycle.valid

structure Header where
  purpose : Purpose
  content : Nat
  attempt : Nat
  sequence : UInt32
  effect : Nat
  expectedHead : ExpectedHead
  risk : Fin 4
  policy : Policy

def Header.targets (h : Header) : List (Fin 10 × UInt16) := h.policy.required.map fun r => (r.role, r.target)
def Header.maxSortitionRetries (h : Header) : UInt32 := h.policy.sortition.maxSortitionRetries
def Header.requiredRoles (h : Header) : List Nat := h.policy.roles
def Header.delay (h : Header) : Nat := h.policy.lifecycle.enactmentDelay

structure Calls where
  body : CertificateRust.BodyCalls
  /-- The installed or original checked domain-separated identity on (content, sequence). -/
  attemptId : Nat → UInt32 → Option Nat

abbrev Rows := List (CertificateRust.SealInput × CertificateRust.Payload)

def contextValid (calls : Calls) (h : Header) (raw : Rows) : Bool :=
  decide (h.content ≠ 0 ∧ h.attempt ≠ 0 ∧ ¬ h.effect = 0) &&
  (calls.attemptId h.content h.sequence).any (fun canonical => decide (¬ h.attempt ≠ canonical)) &&
  decide (¬ h.sequence.toNat > h.policy.sortition.maxGovernanceRetries.toNat) &&
  !raw.isEmpty && h.expectedHead.valid

def preamble (calls : Calls) (h : Header) (raw : Rows) : Bool :=
  purposeValid h.purpose && h.policy.valid && contextValid calls h raw

/-- Freeze the ballot policy from this exact attempt snapshot. The V1 constants in the
constructor and its validator match. The required-body search supplies the seat target. -/
def Header.ballotPolicy (h : Header) (risk : Fin 4) (role : Fin 10) : Option BindingRust.BallotPolicy := do
  guard (bindingRole role)
  let binding ← h.policy.binding
  guard h.policy.valid
  let target := (h.policy.required.find? (fun r => r.role == role)).map (fun r => r.target.toNat)
  return ⟨true, role, risk, binding.profile, (fun id => decide (id = profileV1)), binding.casting, target⟩

def bodyCalls (calls : Calls) (h : Header) : CertificateRust.BodyCalls :=
  { calls.body with policy := h.ballotPolicy }

def validate (calls : Calls) (h : Header) (raw : Rows) :=
  CertificateRust.validateCertificate (bodyCalls calls h) h.content h.attempt h.risk
    (preamble calls h raw) h.requiredRoles raw h.delay

end ParliamentUpgrade.CertificateHeaderRust
