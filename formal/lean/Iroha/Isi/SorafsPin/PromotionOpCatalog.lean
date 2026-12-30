import Iroha.Isi.SorafsPin.PromotionCatalog

/-!
# Final-promotion operations: catalog entries
-/

namespace Iroha.Isi.SorafsPin.Promotion
open _root_.Iroha.Isi.SorafsPin.Control

variable {env : OpEnv} {a : AccountId} {q : Request} {w w' : World State}

def reserveExec (env : OpEnv) (x : ReserveReq) := Operate.exec env (.reserve x)
def completeExec (env : OpEnv) (x : CompleteReq) := Operate.exec env (.complete x)
def expireExec (env : OpEnv) (id : Nat) (res : Reservation) := Operate.exec env (.expire id res)

theorem reserve_ok_iff (env : OpEnv) (x : ReserveReq) (a : AccountId) (q : Request) (w w' : World State) :
    (reserveExec env x a q).run w = .ok ((), w') ↔ ∃ r o, Operate.Guards env (.reserve x) a q w r o ∧
      w' = { w with fam := Operate.after env w.fam (.reserve x) q o } := Operate.exec_ok_iff ..
theorem reserve_within (env : OpEnv) (x : ReserveReq) (a : AccountId) (q : Request) :
    (reserveExec env x a q).Within Effects.tables := Operate.exec_within ..
/-- A reservation needs the scoped permission, the one-use signed source, the account's own live
custody and the live receipt custody. -/
theorem reserve_authority {x} (h : (reserveExec env x a q).run w = .ok ((), w')) :
    w.authz.holds a (operate q.deployment) = true ∧ (∃ o, source env w.fam a q.deployment = some o) ∧
    ∃ r e, w.fam.receipt.current q.deployment = some r ∧ custodyNow env w.fam r x.custody = some e := by
  obtain ⟨r, o, g, _⟩ := (Operate.exec_ok_iff ..).1 h
  have hp := g.planned
  simp only [operation, reserve] at hp
  split at hp
  · rename_i _ og e _ hs hc
    exact ⟨g.permitted, ⟨og, hs⟩, r, e, g.current, hc⟩
  · cases hp
/-- A reservation is exclusive, uses a never-seen identity, raises the fence by one and expires within
a minute; a retry of an existing identity changes nothing but the consumed source. -/
theorem reserve_exclusive {x} (h : (reserveExec env x a q).run w = .ok ((), w')) :
    w'.fam.heads = w.fam.heads ∨
    ((w.fam.heads q.deployment).active = none ∧ w.fam.slots q.deployment x.intent.id = none ∧
      (w'.fam.heads q.deployment).active = some x.intent.id ∧
      (w'.fam.heads q.deployment).fence = (w.fam.heads q.deployment).fence + 1) := by
  obtain ⟨r, o, g, rfl⟩ := (Operate.exec_ok_iff ..).1 h
  cases o with
  | none => exact Or.inl rfl
  | some o =>
    right
    obtain ⟨hp, hi, _⟩ := reserve_planned g.planned
    cases hp with
    | fresh h1 h2 h3 h4 h5 h6 =>
      rw [hi] at h2
      exact ⟨h3, h2, by simp [Operate.after, staged, h1, reservedHead, hi],
        by simp [Operate.after, staged, h1, reservedHead, h5]⟩
    | close old h1 h2 h3 h4 h5 h6 =>
      exfalso
      have hp := g.planned
      simp only [operation, reserve] at hp
      split at hp
      · split at hp
        · cases hp
        · split at hp
          · split at hp <;> cases hp
          · rename_i hslot
            rw [hi, hslot] at h1; cases h1
      · cases hp
theorem reserve_preserves {x} (h : (reserveExec env x a q).run w = .ok ((), w'))
    (ok : ∀ d, OpsOk w.fam d) : ∀ d, OpsOk w'.fam d := Operate.preserves h ok

theorem complete_ok_iff (env : OpEnv) (x : CompleteReq) (a : AccountId) (q : Request) (w w' : World State) :
    (completeExec env x a q).run w = .ok ((), w') ↔ ∃ r o, Operate.Guards env (.complete x) a q w r o ∧
      w' = { w with fam := Operate.after env w.fam (.complete x) q o } := Operate.exec_ok_iff ..
theorem complete_within (env : OpEnv) (x : CompleteReq) (a : AccountId) (q : Request) :
    (completeExec env x a q).Within Effects.tables := Operate.exec_within ..
theorem complete_authority {x} (h : (completeExec env x a q).run w = .ok ((), w')) :
    w.authz.holds a (operate q.deployment) = true ∧ ∃ o, source env w.fam a q.deployment = some o := by
  obtain ⟨r, o, g, _⟩ := (Operate.exec_ok_iff ..).1 h
  have hp := g.planned
  simp only [operation, complete] at hp
  split at hp
  · rename_i _ og _ _ _ hs _
    exact ⟨g.permitted, og, hs⟩
  · cases hp
/-- A completion closes the caller's own live reservation in a later block, before its expiry, and
advances the audit by one; otherwise it is an effect-free retry. -/
theorem complete_once {x} (h : (completeExec env x a q).run w = .ok ((), w')) :
    w'.fam.heads = w.fam.heads ∨
    ((w.fam.heads q.deployment).active = some x.intent.id ∧
      (w'.fam.heads q.deployment).active = none ∧
      (w'.fam.heads q.deployment).audit = x.completed.audit ∧
      (w'.fam.heads q.deployment).fence = (w.fam.heads q.deployment).fence ∧
      ∃ o, w'.fam.slots q.deployment x.intent.id = some (w'.fam.heads q.deployment, o) ∧
        o.reserved.by_ = a ∧ o.reserved.height < o.exec.height ∧ o.exec.at_ < o.reservation.expires) := by
  obtain ⟨r, o, g, rfl⟩ := (Operate.exec_ok_iff ..).1 h
  cases o with
  | none => exact Or.inl rfl
  | some o =>
    right
    obtain ⟨_, hi, ho, hact, h1, h2, h3⟩ := complete_planned g.planned
    refine ⟨hact, by simp [Operate.after, staged, ho, closedHead],
      by simp [Operate.after, staged, ho, closedHead], by simp [Operate.after, staged, ho, closedHead],
      o, ?_, h1, h2, h3⟩
    simp [Operate.after, staged, ho, upd2, hi]
theorem complete_preserves {x} (h : (completeExec env x a q).run w = .ok ((), w'))
    (ok : ∀ d, OpsOk w.fam d) : ∀ d, OpsOk w'.fam d := Operate.preserves h ok

theorem expire_ok_iff (env : OpEnv) (id : Nat) (res : Reservation) (a : AccountId) (q : Request)
    (w w' : World State) :
    (expireExec env id res a q).run w = .ok ((), w') ↔ ∃ r o, Operate.Guards env (.expire id res) a q w r o ∧
      w' = { w with fam := Operate.after env w.fam (.expire id res) q o } := Operate.exec_ok_iff ..
theorem expire_within (env : OpEnv) (id : Nat) (res : Reservation) (a : AccountId) (q : Request) :
    (expireExec env id res a q).Within Effects.tables := Operate.exec_within ..
theorem expire_authority {id res} (h : (expireExec env id res a q).run w = .ok ((), w')) :
    w.authz.holds a (operate q.deployment) = true := by
  obtain ⟨r, o, g, _⟩ := (Operate.exec_ok_iff ..).1 h; exact g.permitted
/-- Expiration never precedes the reservation's time and frees the exclusive slot. -/
theorem expire_safe {id res} (h : (expireExec env id res a q).run w = .ok ((), w'))
    (ok : ∀ d, OpsOk w.fam d) : (∀ d, OpsOk w'.fam d) ∧ (w'.fam.heads = w.fam.heads ∨
      ((w'.fam.heads q.deployment).active = none ∧
        ∃ o, w'.fam.slots q.deployment id = some (w'.fam.heads q.deployment, o) ∧
          o.outcome = .expired ∧ o.reservation.expires ≤ o.exec.at_)) := by
  refine ⟨Operate.preserves h ok, ?_⟩
  obtain ⟨r, o, g, rfl⟩ := (Operate.exec_ok_iff ..).1 h
  cases o with
  | none => exact Or.inl rfl
  | some o =>
    right
    obtain ⟨_, hi, ho, h3⟩ := expire_planned (ok _) g.planned
    refine ⟨by simp [Operate.after, staged, ho, closedHead], o, ?_, ho, h3⟩
    simp [Operate.after, staged, ho, upd2, hi]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Reserve" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority/operation.rs::pub(super) fn prepare(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority.rs::fn direct_operation_source(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority.rs::fn use_current(",
    "crates/iroha_core/src/query/final_promotion_authority/operation.rs::pub fn successor_head("]
  model := reserveExec
  characterization := [reserve_ok_iff]
  effects := [reserve_within]
  authority := [reserve_authority]
  invariant := [reserve_exclusive, reserve_preserves]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Complete" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority/operation.rs::pub(super) fn prepare(",
    "crates/iroha_core/src/query/final_promotion_authority/operation.rs::pub fn successor_head("]
  model := completeExec
  characterization := [complete_ok_iff]
  effects := [complete_within]
  authority := [complete_authority]
  invariant := [complete_once, complete_preserves]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Expire" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority/operation.rs::pub(super) fn prepare(",
    "crates/iroha_core/src/query/final_promotion_authority/operation.rs::pub fn successor_head("]
  model := expireExec
  characterization := [expire_ok_iff]
  effects := [expire_within]
  authority := [expire_authority]
  invariant := [expire_safe]

isi "iroha.instruction.v1::sorafs::MutateSorafsFinalPromotionAuthority" / "Check" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_final_promotion_authority/observation_check.rs::pub(super) fn execute(",
    "crates/iroha_core/src/query/final_promotion_authority/check.rs::pub fn check_subject(",
    "crates/iroha_core/src/query/final_promotion_authority/check.rs::pub fn authorized("]
  model := Check.exec
  characterization := [Check.exec_ok_iff]
  effects := [Check.exec_within]
  authority := [Check.authority]
  invariant := [Check.readonly]

end Iroha.Isi.SorafsPin.Promotion
