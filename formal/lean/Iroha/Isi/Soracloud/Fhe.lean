import Iroha.Isi.Soracloud.StateMutation

/-!
# FHE policies and jobs

Production registration, rotation and evaluation stop at qualification. Taira admits
only the exact public fixture. Cryptographic checks are abstract verifier results.
The model tracks versions, governance provenance, input commitments, bounds, storage
limits and audit writes in the serving chain's State.
-/

namespace Iroha.Isi.Soracloud.Fhe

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

/-- Only the public exact fixture is available on Taira. The remaining material and
registered parameter checks are separate from the network qualification guard. -/
def permitted (s : ServiceTables) (m : FheMaterial) : Bool :=
  m.exactLift && m.publicKey == s.fixtureKey && m.fixtureRelin && m.refreshOk &&
  m.validated && m.registeredBfv && decide (0 < m.maxCiphertextBytes)

namespace Change

/-- A signed policy change. The reference supplies service and policy identifiers.
Only rotation reads the expected prior version and material digest. -/
structure Args where
  ref : Revoke.Args
  identityOk : Bool
  version : Nat
  digest : Nat
  material : FheMaterial

def versionOk (rotate : Bool) (x : Args) : Bool :=
  if rotate then addMax maxU32 x.ref.version 1 == some x.version else x.version == 1

def fresh (x : Args) (tx : Nat) : FheVersion :=
  ⟨x.version, x.digest, x.material, tx, 0, none⟩

/-- Registration needs an absent name. Rotation authenticates the exact active predecessor,
marks it superseded by this transaction and retains every earlier version. -/
def next (rotate : Bool) (x : Args) (d : Deployment) (tx : Nat) : Option FhePolicy := do
  if rotate then
    let p ← Revoke.resolve d x.ref
    let history := p.versions.map fun v =>
      if v.version = x.ref.version then { v with lifecycle := 1, deactivatedBy := some tx } else v
    return ⟨x.ref.policy, some x.version, history ++ [fresh x tx]⟩
  else
    if d.fhe.any (·.name == x.ref.policy) then none
    else some ⟨x.ref.policy, some x.version, [fresh x tx]⟩

def event (s : State) (d : Deployment) (rotate : Bool) (n : Nat) : ServiceEvent :=
  d.event (if rotate then .fheRotate else .fheRegister) n s.env.height

def exec (rotate : Bool) (a : AccountId) (x : Args) : Prog State Unit := do
  require (!rotate || x.ref.referenceOk) .malformed
  require x.identityOk .malformed
  requirePerm a (governFhe x.ref.service x.ref.policy)
  require (x.ref.signed a) .verification
  let w ← view
  require w.fam.svc.taira .closed
  require (permitted w.fam.svc x.material) .policy
  require (versionOk rotate x) .policy
  let tx ← expect w.fam.env.txHash .policy
  let n ← expect w.fam.next .policy
  let d ← expect (w.fam.deployment x.ref.service) .notFound
  let b ← expect (w.fam.activeBundle d) .notFound
  let p ← expect (next rotate x d tx) .policy
  require p.valid .malformed
  require ((Revoke.row d p).matches b) .malformed
  require (event w.fam d rotate n).valid .malformed
  setFam (w.fam.commitService (Revoke.row d p) (event w.fam d rotate n))

def Step (rotate : Bool) (a : AccountId) (x : Args) (w w' : W) : Prop :=
  (rotate = false ∨ x.ref.referenceOk = true) ∧ x.identityOk = true ∧
  w.authz.holds a (governFhe x.ref.service x.ref.policy) = true ∧ x.ref.signed a = true ∧
  w.fam.svc.taira = true ∧ permitted w.fam.svc x.material = true ∧ versionOk rotate x = true ∧
  ∃ tx, w.fam.env.txHash = some tx ∧ ∃ n, w.fam.next = some n ∧
  ∃ d, w.fam.deployment x.ref.service = some d ∧ ∃ b, w.fam.activeBundle d = some b ∧
  ∃ p, next rotate x d tx = some p ∧ p.valid = true ∧ (Revoke.row d p).matches b = true ∧
  (event w.fam d rotate n).valid = true ∧
  w' = { w with fam := w.fam.commitService (Revoke.row d p) (event w.fam d rotate n) }

theorem ok (rotate a x) (w w' : W) :
    (exec rotate a x).run w = .ok ((), w') ↔ Step rotate a x w w' := by
  isi_ok [exec, Step]

theorem within (rotate a x) : (exec rotate a x).Within Effects.tables := by unfold exec; effects

def reason (rotate : Bool) (a : AccountId) (x : Args) (w : W) : Err :=
  if (!rotate || x.ref.referenceOk) = false then .malformed
  else if x.identityOk = false then .malformed
  else if w.authz.holds a (governFhe x.ref.service x.ref.policy) = false then .unauthorized
  else if x.ref.signed a = false then .verification else .closed

/-- Preserve the first failing guard on every production chain. -/
theorem refused (rotate a x) (w : W) (hp : w.fam.svc.taira = false) :
    (exec rotate a x).run w = .error (reason rotate a x w) := by
  unfold exec reason
  cases h0 : (!rotate || x.ref.referenceOk) <;> cases h1 : x.identityOk <;>
    cases h2 : w.authz.holds a (governFhe x.ref.service x.ref.policy) <;>
    cases h3 : x.ref.signed a <;> simp_all

theorem installed {rotate a x} {w w' : W} (h : (exec rotate a x).run w = .ok ((), w')) :
    w.fam.svc.taira = true ∧ w'.fam.seq = w.fam.seq + 1 ∧
    ∃ tx, w.fam.env.txHash = some tx ∧ ∃ d, w'.fam.deployment x.ref.service = some d ∧
    ∃ p, d.fhe.find? (·.name == x.ref.policy) = some p ∧ p.active = some x.version ∧
      fresh x tx ∈ p.versions := by
  obtain ⟨_, _, _, _, ht, _, _, tx, hx, n, hn, d, hd, _, _, p, hp, _, _, _, rfl⟩ := (ok ..).1 h
  have hs : d.service = x.ref.service := by
    simpa using List.find?_some (show w.fam.svc.deployments.find? _ = some d from hd)
  refine ⟨ht, (State.next_eq hn).2, tx, hx, Revoke.row d p, ?_, p, ?_⟩
  · exact (deployment_commit _ _ _ _).trans (if_pos hs)
  · cases rotate with
    | false =>
      simp only [next, Bool.false_eq_true, ↓reduceIte] at hp
      split at hp
      · cases hp
      · cases hp; simp [Revoke.row]
    | true =>
      simp only [next, ↓reduceIte, Option.bind_eq_bind, Option.bind_eq_some_iff,
        Option.pure_def, Option.some.injEq] at hp
      obtain ⟨_, _, rfl⟩ := hp
      simp [Revoke.row]

end Change

namespace Register
def exec (a : AccountId) (x : Change.Args) : Prog State Unit := Change.exec false a x

theorem ok (a x) (w w' : W) :
    (exec a x).run w = .ok ((), w') ↔ Change.Step false a x w w' := Change.ok ..
theorem within (a x) : (exec a x).Within Effects.tables := Change.within ..
theorem refused (a x) (w : W) (hp : w.fam.svc.taira = false) :
    (exec a x).run w = .error (Change.reason false a x w) := Change.refused _ _ _ _ hp
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a (governFhe x.ref.service x.ref.policy) = true ∧ x.ref.signed a = true :=
  ⟨((ok ..).1 h).2.2.1, ((ok ..).1 h).2.2.2.1⟩

theorem first {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    x.version = 1 ∧ ∃ d, w.fam.deployment x.ref.service = some d ∧
      d.fhe.any (·.name == x.ref.policy) = false := by
  obtain ⟨_, _, _, _, _, _, he, _, _, _, _, d, hd, _, _, _, hp, _⟩ := (ok ..).1 h
  refine ⟨by simpa [Change.versionOk] using he, d, hd, ?_⟩
  cases hb : d.fhe.any (·.name == x.ref.policy)
  · rfl
  · simp [Change.next, hb] at hp
end Register

namespace Rotate
def exec (a : AccountId) (x : Change.Args) : Prog State Unit := Change.exec true a x

theorem ok (a x) (w w' : W) :
    (exec a x).run w = .ok ((), w') ↔ Change.Step true a x w w' := Change.ok ..
theorem within (a x) : (exec a x).Within Effects.tables := Change.within ..
theorem refused (a x) (w : W) (hp : w.fam.svc.taira = false) :
    (exec a x).run w = .error (Change.reason true a x w) := Change.refused _ _ _ _ hp
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a (governFhe x.ref.service x.ref.policy) = true ∧ x.ref.signed a = true :=
  ⟨((ok ..).1 h).2.2.1, ((ok ..).1 h).2.2.2.1⟩

/-- An authenticated predecessor and checked u32 successor are mandatory. -/
theorem successor {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    x.ref.version + 1 ≤ maxU32 ∧ x.version = x.ref.version + 1 ∧
    ∃ d p, w.fam.deployment x.ref.service = some d ∧ Revoke.resolve d x.ref = some p := by
  obtain ⟨_, _, _, _, _, _, he, _, _, _, _, d, hd, _, _, _, hp, _⟩ := (ok ..).1 h
  have hv := addMax_eq_some.1 (show addMax maxU32 x.ref.version 1 = some x.version from
    by simpa [Change.versionOk] using he)
  simp only [Change.next, ↓reduceIte, Option.bind_eq_bind, Option.bind_eq_some_iff] at hp
  obtain ⟨p, hres, _⟩ := hp
  exact ⟨hv.1, hv.2, d, p, hd, hres⟩
end Rotate

namespace Run

structure Input where
  key : Nat
  size : Nat
  commitment : Nat

structure Output where
  bytes : Nat
  commitment : Nat
  bound : Nat

/-- The cryptographic operations are abstract as in the other ISIs. The supplied predicates
model verifier results on the authenticated material and loaded ciphertexts, never authorizations. -/
structure Args where
  ref : Revoke.Args
  binding : Nat
  inputs : List Input
  key : Nat
  prefixOk : Nat → Bool
  /-- Signed operation, policy, parameters and depth, rotation and bootstrap limits. -/
  specOk : FheVersion → Bool
  /-- Key, refresh transcript, bootstrap key and public-key proof verification. -/
  keysOk : FheVersion → Bool
  /-- Full bootstrap release audit and execution proofs, when required, and deterministic
  evaluation with checked residual bounds. Failure yields no output. -/
  evaluate : FheVersion → List StateEntry → Option Output

/-- Resolve the entry under the signed service, binding and key. An unproved
ciphertext has no admitted bound and cannot be an input. -/
def load (s : State) (x : Args) (v : FheVersion) (i : Input) : Option StateEntry := do
  let e ← StateMutation.lookup s.svc.entries (x.ref.service, x.binding, i.key)
  let b ← e.fheBound
  if e.encryption == .fhe && e.bytes == i.size && e.commitment == i.commitment &&
      b.exact && b.publicKey == v.material.publicKey then some e else none

theorem admitted {s x v i e} (h : load s x v i = some e) :
    e.encryption = .fhe ∧ e.bytes = i.size ∧ e.commitment = i.commitment ∧
      ∃ b, e.fheBound = some b ∧ b.exact = true ∧ b.publicKey = v.material.publicKey := by
  simp only [load, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨_, _, b, hb, ht⟩ := h
  split at ht
  · rename_i hg; cases ht
    simp only [Bool.and_eq_true, beq_iff_eq] at hg
    exact ⟨hg.1.1.1.1, hg.1.1.1.2, hg.1.1.2, b, hb, hg.1.2, hg.2⟩
  · cases ht

def active (d : Deployment) (x : Args) : Option FheVersion := do
  let p ← Revoke.resolve d x.ref
  p.versions.find? (fun v =>
    v.version == x.ref.version && v.lifecycle == 0 && v.digest == x.ref.digest)

def verified (s : State) (x : Args) (v : FheVersion) : Option Output := do
  if x.inputs.isEmpty || !x.specOk v || !x.keysOk v then none
  else
    let inputs ← x.inputs.mapM (load s x v)
    x.evaluate v inputs

/-- Reuse the ordinary append-only, size and checked binding-total rules.
The governance link is the transaction that admitted this exact activated version. -/
def writeArgs (x : Args) (v : FheVersion) (o : Output) : StateMutation.Args :=
  { service := x.ref.service, binding := x.binding, key := x.key
    payload := some (o.bytes, o.commitment), declaredSize := some o.bytes
    encryption := .fhe, governance := v.admittedBy
    fheBound := some ⟨v.material.publicKey, true, o.bound⟩
    ciphertextOk := true, openingsOk := false, backendOk := false
    signed := x.ref.signed, fmtOk := true, prefixOk := x.prefixOk }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.ref.signed a) .verification
  let w ← view
  require w.fam.svc.taira .closed
  let d ← expect (w.fam.deployment x.ref.service) .notFound
  let bundle ← expect (w.fam.activeBundle d) .notFound
  require x.ref.referenceOk .malformed
  let v ← expect (active d x) .policy
  require (permitted w.fam.svc v.material) .policy
  let o ← expect (verified w.fam x v) .verification
  let n ← expect w.fam.next .policy
  let b ← expect (bundle.bindings.find? (·.name == x.binding)) .notFound
  require (b.encryption == .fhe) .policy
  require (x.prefixOk b.keyPrefix) .policy
  require (decide (o.bytes ≤ v.material.maxCiphertextBytes)) .policy
  let es ← expect (StateMutation.apply w.fam (writeArgs x v o) d b n) .policy
  require (d.event .fheRun n w.fam.env.height).valid .malformed
  setFam (StateMutation.after w.fam es (d.event .fheRun n w.fam.env.height))

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.ref.signed a = true ∧ w.fam.svc.taira = true ∧
  ∃ d, w.fam.deployment x.ref.service = some d ∧ ∃ bundle, w.fam.activeBundle d = some bundle ∧
  x.ref.referenceOk = true ∧ ∃ v, active d x = some v ∧ permitted w.fam.svc v.material = true ∧
  ∃ o, verified w.fam x v = some o ∧ ∃ n, w.fam.next = some n ∧
  ∃ b, bundle.bindings.find? (·.name == x.binding) = some b ∧ b.encryption = .fhe ∧
  x.prefixOk b.keyPrefix = true ∧ o.bytes ≤ v.material.maxCiphertextBytes ∧
  ∃ es, StateMutation.apply w.fam (writeArgs x v o) d b n = some es ∧
  (d.event .fheRun n w.fam.env.height).valid = true ∧
  w' = { w with fam := StateMutation.after w.fam es (d.event .fheRun n w.fam.env.height) }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.ref.signed a = true :=
  ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

def reason (a : AccountId) (x : Args) (w : W) : Err :=
  if w.authz.holds a manage = false then .unauthorized
  else if x.ref.signed a = false then .verification else .closed

theorem refused (a x) (w : W) (hp : w.fam.svc.taira = false) :
    (exec a x).run w = .error (reason a x w) := by
  unfold exec reason
  cases h2 : w.authz.holds a manage <;> cases h3 : x.ref.signed a <;> simp_all

/-- The signed version and digest select one active history row. The output is linked
to its admission transaction, and a job cannot alter policy history. -/
theorem bound {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.svc.taira = true ∧ w'.fam.svc.deployments = w.fam.svc.deployments ∧
    w'.fam.seq = w.fam.seq + 1 ∧ ∃ v : FheVersion, v.version = x.ref.version ∧
    v.digest = x.ref.digest ∧ v.lifecycle = 0 ∧ ∃ e ∈ w'.fam.svc.entries,
      e.linkage = v.admittedBy ∧ e.bytes ≤ v.material.maxCiphertextBytes ∧
      e.key = x.key ∧ e.encryption = .fhe := by
  obtain ⟨_, _, ht, d, _, _, _, _, v, hv, _, o, _, n, hn, b, _, _, _, hl, es, he, _, rfl⟩ :=
    (ok ..).1 h
  simp only [active, Option.bind_eq_bind, Option.bind_eq_some_iff] at hv
  obtain ⟨_, _, hf⟩ := hv
  have hk := List.find?_some hf
  simp only [Bool.and_eq_true, beq_iff_eq] at hk
  refine ⟨ht, rfl, (State.next_eq hn).2, v, hk.1.1, hk.2, hk.1.2, ?_⟩
  simp only [StateMutation.apply, writeArgs, Option.bind_eq_bind, Option.bind_eq_some_iff] at he
  obtain ⟨_, _, he⟩ := he
  split at he
  · cases he
    exact ⟨_, List.mem_cons_self, rfl, hl, rfl, rfl⟩
  · cases he

end Run

isi "soracloud::RegisterSoracloudFhePolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RegisterSoracloudFhePolicy {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_soracloud_fhe_governance_permission(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_fhe_policy_register_provenance(",
    "crates/iroha_data_model/src/soracloud.rs::pub fn require_fhe_material_support(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn registered_soracloud_bfv_parameters(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl FheExecutionPolicyV1 {"]
  model := Register.exec
  characterization := [Register.ok]
  effects := [Register.within]
  authority := [Register.authority]
  invariant := [Register.first]
  property := [Register.refused]

isi "soracloud::RotateSoracloudFhePolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RotateSoracloudFhePolicy {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_soracloud_fhe_governance_permission(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_fhe_policy_rotate_provenance(",
    "crates/iroha_data_model/src/soracloud.rs::pub fn require_fhe_material_support(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn registered_soracloud_bfv_parameters(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl FheExecutionPolicyV1 {"]
  model := Rotate.exec
  characterization := [Rotate.ok]
  effects := [Rotate.within]
  authority := [Rotate.authority]
  invariant := [Rotate.successor]
  property := [Rotate.refused]

isi "soracloud::RunSoracloudFheJob" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RunSoracloudFheJob {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_fhe_job_run_provenance(",
    "crates/iroha_data_model/src/soracloud.rs::pub fn require_fhe_material_support(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn registered_soracloud_bfv_parameters(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn load_soracloud_fhe_inputs(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn soracloud_fhe_full_bootstrap_release_audit_runtime_context<",
    "crates/iroha_data_model/src/soracloud/schema.rs::impl SoraStateEncryptionV1 {"]
  model := Run.exec
  characterization := [Run.ok]
  effects := [Run.within]
  authority := [Run.authority]
  invariant := [Run.bound]
  property := [Run.refused]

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
