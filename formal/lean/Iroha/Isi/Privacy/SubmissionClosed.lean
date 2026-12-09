import Iroha.Isi.Privacy.Submission

/-! Closed proof roles in the generic wire. If a different protocol was declared in the
envelope header, the typed statement cannot pass role resolution. Earlier encoding, signed
source, budget and policy errors keep their precedence. -/
namespace Iroha.Isi.Privacy.SubmissionClosed
open Submission

inductive Role | ace | amsBatch | amsProvision | vega | x509

def Role.protocol : Role → Protocol
  | .ace => .ace | .amsBatch | .amsProvision => .ams | .vega => .vega | .x509 => .x509

theorem stops (r : Role) (c : Crypto α) (a : AccountId) (e : Envelope α) (s : State) :
    ¬ (∀ g ∈ preflight r.protocol c a e s, g.1 = true) := by
  intro h
  have hm := h (r.protocol == e.protocol && e.proofProtocol == e.protocol, .malformed) (by simp [preflight])
  simp only [Bool.and_eq_true, beq_iff_eq] at hm
  have eq := hm.1
  have ha := h (admitted (fun p => (c.profile p).isSome) s.policies e.protocol s.ctx.height, .closed)
    (by simp [preflight])
  rw [← eq] at ha
  cases r <;> simp [Role.protocol,admitted] at ha

def run (r : Role) (c : Crypto α) (a : AccountId) (e : Envelope α) : Prog State Unit := do
  let w ← view
  checkAll (preflight r.protocol c a e w.fam)
  fail .closed

theorem refusal (r : Role) (c : Crypto α) (a : AccountId) (e : Envelope α) (w : World State) :
    (run r c a e).run w = .error (firstError .closed (preflight r.protocol c a e w.fam)) := by
  simp only [run, run_bind, run_view]
  simpa only [run_bind] using checks_then_fail (preflight r.protocol c a e w.fam) .closed w

theorem within (r : Role) (c : Crypto α) (a : AccountId) (e : Envelope α) :
    (run r c a e).Within Effects.none := by
  unfold run
  effects [checkAll_within]

def ace (c : Crypto α) (a : AccountId) (e : Envelope α) : Prog State Unit := run .ace c a e
theorem ace_refusal (c : Crypto α) (a : AccountId) (e : Envelope α) (w : World State) :
    (ace c a e).run w = .error (firstError .closed (preflight (Role.ace.protocol) c a e w.fam)) :=
  refusal .ace c a e w
theorem ace_within (c : Crypto α) (a : AccountId) (e : Envelope α) : (ace c a e).Within Effects.none :=
  within .ace c a e

isi "iroha.privacy.submit_proof.v1" / "ZkAceAuthorization" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn prepare_original(", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(", "crates/iroha_core/src/state.rs::pub(crate) fn consume_privacy_transaction_intent_v1("]
  model := ace
  refusal := [ace_refusal]
  effects := [ace_within]

def amsBatch (c : Crypto α) (a : AccountId) (e : Envelope α) : Prog State Unit := run .amsBatch c a e
theorem amsBatch_refusal (c : Crypto α) (a : AccountId) (e : Envelope α) (w : World State) :
    (amsBatch c a e).run w = .error (firstError .closed (preflight (Role.amsBatch.protocol) c a e w.fam)) :=
  refusal .amsBatch c a e w
theorem amsBatch_within (c : Crypto α) (a : AccountId) (e : Envelope α) : (amsBatch c a e).Within Effects.none :=
  within .amsBatch c a e

isi "iroha.privacy.submit_proof.v1" / "ZkAmsBatchAdmission" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn prepare_original(", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(", "crates/iroha_core/src/state.rs::pub(crate) fn consume_privacy_transaction_intent_v1("]
  model := amsBatch
  refusal := [amsBatch_refusal]
  effects := [amsBatch_within]

def amsProvision (c : Crypto α) (a : AccountId) (e : Envelope α) : Prog State Unit := run .amsProvision c a e
theorem amsProvision_refusal (c : Crypto α) (a : AccountId) (e : Envelope α) (w : World State) :
    (amsProvision c a e).run w = .error (firstError .closed (preflight (Role.amsProvision.protocol) c a e w.fam)) :=
  refusal .amsProvision c a e w
theorem amsProvision_within (c : Crypto α) (a : AccountId) (e : Envelope α) : (amsProvision c a e).Within Effects.none :=
  within .amsProvision c a e

isi "iroha.privacy.submit_proof.v1" / "ZkAmsProvisionAccount" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn prepare_original(", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(", "crates/iroha_core/src/state.rs::pub(crate) fn consume_privacy_transaction_intent_v1("]
  model := amsProvision
  refusal := [amsProvision_refusal]
  effects := [amsProvision_within]

def vega (c : Crypto α) (a : AccountId) (e : Envelope α) : Prog State Unit := run .vega c a e
theorem vega_refusal (c : Crypto α) (a : AccountId) (e : Envelope α) (w : World State) :
    (vega c a e).run w = .error (firstError .closed (preflight (Role.vega.protocol) c a e w.fam)) :=
  refusal .vega c a e w
theorem vega_within (c : Crypto α) (a : AccountId) (e : Envelope α) : (vega c a e).Within Effects.none :=
  within .vega c a e

isi "iroha.privacy.submit_proof.v1" / "VegaCredentialPresentation" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn prepare_original(", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(", "crates/iroha_core/src/state.rs::pub(crate) fn consume_privacy_transaction_intent_v1("]
  model := vega
  refusal := [vega_refusal]
  effects := [vega_within]

def x509 (c : Crypto α) (a : AccountId) (e : Envelope α) : Prog State Unit := run .x509 c a e
theorem x509_refusal (c : Crypto α) (a : AccountId) (e : Envelope α) (w : World State) :
    (x509 c a e).run w = .error (firstError .closed (preflight (Role.x509.protocol) c a e w.fam)) :=
  refusal .x509 c a e w
theorem x509_within (c : Crypto α) (a : AccountId) (e : Envelope α) : (x509 c a e).Within Effects.none :=
  within .x509 c a e

isi "iroha.privacy.submit_proof.v1" / "ZkX509CertificatePresentation" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1", "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn prepare_original(", "crates/iroha_core_privacy/src/privacy_state/protocol_policy.rs::pub fn resolve_admitted_privacy_protocol_v1", "crates/iroha_core_privacy/src/privacy_profiles.rs::pub fn compiled_privacy_profile_v1(", "crates/iroha_core/src/state.rs::pub(crate) fn consume_privacy_transaction_intent_v1("]
  model := x509
  refusal := [x509_refusal]
  effects := [x509_within]

end Iroha.Isi.Privacy.SubmissionClosed
