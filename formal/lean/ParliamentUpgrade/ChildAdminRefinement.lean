import ParliamentUpgrade.ChildAdminRustSource

/-! Permissioned data space authority. The identity is read from the signed execution scope.
The exact canonical policy digest, frame bounds, signature verification and validation of
the selected foundation are external observations. Public keys are represented in their
Rust ordering. Thus binary search on an admitted roster implements membership. -/

-- Rust: crates/iroha_data_model/src/runtime/child_admin.rs::pub fn verify_against(
-- Rust: crates/iroha_core/src/runtime/child_admin.rs::fn committed_authority(
-- Rust: crates/iroha_core/src/runtime/child_admin.rs::pub(crate) fn authenticated_identity(

namespace ParliamentUpgrade.ChildAdminRefinement
open Iroha.Isi.Runtime (u64Max)
open Iroha.Isi.Runtime.ChangeSets

private theorem window_order (xs : List Nat) :
    windows (fun a b => decide (a < b)) xs = ascending xs := by
  fun_induction ascending xs <;> simp_all [windows]

private theorem root_refines (root : ChildRoot) : rootValid root = rootOk root := by
  simp [rootValid, rootOk, decide_not, bne_eq, Bool.beq_eq_decide_eq]

private theorem policy_refines (p : AdminPolicy) : rustPolicy p = policyOk p := by
  simp [rustPolicy, policyOk, window_order, decide_not, bne_eq, Bool.beq_eq_decide_eq]

private theorem plan_refines (p : Plan) : rustPlan p = planOk p := by
  cases hp : p.action <;> simp [rustPlan, planOk, hp, rustAction, actionOk, root_refines, policy_refines, Bool.beq_eq_decide_eq]

/-- Every accepted certificate and every model-admissible certificate satisfy the same root,
policy, nonce, interval, quorum and signer checks. Resource refusal is a separate stuttering step. -/
theorem verify_refines (k : Keys) (cert : Cert) (m : Admin) (height : Nat) :
    rustVerify k cert m height = true ↔ ∀ g ∈ certificateGuards k cert m height, g.1 = true := by
  simp [rustVerify, certificateGuards, root_refines, policy_refines, plan_refines, window_order,
    Bool.and_eq_true, and_assoc]

theorem certificate_threshold_and_nonce {k cert m height}
    (valid : rustVerify k cert m height = true) :
    cert.plan.root = m.root ∧ cert.plan.nonce = m.nextNonce ∧ m.nextNonce ≠ u64Max ∧
    m.policy.threshold ≤ cert.sigs.length ∧
    ∀ sig ∈ cert.sigs, sig.signer ∈ m.policy.admins ∧ k.signed cert.plan sig = true := by
  simp [rustVerify, Bool.and_eq_true] at valid
  grind

/-- Obtaining administrator authority checks the same committed cell and all service guards. -/
theorem authority_refines (s : State) (m : Admin) :
    rustAuthority s = some m ↔ s.admin = some m ∧ ∀ g ∈ authorityGuards s, g.1 = true := by
  cases ord : s.ordinary <;> cases service : s.childService <;> cases id : s.identity <;>
    cases founded : s.foundation <;> cases adm : s.admin <;>
    simp [rustAuthority, authorityGuards, ord, service, id, founded, adm, guard, failure,
      root_refines, policy_refines, Bool.and_eq_true] <;> grind

/-- The SORA Parliament universal root cannot acquire a data space's administrator policy,
regardless of its local table contents, signers or nonce. -/
theorem universal_root_refused (s : State) :
    rustAuthority { s with identity := identityFor .universal } = none := by
  simp [rustAuthority, identityFor]

/-- The existing interface orders the enumerated scheduled records by effective height and
map key. Rust explicitly sorts World iteration by that key before projecting the successor. -/
def Timeline (s : State) (index : List Nat) : Prop :=
  ∀ height, (due s index height).Pairwise (fun a b => byHeightId a b = true)

theorem due_refines {s index} (ordered : Timeline s index) (height : Nat) :
    rustDue s index height = due s index height :=
  by simpa [rustDue, due] using List.mergeSort_of_pairwise (ordered height)

private theorem direct_refines (k : Keys) (cert : Cert) (s : State) :
    rustDirect k cert s = true ↔ ∀ g ∈ consumeGuards authorizeTag (k.fingerprint cert) s, g.1 = true := by
  cases entry : s.childEntry with
  | none => simp [rustDirect, consumeGuards, entry]
  | some pair => cases pair; simp [rustDirect, consumeGuards, entry, and_assoc]

private theorem guard_bind {p : Prop} [Decidable p] (x : Option α) (y : α) :
    ((guard p : Option Unit).bind fun _ => x) = some y ↔ p ∧ x = some y := by
  by_cases hp : p <;> simp [guard, failure, hp]

private theorem notice_refines (p : AdminPolicy) (cs : ChangeSet) : rustNotice p cs = noticeFor p cs := rfl

private theorem provenance_refines (k : Keys) (p : AdminPolicy) (cs : ChangeSet) (es : List Endorsement) :
    rustProvenance k p cs es = provenanceMet k p cs es := by
  cases hp : p.provenance <;> simp [rustProvenance, provenanceMet, endorsedBy, hp, Bool.beq_eq_decide_eq]

theorem action_refines {c k index m s action after} (ordered : Timeline s index) :
    rustChildAction c k index m s action = some after ↔
      m.nextNonce + 1 ≤ u64Max ∧ (∀ g ∈ actionGuards c k index m s action, g.1 = true) ∧
      after = applyAction m s action := by
  cases action with
  | schedule cs es =>
    have sorted : rustDue { s with childEntry := none } index cs.effective = due s index cs.effective :=
      due_refines ordered _
    simp [rustChildAction, actionGuards, applyAction, sorted, notice_refines, provenance_refines, guard_bind, Bind.bind, and_assoc] <;> grind
  | cancel id =>
    cases hr : s.records id <;> simp [rustChildAction, actionGuards, applyAction, hr, guard_bind, ownRoot,
      Bind.bind, and_assoc] <;> grind
  | rotate p => simp [rustChildAction, actionGuards, applyAction, guard_bind, Bind.bind] <;> grind

private theorem guard_is_some {p : Prop} [Decidable p] (u : Unit) :
    (guard p : Option Unit) = some u ↔ p := by
  cases u
  by_cases hp : p <;> simp [guard, failure, hp]

open Iroha

/-- Success equivalence of the actual ISI dispatch. Canonical encoders, the exact captured
outer instruction, the native successor/provenance predicates and World tables are projected
as described by ChildAdmin. The outer account is irrelevant once its original token is bound. -/
theorem authorize_refines (c k index who cert) (w : World State) (after : State)
    (ordered : Timeline w.fam index) :
    rustAuthorize c k index cert w.fam = some after ↔
    (authorize c k index who cert).run w = .ok ((), { w with fam := after }) := by
  rw [authorize_ok]
  simp only [rustAuthorize, Bind.bind, Option.bind_eq_some_iff, guard_is_some, exists_const,
    direct_refines, authority_refines, verify_refines, action_refines ordered]
  constructor
  · rintro ⟨direct, m, ⟨cell, service⟩, certificate, spend, action, rfl⟩
    exact ⟨m, cell, ⟨direct, service, certificate, spend, action⟩, rfl⟩
  · rintro ⟨m, cell, authorized, world⟩
    have state := congrArg World.fam world
    exact ⟨authorized.source, m, ⟨cell, authorized.service⟩, authorized.certificate,
      authorized.spendable, authorized.action, state⟩

theorem universal_no_child_action (c k index cert) (s : State) :
    rustAuthorize c k index cert { s with identity := identityFor .universal } = none := by
  simp [rustAuthorize, universal_root_refused]

theorem original_signed_source {s token} (capture : rustCapture s = some token) :
    s.direct ∧ s.ordinary ∧ s.nativeVector ∧ s.index = 0 ∧ s.count = 1 ∧
    s.sameInstruction ∧ s.signedBy = s.authority ∧ s.sameNetwork ∧ s.sameNetworkEntry ∧
    s.sameCall ∧ s.sameTransaction ∧ s.indexed ∧ s.signedFrameAccepted ∧ s.typedFingerprint = some token := by
  cases fp : s.typedFingerprint with
  | none => simp [rustCapture, fp] at capture
  | some pair =>
    simp [rustCapture, fp, Bind.bind, guard_bind, Bool.and_eq_true] at capture
    grind

/-- The independently signed scope and direct source can be projected before running the
actual instruction. This includes release service/closure selection and one-use token capture. -/
theorem raw_authorize_refines (c k index who cert) (w : World State) (after : State)
    (ctx scope source) (ordered : Timeline (sourceWorld w.fam ctx scope source) index) :
    let w' := { w with fam := sourceWorld w.fam ctx scope source }
    rustAuthorize c k index cert w'.fam = some after ↔
    (authorize c k index who cert).run w' = .ok ((), { w' with fam := after }) :=
  authorize_refines c k index who cert _ after ordered

theorem certificate_spent {c k index cert s after} (ordered : Timeline s index)
    (ok : rustAuthorize c k index cert s = some after) :
    ∃ m next, s.admin = some m ∧ after.admin = some next ∧ cert.plan.nonce = m.nextNonce ∧
      next.nextNonce = cert.plan.nonce + 1 := by
  simp only [rustAuthorize, Bind.bind, Option.bind_eq_some_iff, guard_is_some, exists_const,
    authority_refines, action_refines ordered] at ok
  obtain ⟨_, m, ⟨cell, _⟩, check, _, _, rfl⟩ := ok
  have nonce := (certificate_threshold_and_nonce check).2.1
  cases ha : cert.plan.action <;> simp [applyAction, cell, nonce]

/-- A fresh outer signature and a fresh direct-entry token cannot reuse the spent inner certificate. -/
theorem cannot_reuse_nonce {k cert m} (height : Nat) (spent : m.nextNonce = cert.plan.nonce + 1) :
    rustVerify k cert m height = false := by
  apply Bool.eq_false_iff.mpr
  intro valid
  have nonce := (certificate_threshold_and_nonce valid).2.1
  omega

end ParliamentUpgrade.ChildAdminRefinement
