import Iroha.Isi.Privacy.PolicyBootle
import Iroha.Isi.Privacy.Submission

/-! Bootle/Lantern presentations select the current active issuer policy, compile selectively
disclosed public attributes under that policy, and verify under the original direct transaction.
They charge the privacy budget and consume the transaction binding. There is no credential
nullifier for this reusable credential. -/
namespace Iroha.Isi.Privacy.Bootle.Presentation

structure Statement where
  key : Key
  epoch : Nat
  digest : Nat
  parameterId : Nat
  parameterDigest : Nat
  /-- Fixed-width attribute octets ordered lexicographically, as big-endian ranks. -/
  disclosures : List (UInt8 × UInt64)

abbrev Envelope := Submission.Envelope Statement

structure Crypto where
  envelope : Submission.Crypto Statement
  issuer : Bootle.Crypto
  proofCanonical : List UInt8 → Bool
  scopeTerm : Submission.Context → Nat → Policy → Bool
  /-- Expansion of the three transparent matrices from the context parameter digest. -/
  expands : Nat → Bool
  relationHash : Envelope → Policy → Nat → Option Nat
  verifies : Envelope → Policy → Nat → Nat → Bool

structure State where
  common : Submission.State
  rows : List Row

def selected (s : State) (x : Statement) : Option Row := s.rows.find? (fun r => r.key == x.key)

def matchesPolicy (p : Policy) (x : Statement) : Bool :=
  x.key == p.key && x.epoch == p.epoch && x.digest == p.digest &&
  x.parameterId == p.contents.parameterId && x.parameterDigest == p.contents.parameterDigest

def intrinsic (x : Statement) : List (Bool × Err) :=
  [(x.key.1 != 0 && x.key.2 != 0 && x.epoch != 0 && x.digest != 0 &&
    x.parameterId != 0 && x.parameterDigest != 0, .malformed),
   (decide (x.disclosures.length ≤ 8), .malformed),
   (x.disclosures.all (fun v => v.1 < 8) &&
    decide ((x.disclosures.map Prod.fst).Pairwise (· < ·)), .malformed)]

def disclose (p : Policy) (x : Statement) : Bool :=
  x.disclosures.all (fun (idx,val) =>
    let allowed := p.contents.values[idx.toNat]?.getD []
    allowed.isEmpty || allowed.contains val.toNat) &&
  (List.range 8).all (fun i => !p.contents.disclosure.toNat.testBit i ||
    x.disclosures.any (fun v => v.1.toNat == i))

def checks (c : Crypto) (a : AccountId) (e : Envelope) (w : World State) : List (Bool × Err) :=
  let s := w.fam.common
  let x := e.statement
  let row := selected w.fam x
  let p := (row.bind Row.policy).getD default
  let g := s.genesis.getD 0
  let relation := c.relationHash e p g
  Submission.preflight .bootle c.envelope a e s ++
  [(x.key.1 != 0 && x.key.2 != 0, .malformed), (row.isSome, .notFound),
   (row.any (fun v => v.valid c.issuer), .policy), (p.active, .policy), (matchesPolicy p x, .policy)] ++
  Submission.verifierChecks .bootle c.envelope e s [] (intrinsic x) ++
  [(Bootle.valid c.issuer p, .policy), (p.active, .policy),
   (decide (e.proof.length ≤ s.consensus.current.maxProofBytesPerAction), .policy),
   (e.proof.length == 70344, .malformed), (c.proofCanonical e.proof, .malformed),
   (e.ctx.artifacts.parameterDigest != 0, .verification), (Bootle.valid c.issuer p, .policy),
   (matchesPolicy p x, .policy), (p.active, .policy),
   (g != 0 && e.ctx.network == g && e.ctx.artifacts.valid, .verification),
   (c.scopeTerm e.ctx g p, .verification), (disclose p x, .policy),
   (c.expands e.ctx.artifacts.parameterDigest, .verification),
   ((c.envelope.statementHash e.ctx x).any (· != 0), .verification),
   (relation.any (· != 0), .verification), (c.verifies e p g (relation.getD 0), .verification),
   (s.budget.admits ((c.envelope.frame e).getD 0), .policy)]

def after (c : Crypto) (e : Envelope) (w : World State) : State :=
  {w.fam with common := Submission.charge w.fam.common ((c.envelope.frame e).getD 0)}

def exec (c : Crypto) (a : AccountId) (e : Envelope) : Prog State Unit := do
  let w ← view
  checkAll (checks c a e w)
  setFam (after c e w)

theorem ok_iff (c : Crypto) (a : AccountId) (e : Envelope) (w w' : World State) :
    (exec c a e).run w = .ok ((), w') ↔
      (∀ g ∈ checks c a e w, g.1 = true) ∧ w' = {w with fam := after c e w} := by
  isi_ok [exec, checkAll_ok]

theorem within (c : Crypto) (a : AccountId) (e : Envelope) : (exec c a e).Within Effects.tables := by
  unfold exec
  effects [checkAll_within]

theorem authority (h : (exec c a e).run w = .ok ((), w')) :
    ∃ b src, w.fam.common.binding = some b ∧ b.source = some src ∧ b.consumed = false ∧
      a = src.signer ∧ w.fam.common.directIndex = some src.instructionIndex := by
  apply Submission.bound_source (intent := e.ctx.intent) (sig := c.envelope.signedHash e)
  exact ((ok_iff ..).1 h).1 (Submission.bound w.fam.common a e.ctx.intent (c.envelope.signedHash e), .unauthorized) (by simp [checks, Submission.preflight])

theorem no_replay (h : (exec c a e).run w = .ok ((), w')) :
    ¬ ∃ v, (exec c a e).run w' = .ok ((), v) := by
  obtain ⟨_, rfl⟩ := (ok_iff ..).1 h
  rintro ⟨v, hv⟩
  obtain ⟨_, _, _, _, _, _, hi⟩ := authority hv
  cases hi

theorem accepted_disclosures (h : (exec c a e).run w = .ok ((), w')) :
    ∃ row policy, selected w.fam e.statement = some row ∧ row.policy = some policy ∧
      policy.active = true ∧ matchesPolicy policy e.statement = true ∧ disclose policy e.statement = true := by
  let row := selected w.fam e.statement
  let p := (row.bind Row.policy).getD default
  have hg := ((ok_iff ..).1 h).1
  have hr := hg (row.any (fun v => v.valid c.issuer), .policy) (by simp [checks, row])
  have hp := hg (p.active, .policy) (by simp [checks, p, row])
  have hm := hg (matchesPolicy p e.statement, .policy) (by simp [checks, p, row])
  have hd := hg (disclose p e.statement, .policy) (by simp [checks, p, row])
  cases hr' : row with
  | none => simp [hr'] at hr
  | some r =>
    cases hrp : r.policy with
    | none => simp [hr', Row.valid, hrp] at hr
    | some pol =>
      have he : p = pol := by simp [p, hr', hrp]
      exact ⟨r, pol, hr', hrp, he ▸ hp, he ▸ hm, he ▸ hd⟩

isi "iroha.privacy.submit_proof.v1" / "BootleLanternPresentation" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl Execute for SubmitPrivacyProofV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::impl PreparedPrivacySubmissionV1",
    "crates/iroha_core/src/smartcontracts/isi/privacy.rs::fn load_active_bootle_lantern_policy_v1(",
    "crates/iroha_core_privacy/src/privacy_state.rs::pub fn load_privacy_bootle_lantern_issuer_policy_v1(",
    "crates/iroha_core/src/state.rs::pub(crate) fn consume_privacy_transaction_intent_v1(",
    "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_privacy_envelope_after_compiled_profile_v1(",
    "crates/iroha_core_privacy/src/privacy_verifier.rs::fn verify_bootle_lantern_presentation_v1(",
    "crates/iroha_core_privacy/src/privacy_engines/bootle_lantern/mod.rs::fn compile_bound_presentation_v1(",
    "crates/iroha_core_privacy/src/privacy_engines/bootle_lantern/relation.rs::pub fn compile_application_relation_v1(",
    "crates/iroha_data_model/src/privacy/statements.rs::fn validate_bootle_lantern(",
    "crates/iroha_core/src/state.rs::fn validate_privacy_action_reservation"]
  model := exec
  characterization := [ok_iff]
  effects := [within]
  authority := [authority]
  invariant := [no_replay, accepted_disclosures]

end Iroha.Isi.Privacy.Bootle.Presentation
