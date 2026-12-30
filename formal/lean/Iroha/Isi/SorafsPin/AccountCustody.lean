import Iroha.Isi.SorafsPin.CustodyFacts

/-!
# Final-promotion account custody

`MutateSorafsFinalPromotionAccountCustody`: governed configuration, enrollment and revocation of the
account signer custody, and the read-only check. The account of a public key is the account with that
key's identity.
-/

namespace Iroha.Isi.SorafsPin.Control

structure State where
  ctx : Ctx
  account : Journal

structure Request where
  deployment : Nat
  expectedRev : Nat
  expectedDigest : Nat
  /-- Canonical request digest over the instruction and its authority. -/
  digest : Nat

def accountManage (d : Nat) : Perm := ⟨"CanManageSorafsFinalPromotionAccountCustody", [d]⟩
def accountCheck (d : Nat) : Perm := ⟨"CanCheckSorafsFinalPromotionAccountCustody", [d]⟩
def operate (d : Nat) : Perm := ⟨"CanOperateSorafsFinalPromotion", [d]⟩

/-- The optimistic predecessor and the stored binding match. -/
def casOk (env : Env) (j : Journal) (q : Request) : Bool :=
  ((j.current q.deployment).map Row.rev).getD 0 == q.expectedRev &&
  ((j.current q.deployment).map env.hash).getD 0 == q.expectedDigest &&
  (j.current q.deployment).all (fun r => r.ctl.policy.binding.scope == env.scope q.deployment)

/-- Configure, enroll and revoke. -/
def Account.mutate (env : Env) (act : Action) (a : AccountId) (q : Request) : Prog State Unit := do
  require (env.validDeployment q.deployment) .malformed
  requirePerm a (accountManage q.deployment)
  let w ← view
  require (casOk env w.fam.account q) .policy
  let r ← expect (step env w.fam.ctx a w.fam.account q.deployment q.digest act) .policy
  setFam { w.fam with account := w.fam.account.put q.deployment r act }

structure Account.Guards (env : Env) (act : Action) (a : AccountId) (q : Request) (w : World State)
    (r : Row) : Prop where
  deployment : env.validDeployment q.deployment = true
  permitted : w.authz.holds a (accountManage q.deployment) = true
  cas : casOk env w.fam.account q = true
  step : step env w.fam.ctx a w.fam.account q.deployment q.digest act = some r

theorem Account.mutate_ok_iff (env : Env) (act : Action) (a : AccountId) (q : Request)
    (w w' : World State) :
    (Account.mutate env act a q).run w = .ok ((), w') ↔ ∃ r, Account.Guards env act a q w r ∧
      w' = { w with fam := { w.fam with account := w.fam.account.put q.deployment r act } } := by
  isi_ok [Account.mutate]
  constructor
  · rintro ⟨h1, h2, h3, r, h4, h5⟩; exact ⟨r, ⟨h1, h2, h3, h4⟩, h5⟩
  · rintro ⟨r, ⟨h1, h2, h3, h4⟩, h5⟩; exact ⟨h1, h2, h3, r, h4, h5⟩

theorem Account.mutate_within (env : Env) (act : Action) (a : AccountId) (q : Request) :
    (Account.mutate env act a q).Within Effects.tables := by
  unfold Account.mutate; effects

variable {env : Env} {act : Action} {a : AccountId} {q : Request} {w w' : World State}

theorem Account.mutate_authority (h : (Account.mutate env act a q).run w = .ok ((), w')) :
    w.authz.holds a (accountManage q.deployment) = true := by
  obtain ⟨r, g, _⟩ := (Account.mutate_ok_iff ..).1 h
  exact g.permitted

/-- Revisions advance by exactly one and stay within the journal bound; the exact predecessor was
named, so the same request cannot be applied twice. -/
theorem Account.mutate_advance (h : (Account.mutate env act a q).run w = .ok ((), w')) :
    ∃ r, w'.fam.account.current q.deployment = some r ∧ r.rev = q.expectedRev + 1 ∧
      r.rev ≤ maxRevisions ∧ r.ctl.valid = true ∧
      ∀ o, w.fam.account.current q.deployment = some o → Advance o r := by
  obtain ⟨r, g, rfl⟩ := (Account.mutate_ok_iff ..).1 h
  have f := step_facts g.step
  have hc := g.cas
  simp only [casOk, Bool.and_eq_true, beq_iff_eq] at hc
  refine ⟨r, by simp [Journal.put], by rw [f.rev, hc.1.1], f.bound, f.valid, fun o ho => ?_⟩
  exact step_advance ho g.step

theorem Account.mutate_no_replay (h : (Account.mutate env act a q).run w = .ok ((), w'))
    {b : AccountId} {act' : Action} : ¬ ∃ v, (Account.mutate env act' b q).run w' = .ok ((), v) := by
  obtain ⟨r, hr, hrev, _⟩ := Account.mutate_advance h
  rintro ⟨v, hv⟩
  obtain ⟨r', g, _⟩ := (Account.mutate_ok_iff ..).1 hv
  have hc := g.cas
  simp only [casOk, hr, Bool.and_eq_true, beq_iff_eq, Option.map_some, Option.getD_some] at hc
  omega

/-- History is immutable: an existing row is never rewritten. -/
theorem Account.mutate_history (h : (Account.mutate env act a q).run w = .ok ((), w'))
    {d n : Nat} {o : Row} (ho : w.fam.account.rows d n = some o) :
    w'.fam.account.rows d n = some o := by
  obtain ⟨r, g, rfl⟩ := (Account.mutate_ok_iff ..).1 h
  have f := step_facts g.step
  simp only [Journal.put, upd2]
  split
  · rename_i hh
    rw [hh.1, hh.2, f.fresh] at ho; cases ho
  · exact ho

/-- A successful enrollment consumes exactly the expected sequence under unrevoked keys. -/
theorem Account.enroll_safe {e : Enrollment} {o : Row}
    (h : (Account.mutate env (.enroll e) a q).run w = .ok ((), w'))
    (ho : w.fam.account.current q.deployment = some o) :
    e.seq = o.ctl.nextSeq ∧ e.pred = o.ctl.pred ∧ o.ctl.signerRevoked = false ∧
    o.ctl.attesterRevoked = false ∧ e.attested = true ∧ o.exec.height ≤ w.fam.ctx.parents := by
  obtain ⟨r, g, _⟩ := (Account.mutate_ok_iff ..).1 h
  obtain ⟨_, h2, h3, h4, h5, h6, h7, _⟩ := step_enroll ho g.step
  exact ⟨h2, h3, h4, h5, h6, h7⟩

/-! ## Check -/

structure Check where
  challenge : Nat
  network : Nat
  minimumHeight : Nat
  minimumHash : Nat
  payloadDigest : Nat
  expectedAccount : AccountId

/-- `check_floor` at the executing height. -/
def Check.floor (c : Check) (x : Ctx) : Bool :=
  decide (c.challenge ≠ 0) && decide (c.network ≠ 0) && decide (c.minimumHash ≠ 0) &&
  decide (c.payloadDigest ≠ 0) && c.network == x.network && decide (c.minimumHeight < x.height) &&
  decide (c.minimumHeight ≠ 0) && x.blockHash c.minimumHeight == some c.minimumHash

/-- The current custody of one deployment is usable at this block. -/
def currentUse (env : Env) (x : Ctx) (r : Row) : Bool :=
  decide (x.nowMs ≠ 0) && decide (x.nowMs ≠ u64Max) && decide (r.exec.at_ ≤ x.nowMs) &&
  (useNow env x r).isSome

def Account.check (env : Env) (a : AccountId) (q : Request) (c : Check) : Prog State Unit := do
  require (env.validDeployment q.deployment) .malformed
  require (decide (a ≠ c.expectedAccount)) .unauthorized
  requirePerm a (accountCheck q.deployment)
  let w ← view
  require (casOk env w.fam.account q) .policy
  let r ← expect (w.fam.account.current q.deployment) .policy
  require (decide (w.fam.ctx.parents + 1 = w.fam.ctx.height)) .policy
  require (c.floor w.fam.ctx) .policy
  require (decide (c.expectedAccount = ⟨r.ctl.policy.binding.key⟩)) .policy
  requirePerm c.expectedAccount (operate q.deployment)
  require (currentUse env w.fam.ctx r) .verification

structure Account.CheckGuards (env : Env) (a : AccountId) (q : Request) (c : Check)
    (w : World State) (r : Row) : Prop where
  deployment : env.validDeployment q.deployment = true
  distinct : a ≠ c.expectedAccount
  permitted : w.authz.holds a (accountCheck q.deployment) = true
  cas : casOk env w.fam.account q = true
  current : w.fam.account.current q.deployment = some r
  height : w.fam.ctx.parents + 1 = w.fam.ctx.height
  floor : c.floor w.fam.ctx = true
  target : c.expectedAccount = ⟨r.ctl.policy.binding.key⟩
  operator : w.authz.holds c.expectedAccount (operate q.deployment) = true
  use : currentUse env w.fam.ctx r = true

theorem Account.check_ok_iff (env : Env) (a : AccountId) (q : Request) (c : Check)
    (w w' : World State) : (Account.check env a q c).run w = .ok ((), w') ↔
      (∃ r, Account.CheckGuards env a q c w r) ∧ w' = w := by
  isi_ok [Account.check]
  constructor
  · rintro ⟨h1, h2, h3, h4, r, h5, h6, h7, h8, h9, h10, h⟩
    exact ⟨⟨r, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩⟩, h⟩
  · rintro ⟨⟨r, ⟨h1, h2, h3, h4, h5, h6, h7, h8, h9, h10⟩⟩, h⟩
    exact ⟨h1, h2, h3, h4, r, h5, h6, h7, h8, h9, h10, h⟩

theorem Account.check_within (env : Env) (a : AccountId) (q : Request) (c : Check) :
    (Account.check env a q c).Within Effects.none := by
  unfold Account.check; effects

/-- The observer is never the checked account, both hold their permissions, and the custody is live:
committed, unrevoked and unexpired. -/
theorem Account.check_authority {c : Check} (h : (Account.check env a q c).run w = .ok ((), w')) :
    w.authz.holds a (accountCheck q.deployment) = true ∧ a ≠ c.expectedAccount ∧
    w.authz.holds c.expectedAccount (operate q.deployment) = true ∧
    ∃ r e hd, w.fam.account.current q.deployment = some r ∧ useNow env w.fam.ctx r = some (e, hd) ∧
      r.ctl.signerRevoked = false ∧ r.ctl.attesterRevoked = false ∧
      w.fam.ctx.nowMs < e.expires ∧ r.exec.height ≤ w.fam.ctx.parents := by
  obtain ⟨⟨r, g⟩, _⟩ := (Account.check_ok_iff ..).1 h
  have hu := g.use
  simp only [currentUse, Bool.and_eq_true] at hu
  obtain ⟨⟨e, hd⟩, hx⟩ := Option.isSome_iff_exists.1 hu.2
  obtain ⟨h1, _, _, h4, h5, h6, _, _⟩ := useNow_facts hx
  exact ⟨g.permitted, g.distinct, g.operator, r, e, hd, g.current, hx, h4, h5, h6, h1⟩

theorem Account.check_readonly {c : Check} (h : (Account.check env a q c).run w = .ok ((), w')) :
    w' = w := ((Account.check_ok_iff ..).1 h).2

end Iroha.Isi.SorafsPin.Control
