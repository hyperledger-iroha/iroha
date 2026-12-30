import Iroha.Isi.Privacy.Protocol

/-! The direct `Execute` body rejects every request. The signed-attachment route first checks
the original transaction binding and then reaches the closed X.509 consensus-security gate.
Neither production path reaches the component verifier or its nullifier write. -/
namespace Iroha.Isi.Privacy.X509Submission

structure State where
  callback : Bool
  source : Option Nat
  call : Option Nat
  network : Nat
  height : Nat
  protocols : Protocol → Option ProtocolPolicy

structure Binding where
  source : Nat
  call : Nat
  network : Nat
  wallet : AccountId
  reference : Nat
  proofLen : Nat
  proofHash : Nat

/-- These are the two production entry paths for the same wire instruction. -/
inductive Route where
  | direct
  | attached (binding : Binding) (reference : Nat) (proof : List UInt8)

def original (s : State) (a : AccountId) (b : Binding) (ref : Nat) (proof : List UInt8)
    (hash : List UInt8 → Nat) : Bool :=
  !s.callback && s.source == some b.source && s.call == some b.call && s.network == b.network &&
    a == b.wallet && ref == b.reference && proof.length == b.proofLen && hash proof == b.proofHash

def exec (hash : List UInt8 → Nat) (a : AccountId) (route : Route) : Prog State Unit := do
  match route with
  | .direct => fail .policy
  | .attached b ref proof =>
    let w ← view
    require (original w.fam a b ref proof hash) .policy
    require (admitted (fun _ => true) w.fam.protocols .x509 w.fam.height) .closed

def reason (hash : List UInt8 → Nat) (a : AccountId) (s : State) : Route → Err
  | .direct => .policy
  | .attached b ref proof => if original s a b ref proof hash then .closed else .policy

theorem refusal (hash : List UInt8 → Nat) (a : AccountId) (route : Route) (w : World State) :
    (exec hash a route).run w = .error (reason hash a w.fam route) := by
  cases route with
  | direct => rfl
  | attached b ref proof =>
    cases h : original w.fam a b ref proof hash <;> simp [exec, reason, admitted, h]

theorem within (hash : List UInt8 → Nat) (a : AccountId) (route : Route) :
    (exec hash a route).Within Effects.none := by
  cases route <;> unfold exec <;> effects

isi "iroha.privacy.submit_zk_x509_certificate.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy/x509_submission.rs::impl Execute for SubmitPrivacyZkX509CertificateV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy/x509_submission.rs::pub fn execute_x509_submission(",
    "crates/iroha_core/src/executor/attachment_custody/x509.rs::pub(crate) fn require_original_execution(",
    "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1(",
    "crates/iroha_core_privacy/src/privacy_profiles.rs::fn compiled_zk_x509_profile_v1(",
    "crates/iroha_core_privacy/src/privacy_engines/zk_x509/profile.rs::pub(crate) fn require_consensus_security_v1("]
  model := exec
  refusal := [refusal]
  effects := [within]

end Iroha.Isi.Privacy.X509Submission
