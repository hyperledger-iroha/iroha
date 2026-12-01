import Iroha.Isi.Soracloud.ServiceEvents

/-!
# FHE policies and jobs

The first release has no FHE support: registration and rotation always stop at
`FheExecutionPolicyV1::require_production_support`, a job always stops at
`SoraStateEncryptionV1::FheCiphertext.require_production_support`. Their later guards and writes are
unreachable. Revocation is executable but has nothing to revoke in a reachable state.
-/

namespace Iroha.Isi.Soracloud.Fhe

/-- Arguments read before the closing check. -/
structure Args where
  service : Nat
  policy : Nat
  /-- The material (and the expected active reference) name the same service and policy. -/
  identityOk : Bool
  /-- `SoracloudFhePolicyReferenceV1::validate`. -/
  referenceOk : Bool
  signed : AccountId → Bool

namespace Register
def exec (a : AccountId) (x : Args) : Prog State Unit := do
  require x.identityOk .malformed
  requirePerm a (governFhe x.service x.policy)
  require (x.signed a) .verification
  fail .closed

/-- The first failing check. -/
def reason (a : AccountId) (x : Args) (w : W) : Err :=
  if x.identityOk = false then .malformed
  else if w.authz.holds a (governFhe x.service x.policy) = false then .unauthorized
  else if x.signed a = false then .verification else .closed

theorem refused (a x) (w : W) : (exec a x).run w = .error (reason a x w) := by
  unfold exec reason
  cases h1 : x.identityOk <;> cases h2 : w.authz.holds a (governFhe x.service x.policy) <;>
    cases h3 : x.signed a <;> simp_all
theorem within (a x) : (exec a x).Within Effects.none := by unfold exec; effects
end Register

namespace Rotate
def exec (a : AccountId) (x : Args) : Prog State Unit := do
  require x.referenceOk .malformed
  require x.identityOk .malformed
  requirePerm a (governFhe x.service x.policy)
  require (x.signed a) .verification
  fail .closed

def reason (a : AccountId) (x : Args) (w : W) : Err :=
  if x.referenceOk = false then .malformed
  else if x.identityOk = false then .malformed
  else if w.authz.holds a (governFhe x.service x.policy) = false then .unauthorized
  else if x.signed a = false then .verification else .closed

theorem refused (a x) (w : W) : (exec a x).run w = .error (reason a x w) := by
  unfold exec reason
  cases h0 : x.referenceOk <;> cases h1 : x.identityOk <;>
    cases h2 : w.authz.holds a (governFhe x.service x.policy) <;>
    cases h3 : x.signed a <;> simp_all
theorem within (a x) : (exec a x).Within Effects.none := by unfold exec; effects
end Rotate

namespace Run
def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.signed a) .verification
  require (Encryption.supported .fhe) .closed
  fail .closed

def reason (a : AccountId) (x : Args) (w : W) : Err :=
  if w.authz.holds a manage = false then .unauthorized
  else if x.signed a = false then .verification else .closed

theorem refused (a x) (w : W) : (exec a x).run w = .error (reason a x w) := by
  unfold exec reason
  cases h2 : w.authz.holds a manage <;> cases h3 : x.signed a <;>
    simp_all [Encryption.supported]
theorem within (a x) : (exec a x).Within Effects.none := by unfold exec; effects
end Run

namespace Revoke

structure Args where
  service : Nat
  policy : Nat
  version : Nat
  digest : Nat
  referenceOk : Bool
  signed : AccountId → Bool

/-- `resolve_active_soracloud_fhe_material`. -/
def resolve (d : Deployment) (x : Args) : Option FhePolicy :=
  (d.fhe.find? (·.name == x.policy)).filter fun p =>
    p.valid && p.active == some x.version &&
      p.versions.any (fun v => v.version == x.version && v.lifecycle == 0 && v.digest == x.digest)

def revoke (p : FhePolicy) (x : Args) (tx : Nat) : FhePolicy :=
  { p with
    active := none
    versions := p.versions.map fun v =>
      if v.version = x.version then { v with lifecycle := 2, deactivatedBy := some tx } else v }

def row (d : Deployment) (p : FhePolicy) : Deployment :=
  { d with fhe := p :: d.fhe.filter (·.name != p.name) }

def after (s : State) (d : Deployment) (n : Nat) : State :=
  s.commitService d (d.event .fheRevoke n s.env.height)

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  require x.referenceOk .malformed
  requirePerm a (governFhe x.service x.policy)
  require (x.signed a) .verification
  let w ← view
  let tx ← expect w.fam.env.txHash .policy
  let n ← expect w.fam.next .policy
  let d ← expect (w.fam.deployment x.service) .notFound
  let b ← expect (w.fam.activeBundle d) .notFound
  let p ← expect (resolve d x) .policy
  require (revoke p x tx).valid .malformed
  require ((row d (revoke p x tx)).matches b) .malformed
  require ((row d (revoke p x tx)).event .fheRevoke n w.fam.env.height).valid .malformed
  setFam (after w.fam (row d (revoke p x tx)) n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  x.referenceOk = true ∧ w.authz.holds a (governFhe x.service x.policy) = true ∧
  x.signed a = true ∧ ∃ tx, w.fam.env.txHash = some tx ∧ ∃ n, w.fam.next = some n ∧
  ∃ d, w.fam.deployment x.service = some d ∧ ∃ b, w.fam.activeBundle d = some b ∧
  ∃ p, resolve d x = some p ∧ (revoke p x tx).valid = true ∧
  (row d (revoke p x tx)).matches b = true ∧
  ((row d (revoke p x tx)).event .fheRevoke n w.fam.env.height).valid = true ∧
  w' = { w with fam := after w.fam (row d (revoke p x tx)) n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a (governFhe x.service x.policy) = true ∧ x.signed a = true :=
  ⟨((ok ..).1 h).2.1, ((ok ..).1 h).2.2.1⟩

/-- Revocation deactivates the exact signed active version and leaves no active version. -/
theorem deactivates {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ d p, w.fam.deployment x.service = some d ∧ resolve d x = some p ∧ p.active = some x.version ∧
      w'.fam.seq = w.fam.seq + 1 ∧
      ∃ d', w'.fam.deployment d.service = some d' ∧
        ∃ p', d'.fhe.find? (·.name == x.policy) = some p' ∧ p'.active = none := by
  obtain ⟨_, _, _, tx, _, n, hn, d, hd, b, _, p, hp, _, _, _, rfl⟩ := (ok ..).1 h
  have hp' := hp
  unfold resolve at hp'
  rw [Option.filter_eq_some_iff] at hp'
  simp only [Bool.and_eq_true, beq_iff_eq] at hp'
  have hname : p.name = x.policy := by simpa using List.find?_some hp'.1
  refine ⟨d, p, hd, hp, hp'.2.1.2, (State.next_eq hn).2, row d (revoke p x tx), ?_,
    revoke p x tx, ?_, rfl⟩
  · exact (deployment_commit _ _ _ _).trans (if_pos rfl)
  · exact List.find?_cons_of_pos (by simpa [revoke] using hname)

/-- A revoked policy has no active version, so it cannot be revoked again. -/
theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e1 : y.service = x.service) (e2 : y.policy = x.policy) :
    (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨d, p, hd, _, _, _, d', hd', p', hp', hact⟩ := deactivates h
  obtain ⟨d₂, p₂, hd₂, hr₂, ha₂, _⟩ := deactivates h2
  have hk : d.service = x.service := by
    simpa using List.find?_some (show w.fam.svc.deployments.find? _ = some d from hd)
  rw [e1, ← hk, hd'] at hd₂
  cases hd₂
  have hf := (Option.filter_eq_some_iff.1 hr₂).1
  rw [e2, hp'] at hf
  cases hf
  rw [hact] at ha₂
  cases ha₂

/-- No policy row, nothing to revoke. -/
theorem refused_when_empty {a x} {w w' : W}
    (he : ∀ d, w.fam.deployment x.service = some d → d.fhe = []) :
    (exec a x).run w ≠ .ok ((), w') := by
  intro h
  obtain ⟨d, p, hd, hr, _⟩ := deactivates h
  simp [resolve, he d hd] at hr
end Revoke

isi "soracloud::RegisterSoracloudFhePolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RegisterSoracloudFhePolicy {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_soracloud_fhe_governance_permission(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_fhe_policy_register_provenance(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl FheExecutionPolicyV1 {"]
  model := Register.exec
  refusal := [Register.refused]
  effects := [Register.within]

isi "soracloud::RotateSoracloudFhePolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RotateSoracloudFhePolicy {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_soracloud_fhe_governance_permission(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_fhe_policy_rotate_provenance(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl FheExecutionPolicyV1 {"]
  model := Rotate.exec
  refusal := [Rotate.refused]
  effects := [Rotate.within]

isi "soracloud::RunSoracloudFheJob" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RunSoracloudFheJob {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_fhe_job_run_provenance(",
    "crates/iroha_data_model/src/soracloud/schema.rs::impl SoraStateEncryptionV1 {"]
  model := Run.exec
  refusal := [Run.refused]
  effects := [Run.within]

isi "soracloud::RevokeSoracloudFhePolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RevokeSoracloudFhePolicy {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn resolve_active_soracloud_fhe_material(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_soracloud_fhe_governance_permission(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn current_signed_transaction_hash(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_fhe_policy_revoke_provenance(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl SoracloudFhePolicyRecordV1 {"]
  model := Revoke.exec
  characterization := [Revoke.ok]
  effects := [Revoke.within]
  authority := [Revoke.authority]
  invariant := [Revoke.deactivates, Revoke.no_replay]
  property := [Revoke.refused_when_empty]

end Iroha.Isi.Soracloud.Fhe
