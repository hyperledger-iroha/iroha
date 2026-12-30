import Iroha.Isi.SorafsPin.AccountCustody

/-!
# Final-promotion account custody: reachable states and catalog entries
-/

namespace Iroha.Isi.SorafsPin.Control.Account

/-- The rows a journal published, its head and the first uses of its keys. -/
structure Ok (j : Journal) : Prop where
  head : ∀ d r, j.current d = some r → r.deployment = d ∧ 0 < r.rev ∧ r.rev ≤ maxRevisions ∧
    r.ctl.valid = true ∧ j.rows d r.rev = some r
  last : ∀ d n r, j.rows d n = some r → ∃ c, j.current d = some c ∧ r.rev = n ∧ n ≤ c.rev

theorem put_ok {env : Env} {x : Ctx} {a : AccountId} {j : Journal} {d rq : Nat} {act : Action}
    {r : Row} (h : step env x a j d rq act = some r) (ok : Ok j) : Ok (j.put d r act) := by
  have f := step_facts h
  have hcur : ∀ o, j.current d = some o → r.rev = o.rev + 1 := fun o ho => by rw [f.rev, ho]; rfl
  refine ⟨fun d' r' hr' => ?_, fun d' n r' hr' => ?_⟩
  · simp only [Journal.put] at hr' ⊢
    split at hr'
    · rename_i hd
      cases hr'
      refine ⟨by rw [f.deployment, hd], by rw [f.rev]; omega, f.bound, f.valid, ?_⟩
      simp [upd2, hd]
    · rename_i hd
      obtain ⟨h1, h2, h3, h4, h5⟩ := ok.head d' r' hr'
      exact ⟨h1, h2, h3, h4, by simp [upd2, hd, h5]⟩
  · simp only [Journal.put, upd2] at hr' ⊢
    split at hr'
    · rename_i hd
      cases hr'
      exact ⟨r, by simp [hd.1], hd.2.symm, by omega⟩
    · rename_i hd
      obtain ⟨c, hc, h1, h2⟩ := ok.last d' n r' hr'
      by_cases hdd : d' = d
      · subst hdd
        exact ⟨r, by simp, h1, by have := hcur c hc; omega⟩
      · exact ⟨c, by simp [hdd, hc], h1, h2⟩

inductive Step (env : Env) : World State → World State → Prop
  | mutate {act a q w w'} (h : (mutate env act a q).run w = .ok ((), w')) : Step env w w'
  | check {a q c w w'} (h : (check env a q c).run w = .ok ((), w')) : Step env w w'
  /-- The next block. -/
  | tick (w : World State) (x : Ctx) : Step env w { w with fam := { w.fam with ctx := x } }

theorem Step.preserves {env} {w w' : World State} (h : Step env w w') (ok : Ok w.fam.account) :
    Ok w'.fam.account := by
  cases h with
  | mutate h => obtain ⟨r, g, rfl⟩ := (mutate_ok_iff ..).1 h; exact put_ok g.step ok
  | check h => rw [check_readonly h]; exact ok
  | tick x => exact ok

inductive Reachable (env : Env) (init : World State) : World State → Prop
  | refl : Reachable env init init
  | step {w w'} : Reachable env init w → Step env w w' → Reachable env init w'

theorem Reachable.ok {env} {init w : World State} (hi : Ok init.fam.account)
    (h : Reachable env init w) : Ok w.fam.account := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

/-- Once published a control row is there for ever, unchanged. -/
theorem Reachable.history {env} {init w : World State} (h : Reachable env init w) {d n : Nat}
    {o : Row} (ho : init.fam.account.rows d n = some o) : w.fam.account.rows d n = some o := by
  induction h with
  | refl => exact ho
  | step _ hs ih =>
    cases hs with
    | mutate h => exact mutate_history h ih
    | check h => rw [check_readonly h]; exact ih
    | tick x => exact ih

theorem mutate_preserves {env act a q} {w w' : World State}
    (h : (mutate env act a q).run w = .ok ((), w')) (ok : Ok w.fam.account) : Ok w'.fam.account :=
  Step.preserves (.mutate h) ok

def configure (env : Env) (p : Policy) := mutate env (.configure p)
def enroll (env : Env) (e : Enrollment) := mutate env (.enroll e)
def revoke (env : Env) (signer attester : Bool) := mutate env (.revoke signer attester)

variable {env : Env} {a : AccountId} {q : Request} {w w' : World State}

theorem configure_ok_iff (env : Env) (p : Policy) (a : AccountId) (q : Request) (w w' : World State) :
    (configure env p a q).run w = .ok ((), w') ↔ ∃ r, Guards env (.configure p) a q w r ∧ w' = { w with
      fam := { w.fam with account := w.fam.account.put q.deployment r (.configure p) } } :=
  mutate_ok_iff ..

theorem configure_within (env : Env) (p : Policy) (a : AccountId) (q : Request) :
    (configure env p a q).Within Effects.tables := mutate_within ..

theorem configure_authority {p} (h : (configure env p a q).run w = .ok ((), w')) :
    w.authz.holds a (accountManage q.deployment) = true := mutate_authority h

theorem configure_safe {p} (h : (configure env p a q).run w = .ok ((), w')) :
    ∃ r, w'.fam.account.current q.deployment = some r ∧ r.rev = q.expectedRev + 1 ∧
      r.rev ≤ maxRevisions ∧ r.ctl.valid = true ∧
      ∀ o, w.fam.account.current q.deployment = some o → Advance o r := mutate_advance h

theorem configure_no_replay {p p'} {b : AccountId} (h : (configure env p a q).run w = .ok ((), w')) :
    ¬ ∃ v, (configure env p' b q).run w' = .ok ((), v) := mutate_no_replay h

theorem configure_preserves {p} (h : (configure env p a q).run w = .ok ((), w'))
    (ok : Ok w.fam.account) : Ok w'.fam.account := mutate_preserves h ok

theorem enroll_ok_iff (env : Env) (e : Enrollment) (a : AccountId) (q : Request) (w w' : World State) :
    (enroll env e a q).run w = .ok ((), w') ↔ ∃ r, Guards env (.enroll e) a q w r ∧ w' = { w with
      fam := { w.fam with account := w.fam.account.put q.deployment r (.enroll e) } } :=
  mutate_ok_iff ..

theorem enroll_within (env : Env) (e : Enrollment) (a : AccountId) (q : Request) :
    (enroll env e a q).Within Effects.tables := mutate_within ..

theorem enroll_authority {e} (h : (enroll env e a q).run w = .ok ((), w')) :
    w.authz.holds a (accountManage q.deployment) = true := mutate_authority h

theorem enroll_sequence {e o} (h : (enroll env e a q).run w = .ok ((), w'))
    (ho : w.fam.account.current q.deployment = some o) :
    e.seq = o.ctl.nextSeq ∧ e.pred = o.ctl.pred ∧ o.ctl.signerRevoked = false ∧
    o.ctl.attesterRevoked = false ∧ e.attested = true ∧ o.exec.height ≤ w.fam.ctx.parents :=
  enroll_safe h ho

theorem enroll_preserves {e} (h : (enroll env e a q).run w = .ok ((), w'))
    (ok : Ok w.fam.account) : Ok w'.fam.account := mutate_preserves h ok

theorem enroll_no_replay {e e'} {b : AccountId} (h : (enroll env e a q).run w = .ok ((), w')) :
    ¬ ∃ v, (enroll env e' b q).run w' = .ok ((), v) := mutate_no_replay h

theorem revoke_ok_iff (env : Env) (s t : Bool) (a : AccountId) (q : Request) (w w' : World State) :
    (revoke env s t a q).run w = .ok ((), w') ↔ ∃ r, Guards env (.revoke s t) a q w r ∧ w' = { w with
      fam := { w.fam with account := w.fam.account.put q.deployment r (.revoke s t) } } :=
  mutate_ok_iff ..

theorem revoke_within (env : Env) (s t : Bool) (a : AccountId) (q : Request) :
    (revoke env s t a q).Within Effects.tables := mutate_within ..

theorem revoke_authority {s t} (h : (revoke env s t a q).run w = .ok ((), w')) :
    w.authz.holds a (accountManage q.deployment) = true := mutate_authority h

/-- A revocation takes effect, and it stops every further enrollment until the key rotates. -/
theorem revoke_effective {t} {o : Row} (h : (revoke env true t a q).run w = .ok ((), w'))
    (ho : w.fam.account.current q.deployment = some o) :
    ∃ r, w'.fam.account.current q.deployment = some r ∧ r.ctl.signerRevoked = true ∧
      ∀ e b q', q'.deployment = q.deployment →
        ¬ ∃ v, (enroll env e b q').run w' = .ok ((), v) := by
  obtain ⟨r, g, rfl⟩ := (mutate_ok_iff ..).1 h
  have hn := (step_facts g.step).next
  rw [ho] at hn
  simp only [next] at hn
  split at hn
  · cases hn
  simp only [Option.some.injEq, Prod.mk.injEq] at hn
  have hrv : r.ctl.signerRevoked = true := by rw [← hn.1]; simp
  refine ⟨r, by simp [Journal.put], hrv, fun e b q' hq => ?_⟩
  rintro ⟨v, hv⟩
  have := (enroll_sequence (o := r) hv (by simp [Journal.put, hq])).2.2.1
  rw [hrv] at this; cases this

theorem revoke_preserves {s t} (h : (revoke env s t a q).run w = .ok ((), w'))
    (ok : Ok w.fam.account) : Ok w'.fam.account := mutate_preserves h ok

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody" / "Configure" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_account_custody.rs::impl Execute for MutateSorafsFinalPromotionAccountCustody",
    "crates/iroha_core/src/query/signer_custody_history/transition.rs::pub fn prepare_control<P: CustodyPurpose>(",
    "crates/sorafs_manifest/src/signer/custody_control.rs::pub fn configure_signer_custody_policy_v1("]
  model := configure
  characterization := [configure_ok_iff]
  effects := [configure_within]
  authority := [configure_authority]
  invariant := [configure_safe, configure_no_replay, configure_preserves]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody" / "Enroll" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_account_custody.rs::impl Execute for MutateSorafsFinalPromotionAccountCustody",
    "crates/iroha_core/src/query/signer_custody_history/transition.rs::pub fn prepare_control<P: CustodyPurpose>(",
    "crates/sorafs_manifest/src/signer/custody.rs::pub fn verify_signer_custody_enrollment_v1("]
  model := enroll
  characterization := [enroll_ok_iff]
  effects := [enroll_within]
  authority := [enroll_authority]
  invariant := [enroll_sequence, enroll_no_replay, enroll_preserves]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody" / "Revoke" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_account_custody.rs::impl Execute for MutateSorafsFinalPromotionAccountCustody",
    "crates/iroha_core/src/query/signer_custody_history/transition.rs::pub fn prepare_control<P: CustodyPurpose>("]
  model := revoke
  characterization := [revoke_ok_iff]
  effects := [revoke_within]
  authority := [revoke_authority]
  invariant := [revoke_effective, revoke_preserves]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAccountCustody" / "Check" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_account_custody.rs::fn execute_check(",
    "crates/iroha_core/src/query/final_promotion_account_custody/check.rs::pub fn accounts_eligible(",
    "crates/iroha_core/src/query/final_promotion_account_custody/check.rs::pub fn check_snapshot_eligibility_v1(",
    "crates/sorafs_manifest/src/signer/custody.rs::pub fn verify_signer_custody_use_v1("]
  model := check
  characterization := [check_ok_iff]
  effects := [check_within]
  authority := [check_authority]
  invariant := [check_readonly]

end Iroha.Isi.SorafsPin.Control.Account
