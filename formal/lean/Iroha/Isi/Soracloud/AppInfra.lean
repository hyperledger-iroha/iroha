import Iroha.Isi.Soracloud.ServiceEvents

/-! # Application topologies: `DeploySoracloudAppInfra` and `UpgradeSoracloudAppInfra` -/

namespace Iroha.Isi.Soracloud.AppInfra

inductive Precondition where
  | absent
  | exact (nonblank : Bool) (version manifestHash revisions : Nat)

structure Args where
  app : Nat
  version : Nat
  manifestHash : Nat
  services : List ServiceRef
  precondition : Precondition
  signed : AccountId → Bool
  /-- `SoraAppInfraManifestV1::validate` and the text checks of the stored rows. -/
  fmtOk : Bool

/-- The referenced service is deployed at exactly this revision. -/
def refOk (s : State) (r : ServiceRef) : Bool :=
  match s.deployment r.service with
  | none => false
  | some d => d.version == r.version && d.serviceHash == r.serviceHash &&
      d.containerHash == r.containerHash &&
      match s.svc.revisions r.service r.version with
      | none => false
      | some b => b.plane == r.plane && b.runtime == r.runtime

/-- Every topology names only active service revisions. -/
def AppsCurrent (s : State) : Prop :=
  ∀ app st, s.svc.apps app = some st → ∀ r ∈ st.services, refOk s r = true

def row (x : Args) (n first rev : Nat) : AppState :=
  { app := x.app, version := x.version, manifestHash := x.manifestHash, revisions := rev
    deployedSeq := first, updatedSeq := n, services := x.services }

def after (s : State) (x : Args) (n first rev : Nat) (old : Option Nat) : State :=
  { s with
    seq := n
    svc := { s.svc with
      apps := upd s.svc.apps x.app (some (row x n first rev))
      appEvents := ⟨n, old.isSome, x.app, old, x.version⟩ :: s.svc.appEvents } }

theorem refOk_after (s : State) (x : Args) (n first rev : Nat) (old : Option Nat) (r : ServiceRef) :
    refOk (after s x n first rev old) r = refOk s r := rfl

namespace DeployApp

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.signed a) .verification
  require x.fmtOk .malformed
  let w ← view
  expectNone (w.fam.svc.apps x.app) .alreadyExists
  require (match x.precondition with | .absent => true | _ => false) .malformed
  require (x.services.all (refOk w.fam)) .policy
  let n ← expect w.fam.next .policy
  setFam (after w.fam x n n 1 none)

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.signed a = true ∧ x.fmtOk = true ∧
  w.fam.svc.apps x.app = none ∧ (match x.precondition with | .absent => true | _ => false) = true ∧
  x.services.all (refOk w.fam) = true ∧ ∃ n, w.fam.next = some n ∧
  w' = { w with fam := after w.fam x n n 1 none }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

/-- The topology is created once, at revision one, and names only active revisions. -/
theorem creates {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hc : AppsCurrent w.fam) :
    w.fam.svc.apps x.app = none ∧ w'.fam.seq = w.fam.seq + 1 ∧ AppsCurrent w'.fam ∧
      ∃ st, w'.fam.svc.apps x.app = some st ∧ st.revisions = 1 := by
  obtain ⟨_, _, _, hn, _, hr, n, hs, rfl⟩ := (ok ..).1 h
  refine ⟨hn, (State.next_eq hs).2, ?_, row x n n 1, upd_same _ _ _, rfl⟩
  intro app st hst r hm
  show refOk w.fam r = true
  by_cases e : app = x.app
  · subst e
    have : row x n n 1 = st := Option.some.inj ((upd_same _ _ _).symm.trans hst)
    subst this
    exact List.all_eq_true.1 hr r hm
  · exact hc app st ((upd_other _ _ e).symm.trans hst) r hm

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e : y.app = x.app) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, _, _, _, _, n, _, rfl⟩ := (ok ..).1 h
  have := ((ok ..).1 h2).2.2.2.1
  rw [e] at this
  exact absurd ((upd_same _ _ _).symm.trans this) (by simp)
end DeployApp

namespace UpgradeApp

/-- The signed precondition names the exact current row. -/
def exactMatches (p : Precondition) (st : AppState) : Bool :=
  match p with
  | .absent => false
  | .exact nb v h c => nb && decide (0 < c) && st.version == v && st.manifestHash == h &&
      st.revisions == c

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  requirePerm a manage
  require (x.signed a) .verification
  require x.fmtOk .malformed
  let w ← view
  let st ← expect (w.fam.svc.apps x.app) .notFound
  require (exactMatches x.precondition st) .policy
  require (st.version != x.version && st.manifestHash != x.manifestHash) .policy
  require (x.services.all (refOk w.fam)) .policy
  let n ← expect w.fam.next .policy
  let rev ← expect (addMax maxU32 st.revisions 1) .policy
  setFam (after w.fam x n st.deployedSeq rev (some st.version))

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  w.authz.holds a manage = true ∧ x.signed a = true ∧ x.fmtOk = true ∧
  ∃ st, w.fam.svc.apps x.app = some st ∧ exactMatches x.precondition st = true ∧
  (st.version != x.version) = true ∧ (st.manifestHash != x.manifestHash) = true ∧
  x.services.all (refOk w.fam) = true ∧ ∃ n, w.fam.next = some n ∧
  ∃ rev, addMax maxU32 st.revisions 1 = some rev ∧
  w' = { w with fam := after w.fam x n st.deployedSeq rev (some st.version) }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∧ x.signed a = true := ⟨((ok ..).1 h).1, ((ok ..).1 h).2.1⟩

/-- The revision count and the sequence advance by one; the deployment sequence is kept; the new
topology names only active revisions. -/
theorem advances {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) (hc : AppsCurrent w.fam) :
    ∃ st st', w.fam.svc.apps x.app = some st ∧ w'.fam.svc.apps x.app = some st' ∧
      st'.revisions = st.revisions + 1 ∧ st'.deployedSeq = st.deployedSeq ∧
      st'.version ≠ st.version ∧ w'.fam.seq = w.fam.seq + 1 ∧ AppsCurrent w'.fam := by
  obtain ⟨_, _, _, st, hst, _, hv, _, hr, n, hs, rev, hrev, rfl⟩ := (ok ..).1 h
  refine ⟨st, row x n st.deployedSeq rev, hst, upd_same _ _ _, (addMax_eq_some.1 hrev).2, rfl,
    fun e => (bne_iff_ne.1 hv) e.symm, (State.next_eq hs).2, ?_⟩
  intro app st' hst' r hm
  show refOk w.fam r = true
  by_cases e : app = x.app
  · subst e
    have : row x n st.deployedSeq rev = st' := Option.some.inj ((upd_same _ _ _).symm.trans hst')
    subst this
    exact List.all_eq_true.1 hr r hm
  · exact hc app st' ((upd_other _ _ e).symm.trans hst') r hm
end UpgradeApp

isi "iroha.instruction.v1::soracloud::DeploySoracloudAppInfra" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::DeploySoracloudAppInfra {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn admit_app_infra(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_app_infra_mutation_precondition(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_app_infra_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_app_infra_audit_event("]
  model := DeployApp.exec
  characterization := [DeployApp.ok]
  effects := [DeployApp.within]
  authority := [DeployApp.authority]
  invariant := [DeployApp.creates, DeployApp.no_replay]

isi "iroha.instruction.v1::soracloud::UpgradeSoracloudAppInfra" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::UpgradeSoracloudAppInfra {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn admit_app_infra(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn enforce_app_infra_mutation_precondition("]
  model := UpgradeApp.exec
  characterization := [UpgradeApp.ok]
  effects := [UpgradeApp.within]
  authority := [UpgradeApp.authority]
  invariant := [UpgradeApp.advances]

end Iroha.Isi.Soracloud.AppInfra
