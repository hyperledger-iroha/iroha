import Iroha.Isi.SorafsPin.PromotionReach

/-!
# Final-promotion authority: catalog entries
-/

namespace Iroha.Isi.SorafsPin.Promotion
open _root_.Iroha.Isi.SorafsPin.Control

variable {env : OpEnv} {a : AccountId} {q : Request} {w w' : World State}

theorem Control.advance {act} (h : (Control.exec env act a q).run w = .ok ((), w')) :
    ∃ r, w'.fam.receipt.current q.deployment = some r ∧ r.rev = q.expectedRev + 1 ∧
      r.rev ≤ maxRevisions ∧ r.ctl.valid = true ∧
      ∀ o, w.fam.receipt.current q.deployment = some o → Advance o r := by
  obtain ⟨_, _, hh, x, hx, rfl⟩ := (Control.exec_ok_iff ..).1 h
  unfold control at hx
  split at hx
  · cases hx
  · rename_i r hr
    simp only [Option.map_eq_some_iff] at hx
    obtain ⟨o, _, rfl⟩ := hx
    have f := step_facts hr
    simp only [headOk, casOk, Bool.and_eq_true, beq_iff_eq] at hh
    refine ⟨r, ?_, by rw [f.rev, hh.1.1.1], f.bound, f.valid, fun x hx => step_advance hx hr⟩
    cases o <;> simp [Control.after, staged, Journal.put]

theorem Control.no_replay {act act'} {b : AccountId}
    (h : (Control.exec env act a q).run w = .ok ((), w')) :
    ¬ ∃ v, (Control.exec env act' b q).run w' = .ok ((), v) := by
  obtain ⟨r, hr, hrev, _⟩ := Control.advance h
  rintro ⟨v, hv⟩
  obtain ⟨_, _, hh, _⟩ := (Control.exec_ok_iff ..).1 hv
  simp only [headOk, casOk, hr, Bool.and_eq_true, beq_iff_eq, Option.map_some, Option.getD_some] at hh
  omega

def configure (env : OpEnv) (p : Policy) := Control.exec env (.configure p)
def enroll (env : OpEnv) (e : Enrollment) := Control.exec env (.enroll e)
def revoke (env : OpEnv) (signer attester : Bool) := Control.exec env (.revoke signer attester)

theorem configure_ok_iff (env : OpEnv) (p : Policy) (a : AccountId) (q : Request) (w w' : World State) :
    (configure env p a q).run w = .ok ((), w') ↔
      env.receipt.validDeployment q.deployment = true ∧
      w.authz.holds a (managePerm q.deployment) = true ∧ headOk env w.fam q = true ∧
      ∃ x, control env w.fam (.configure p) a q = some x ∧
        w' = { w with fam := Control.after env w.fam (.configure p) q x } := Control.exec_ok_iff ..
theorem configure_within (env : OpEnv) (p : Policy) (a : AccountId) (q : Request) :
    (configure env p a q).Within Effects.tables := Control.exec_within ..
theorem configure_authority {p} (h : (configure env p a q).run w = .ok ((), w')) :
    w.authz.holds a (managePerm q.deployment) = true := ((Control.exec_ok_iff ..).1 h).2.1
theorem configure_advance {p} (h : (configure env p a q).run w = .ok ((), w')) :
    ∃ r, w'.fam.receipt.current q.deployment = some r ∧ r.rev = q.expectedRev + 1 ∧
      r.rev ≤ maxRevisions ∧ r.ctl.valid = true ∧
      ∀ o, w.fam.receipt.current q.deployment = some o → Advance o r := Control.advance h
theorem configure_quiesces {p} (h : (configure env p a q).run w = .ok ((), w'))
    (ok : ∀ d, OpsOk w.fam d) :
    (w'.fam.heads q.deployment).active = none ∧ ∀ d, OpsOk w'.fam d :=
  ⟨Control.quiesces h ok, Control.preserves h ok⟩

theorem enroll_ok_iff (env : OpEnv) (e : Enrollment) (a : AccountId) (q : Request) (w w' : World State) :
    (enroll env e a q).run w = .ok ((), w') ↔
      env.receipt.validDeployment q.deployment = true ∧
      w.authz.holds a (managePerm q.deployment) = true ∧ headOk env w.fam q = true ∧
      ∃ x, control env w.fam (.enroll e) a q = some x ∧
        w' = { w with fam := Control.after env w.fam (.enroll e) q x } := Control.exec_ok_iff ..
theorem enroll_within (env : OpEnv) (e : Enrollment) (a : AccountId) (q : Request) :
    (enroll env e a q).Within Effects.tables := Control.exec_within ..
theorem enroll_authority {e} (h : (enroll env e a q).run w = .ok ((), w')) :
    w.authz.holds a (managePerm q.deployment) = true := ((Control.exec_ok_iff ..).1 h).2.1
/-- Enrollment consumes exactly the next sequence, under unrevoked keys and a committed anchor, and
ends the live reservation of the previous custody. -/
theorem enroll_safe {e o} (h : (enroll env e a q).run w = .ok ((), w')) (ok : ∀ d, OpsOk w.fam d)
    (ho : w.fam.receipt.current q.deployment = some o) :
    e.seq = o.ctl.nextSeq ∧ e.pred = o.ctl.pred ∧ o.ctl.signerRevoked = false ∧
    o.ctl.attesterRevoked = false ∧ e.attested = true ∧ o.exec.height ≤ w.fam.ctx.parents ∧
    (w'.fam.heads q.deployment).active = none ∧ ∀ d, OpsOk w'.fam d := by
  obtain ⟨_, _, _, x, hx, _⟩ := (Control.exec_ok_iff ..).1 h
  unfold control at hx
  split at hx
  · cases hx
  · rename_i r hr
    obtain ⟨_, h2, h3, h4, h5, h6, h7, _⟩ := step_enroll ho hr
    exact ⟨h2, h3, h4, h5, h6, h7, Control.quiesces h ok, Control.preserves h ok⟩
theorem enroll_no_replay {e e'} {b : AccountId} (h : (enroll env e a q).run w = .ok ((), w')) :
    ¬ ∃ v, (enroll env e' b q).run w' = .ok ((), v) := Control.no_replay h

theorem revoke_ok_iff (env : OpEnv) (s t : Bool) (a : AccountId) (q : Request) (w w' : World State) :
    (revoke env s t a q).run w = .ok ((), w') ↔
      env.receipt.validDeployment q.deployment = true ∧
      w.authz.holds a (managePerm q.deployment) = true ∧ headOk env w.fam q = true ∧
      ∃ x, control env w.fam (.revoke s t) a q = some x ∧
        w' = { w with fam := Control.after env w.fam (.revoke s t) q x } := Control.exec_ok_iff ..
theorem revoke_within (env : OpEnv) (s t : Bool) (a : AccountId) (q : Request) :
    (revoke env s t a q).Within Effects.tables := Control.exec_within ..
theorem revoke_authority {s t} (h : (revoke env s t a q).run w = .ok ((), w')) :
    w.authz.holds a (managePerm q.deployment) = true := ((Control.exec_ok_iff ..).1 h).2.1
/-- A revocation ends the live reservation, and no reservation can be made under revoked custody. -/
theorem revoke_effective {t o} (h : (revoke env true t a q).run w = .ok ((), w'))
    (ok : ∀ d, OpsOk w.fam d) (ho : w.fam.receipt.current q.deployment = some o) :
    (w'.fam.heads q.deployment).active = none ∧ (∀ d, OpsOk w'.fam d) ∧
    ∃ r, w'.fam.receipt.current q.deployment = some r ∧ r.ctl.signerRevoked = true ∧
      ∀ c, custodyNow env w'.fam r c = none := by
  refine ⟨Control.quiesces h ok, Control.preserves h ok, ?_⟩
  obtain ⟨_, _, _, x, hx, rfl⟩ := (Control.exec_ok_iff ..).1 h
  unfold control at hx
  split at hx
  · cases hx
  · rename_i r hr
    simp only [Option.map_eq_some_iff] at hx
    obtain ⟨y, _, rfl⟩ := hx
    have hn := (step_facts hr).next
    rw [ho] at hn
    simp only [next] at hn
    split at hn
    · cases hn
    simp only [Option.some.injEq, Prod.mk.injEq] at hn
    have hrv : r.ctl.signerRevoked = true := by rw [← hn.1]; simp
    refine ⟨r, by cases y <;> simp [Control.after, staged, Journal.put], hrv, fun c => ?_⟩
    unfold custodyNow
    split
    · rename_i e h' hu
      have := (useNow_facts hu).2.2.2.1
      rw [hrv] at this; cases this
    · rfl

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Configure" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority.rs::impl Execute for MutateSorafsFinalPromotionAuthority",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority/control.rs::pub(super) fn prepare(",
    "crates/iroha_core/src/query/signer_custody_history/transition.rs::pub fn prepare_control<P: CustodyPurpose>("]
  model := configure
  characterization := [configure_ok_iff]
  effects := [configure_within]
  authority := [configure_authority]
  invariant := [configure_advance, configure_quiesces]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Enroll" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority.rs::impl Execute for MutateSorafsFinalPromotionAuthority",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority/control.rs::pub(super) fn prepare(",
    "crates/sorafs_manifest/src/signer/custody.rs::pub fn verify_signer_custody_enrollment_v1("]
  model := enroll
  characterization := [enroll_ok_iff]
  effects := [enroll_within]
  authority := [enroll_authority]
  invariant := [enroll_safe, enroll_no_replay]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Revoke" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority.rs::impl Execute for MutateSorafsFinalPromotionAuthority",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority/control.rs::pub(super) fn prepare(",
    "crates/iroha_core/src/query/signer_custody_history/transition.rs::pub fn prepare_control<P: CustodyPurpose>("]
  model := revoke
  characterization := [revoke_ok_iff]
  effects := [revoke_within]
  authority := [revoke_authority]
  invariant := [revoke_effective]

end Iroha.Isi.SorafsPin.Promotion
