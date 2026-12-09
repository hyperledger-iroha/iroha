import Iroha.Isi.SorafsPin.RepairDefect

/-!
# Repair ledger: catalog entries
-/

namespace Iroha.Isi.SorafsPin.Repair

variable {env : Env} {a : AccountId} {q : Request} {w w' : World State}

def claim (env : Env) (d : Nat) := Act.exec env (.claim d)
def renew (env : Env) (g d : Nat) := Act.exec env (.renew g d)
def complete (env : Env) (g e : Nat) := Act.exec env (.complete g e)
def failTask (env : Env) (g e : Nat) := Act.exec env (.fail g e)
def escalate (env : Env) (g : Nat) (p : Proposal) := Act.exec env (.escalate g p)

/-- The exact outcome of one action variant. -/
def Outcomes (env : Env) (x : Action) (a : AccountId) (q : Request) (w w' : World State) : Prop :=
  q.ok = true ∧ w.fam.nowMs ≠ 0 ∧ ∃ t, w.fam.tasks.get q.ticket = some t ∧
    ((used t q.key = some q.digest ∧ w' = w) ∨
     (used t q.key = none ∧ ∃ y, act env w a q t x = some y ∧ w' = { w with fam := acted w.fam q y }))

/-- What an applied action proves about its caller. -/
def Entitled (a : AccountId) (q : Request) (w w' : World State) : Prop :=
  w' = w ∨ ∃ t u, w.fam.tasks.get q.ticket = some t ∧ w'.fam.tasks.get q.ticket = some u ∧
    w.authz.holds a (worker t.report.provider) = true ∧ q.expectedRev = t.rev ∧ t.terminal = none ∧
    u.rev = t.rev + 1 ∧ ∀ k, u.terminal = some k → k.by_ = a ∧
      ∃ l, t.lease = some l ∧ l.owner = a ∧ l.gen = k.gen ∧ w.fam.nowMs < l.expires

theorem claim_ok_iff (env : Env) (d : Nat) (a : AccountId) (q : Request) (w w' : World State) :
    (claim env d a q).run w = .ok ((), w') ↔ Outcomes env (.claim d) a q w w' := Act.exec_ok_iff ..
theorem claim_within (env : Env) (d : Nat) (a : AccountId) (q : Request) :
    (claim env d a q).Within Effects.tables := Act.exec_within ..
theorem claim_authority {d : Nat} (h : (claim env d a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Entitled a q w w' := Act.authority h ok
theorem claim_preserves {d : Nat} (h : (claim env d a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Ok w'.fam := Act.preserves h ok
theorem claim_no_replay {d : Nat} {x : Action} {b : AccountId} {r : Request}
    (h : (claim env d a q).run w = .ok ((), w')) (ok : Ok w.fam) (hp : r.ticket = q.ticket)
    (hk : r.key = q.key) : ∀ v, (Act.exec env x b r).run w' = .ok ((), v) → v = w' :=
  Act.no_replay h ok hp hk
theorem claim_stranded_counterexample {d : Nat} {t : Task} (h : Stranded w.fam q.ticket t)
    (hr : Reachable env w w') (hk : used t q.key = none) :
    ¬ ∃ v, (claim env d a q).run w' = .ok ((), v) :=
  (Act.stranded_counterexample h hr).2 _ _ _ rfl hk

theorem renew_ok_iff (env : Env) (g d : Nat) (a : AccountId) (q : Request) (w w' : World State) :
    (renew env g d a q).run w = .ok ((), w') ↔ Outcomes env (.renew g d) a q w w' := Act.exec_ok_iff ..
theorem renew_within (env : Env) (g d : Nat) (a : AccountId) (q : Request) :
    (renew env g d a q).Within Effects.tables := Act.exec_within ..
theorem renew_authority {g d : Nat} (h : (renew env g d a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Entitled a q w w' := Act.authority h ok
theorem renew_preserves {g d : Nat} (h : (renew env g d a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Ok w'.fam := Act.preserves h ok
theorem renew_no_replay {g d : Nat} {x : Action} {b : AccountId} {r : Request}
    (h : (renew env g d a q).run w = .ok ((), w')) (ok : Ok w.fam) (hp : r.ticket = q.ticket)
    (hk : r.key = q.key) : ∀ v, (Act.exec env x b r).run w' = .ok ((), v) → v = w' :=
  Act.no_replay h ok hp hk
theorem renew_stranded_counterexample {g d : Nat} {t : Task} (h : Stranded w.fam q.ticket t)
    (hr : Reachable env w w') (hk : used t q.key = none) :
    ¬ ∃ v, (renew env g d a q).run w' = .ok ((), v) :=
  (Act.stranded_counterexample h hr).2 _ _ _ rfl hk

theorem complete_ok_iff (env : Env) (g e : Nat) (a : AccountId) (q : Request) (w w' : World State) :
    (complete env g e a q).run w = .ok ((), w') ↔ Outcomes env (.complete g e) a q w w' := Act.exec_ok_iff ..
theorem complete_within (env : Env) (g e : Nat) (a : AccountId) (q : Request) :
    (complete env g e a q).Within Effects.tables := Act.exec_within ..
theorem complete_authority {g e : Nat} (h : (complete env g e a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Entitled a q w w' := Act.authority h ok
theorem complete_preserves {g e : Nat} (h : (complete env g e a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Ok w'.fam := Act.preserves h ok
theorem complete_no_replay {g e : Nat} {x : Action} {b : AccountId} {r : Request}
    (h : (complete env g e a q).run w = .ok ((), w')) (ok : Ok w.fam) (hp : r.ticket = q.ticket)
    (hk : r.key = q.key) : ∀ v, (Act.exec env x b r).run w' = .ok ((), v) → v = w' :=
  Act.no_replay h ok hp hk
theorem complete_stranded_counterexample {g e : Nat} {t : Task} (h : Stranded w.fam q.ticket t)
    (hr : Reachable env w w') (hk : used t q.key = none) :
    ¬ ∃ v, (complete env g e a q).run w' = .ok ((), v) :=
  (Act.stranded_counterexample h hr).2 _ _ _ rfl hk

theorem failTask_ok_iff (env : Env) (g e : Nat) (a : AccountId) (q : Request) (w w' : World State) :
    (failTask env g e a q).run w = .ok ((), w') ↔ Outcomes env (.fail g e) a q w w' := Act.exec_ok_iff ..
theorem failTask_within (env : Env) (g e : Nat) (a : AccountId) (q : Request) :
    (failTask env g e a q).Within Effects.tables := Act.exec_within ..
theorem failTask_authority {g e : Nat} (h : (failTask env g e a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Entitled a q w w' := Act.authority h ok
theorem failTask_preserves {g e : Nat} (h : (failTask env g e a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Ok w'.fam := Act.preserves h ok
theorem failTask_no_replay {g e : Nat} {x : Action} {b : AccountId} {r : Request}
    (h : (failTask env g e a q).run w = .ok ((), w')) (ok : Ok w.fam) (hp : r.ticket = q.ticket)
    (hk : r.key = q.key) : ∀ v, (Act.exec env x b r).run w' = .ok ((), v) → v = w' :=
  Act.no_replay h ok hp hk
theorem failTask_stranded_counterexample {g e : Nat} {t : Task} (h : Stranded w.fam q.ticket t)
    (hr : Reachable env w w') (hk : used t q.key = none) :
    ¬ ∃ v, (failTask env g e a q).run w' = .ok ((), v) :=
  (Act.stranded_counterexample h hr).2 _ _ _ rfl hk

theorem escalate_ok_iff (env : Env) (g : Nat) (p : Proposal) (a : AccountId) (q : Request) (w w' : World State) :
    (escalate env g p a q).run w = .ok ((), w') ↔ Outcomes env (.escalate g p) a q w w' := Act.exec_ok_iff ..
theorem escalate_within (env : Env) (g : Nat) (p : Proposal) (a : AccountId) (q : Request) :
    (escalate env g p a q).Within Effects.tables := Act.exec_within ..
theorem escalate_authority {g : Nat} {p : Proposal} (h : (escalate env g p a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Entitled a q w w' := Act.authority h ok
theorem escalate_preserves {g : Nat} {p : Proposal} (h : (escalate env g p a q).run w = .ok ((), w')) (ok : Ok w.fam) :
    Ok w'.fam := Act.preserves h ok
theorem escalate_no_replay {g : Nat} {p : Proposal} {x : Action} {b : AccountId} {r : Request}
    (h : (escalate env g p a q).run w = .ok ((), w')) (ok : Ok w.fam) (hp : r.ticket = q.ticket)
    (hk : r.key = q.key) : ∀ v, (Act.exec env x b r).run w' = .ok ((), v) → v = w' :=
  Act.no_replay h ok hp hk
theorem escalate_stranded_counterexample {g : Nat} {p : Proposal} {t : Task} (h : Stranded w.fam q.ticket t)
    (hr : Reachable env w w') (hk : used t q.key = none) :
    ¬ ∃ v, (escalate env g p a q).run w' = .ok ((), v) :=
  (Act.stranded_counterexample h hr).2 _ _ _ rfl hk

isi "iroha.instruction.v1::sorafs::SubmitSorafsRepairTask" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::SubmitSorafsRepairTask",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn read_repair_source_binding(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn has_repair_worker_permission("]
  model := Submit.exec
  characterization := [Submit.exec_ok_iff]
  effects := [Submit.exec_within]
  authority := [Submit.authority]
  invariant := [Submit.preserves, Submit.no_replay]

isi "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Claim" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::ApplySorafsRepairTaskAction",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn repair_active_lease<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_repair_receipt_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn append_repair_receipt("]
  model := claim
  characterization := [claim_ok_iff]
  effects := [claim_within]
  authority := [claim_authority]
  invariant := [claim_preserves, claim_no_replay]
  property := [claim_stranded_counterexample]

isi "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Renew" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::ApplySorafsRepairTaskAction",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn repair_active_lease<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_repair_receipt_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn append_repair_receipt("]
  model := renew
  characterization := [renew_ok_iff]
  effects := [renew_within]
  authority := [renew_authority]
  invariant := [renew_preserves, renew_no_replay]
  property := [renew_stranded_counterexample]

isi "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Complete" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::ApplySorafsRepairTaskAction",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn repair_active_lease<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_repair_receipt_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn append_repair_receipt("]
  model := complete
  characterization := [complete_ok_iff]
  effects := [complete_within]
  authority := [complete_authority]
  invariant := [complete_preserves, complete_no_replay]
  property := [complete_stranded_counterexample]

isi "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Fail" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::ApplySorafsRepairTaskAction",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn repair_active_lease<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_repair_receipt_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn append_repair_receipt("]
  model := failTask
  characterization := [failTask_ok_iff]
  effects := [failTask_within]
  authority := [failTask_authority]
  invariant := [failTask_preserves, failTask_no_replay]
  property := [failTask_stranded_counterexample]

isi "iroha.instruction.v1::sorafs::ApplySorafsRepairTaskAction" / "Escalate" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::ApplySorafsRepairTaskAction",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn repair_active_lease<'a>(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_repair_receipt_capacity(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn append_repair_receipt("]
  model := escalate
  characterization := [escalate_ok_iff]
  effects := [escalate_within]
  authority := [escalate_authority]
  invariant := [escalate_preserves, escalate_no_replay]
  property := [escalate_stranded_counterexample]

isi "iroha.instruction.v1::sorafs::SubmitSorafsRepairAppeal" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::SubmitSorafsRepairAppeal",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_provider_owner_registered(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn append_repair_receipt("]
  model := Appeal.exec
  characterization := [Appeal.exec_ok_iff]
  effects := [Appeal.exec_within]
  authority := [Appeal.authority]
  invariant := [Appeal.preserves]

end Iroha.Isi.SorafsPin.Repair
