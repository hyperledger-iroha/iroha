import Iroha.Isi.Soracloud.ServiceEvents

/-! # `RecordSoracloudDecryptionRequest` -/

namespace Iroha.Isi.Soracloud.Decryption

/-- `DecryptionAuthorityPolicyV1`, carried by the instruction itself. -/
structure Policy where
  name : Nat
  maxTtl : Nat
  jurisdiction : Nat
  requireConsent : Bool
  allowBreakGlass : Bool
  fmtOk : Bool
  hash : Nat

structure Request where
  id : Nat
  binding : Nat
  policyName : Nat
  ttl : Nat
  jurisdiction : Nat
  consent : Bool
  breakGlass : Bool
  /-- `break_glass_reason` is a nonblank text. -/
  reason : Bool
  fmtOk : Bool
  hash : Nat

structure Args where
  service : Nat
  policy : Policy
  request : Request
  signed : AccountId → Bool
  prefixOk : Nat → Bool

/-- `DecryptionRequestV1::validate_for_policy`. -/
def Request.validFor (r : Request) (p : Policy) : Bool :=
  r.fmtOk && p.fmtOk && r.breakGlass == r.reason && r.policyName == p.name &&
  decide (r.ttl ≤ p.maxTtl) && r.jurisdiction == p.jurisdiction &&
  (!p.requireConsent || r.breakGlass || r.consent) && (!r.breakGlass || p.allowBreakGlass)

def after (s : State) (x : Args) (d : Deployment) (n : Nat) : State :=
  { s with
    seq := n
    svc := { s.svc with
      decryptions := fun sv id => if sv = x.service ∧ id = x.request.id then
        some ⟨d.version, x.policy.hash, x.request.hash, n⟩ else s.svc.decryptions sv id
      events := d.event .decryption n s.env.height :: s.svc.events } }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.signed a) .verification
  require (x.request.validFor x.policy) .malformed
  let w ← view
  let n ← expect w.fam.next .policy
  let d ← expect (w.fam.deployment x.service) .notFound
  let bundle ← expect (w.fam.activeBundle d) .notFound
  let b ← expect (bundle.bindings.find? (·.name == x.request.binding)) .notFound
  require (b.encryption.supported w.fam.svc.taira) .policy
  require (b.encryption != .plaintext) .policy
  require (x.prefixOk b.keyPrefix) .policy
  expectNone (w.fam.svc.decryptions x.service x.request.id) .alreadyExists
  require (d.event .decryption n w.fam.env.height).valid .malformed
  setFam (after w.fam x d n)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.signed a = true ∧ x.request.validFor x.policy = true ∧
  ∃ n, w.fam.next = some n ∧ ∃ d, w.fam.deployment x.service = some d ∧
  ∃ bundle, w.fam.activeBundle d = some bundle ∧
  ∃ b, bundle.bindings.find? (·.name == x.request.binding) = some b ∧
  (b.encryption.supported w.fam.svc.taira) = true ∧ (b.encryption != .plaintext) = true ∧
  x.prefixOk b.keyPrefix = true ∧ w.fam.svc.decryptions x.service x.request.id = none ∧
  (d.event .decryption n w.fam.env.height).valid = true ∧
  w' = { w with fam := after w.fam x d n }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

/-- A request id is recorded once per service, and the sequence advances by one. -/
theorem recorded {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.svc.decryptions x.service x.request.id = none ∧ w'.fam.seq = w.fam.seq + 1 ∧
      ∃ r, w'.fam.svc.decryptions x.service x.request.id = some r ∧ r.seq = w'.fam.seq := by
  obtain ⟨_, _, _, n, hn, d, _, _, _, _, _, _, _, _, hfresh, _, rfl⟩ := (ok ..).1 h
  exact ⟨hfresh, (State.next_eq hn).2, _, if_pos ⟨rfl, rfl⟩, rfl⟩

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e1 : y.service = x.service) (e2 : y.request.id = x.request.id) :
    (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, r, hr, _⟩ := recorded h
  have := (recorded h2).1
  rw [e1, e2, hr] at this
  cases this

/-- FINDING. The governing policy is an argument of the request: whatever policy would refuse a
well-formed break-glass request, the same request is accepted under a permissive policy of the same
name that the requester supplies. -/
theorem caller_chooses_policy_counterexample (x : Args) (hf : x.request.fmtOk = true)
    (hb : x.request.breakGlass = x.request.reason) :
    ∃ p : Policy, p.name = x.request.policyName ∧ x.request.validFor p = true :=
  ⟨⟨x.request.policyName, x.request.ttl, x.request.jurisdiction, false, true, true, 0⟩, rfl, by
    simp [Request.validFor, hf, hb]⟩

isi "soracloud::RecordSoracloudDecryptionRequest" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RecordSoracloudDecryptionRequest {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_decryption_request_provenance(",
    "crates/iroha_data_model/src/soracloud/fhe.rs::impl DecryptionRequestV1 {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn load_active_bundle("]
  model := exec
  characterization := [ok]
  effects := [within]
  authority := [authority]
  invariant := [recorded, no_replay]

end Iroha.Isi.Soracloud.Decryption
