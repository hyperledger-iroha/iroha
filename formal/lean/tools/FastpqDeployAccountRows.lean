import FastpqDeployPlanKeys
import Iroha.Isi.Registry.AccountFrame

/-! One current account map supplies existence, the primary alias and the UAID.
The reverse index and UAID rosters remain separate inputs in native iteration
order. A fresh row has neither primary alias nor UAID. Success of the optional
fee program cannot change the set of accounts, even if it moves or burns assets.

This projection uses normally returning map operations. It does not model
journal allocation, event emission or rollback of a failed role assignment. -/

-- Rust: crates/iroha_core/src/state.rs::fn account<'a>(&'a self, id: &'a AccountId)
-- Rust: crates/iroha_core/src/state.rs::fn accounts_for_subject_iter<'a>(
-- Rust: crates/iroha_data_model/src/account.rs::pub fn subject_id(&self) -> Self
-- Rust: crates/iroha_data_model/src/account.rs::impl IntoKeyValue for Account
-- Rust: crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn resolve_existing_account_for_subject(
-- Rust: crates/iroha_core/src/smartcontracts/isi/account_admission.rs::fn create_implicit_account(
-- Rust: crates/iroha_core/src/smartcontracts/isi/account_admission.rs::pub(super) fn ensure_receiving_account(
-- Rust: crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(crate) fn unique_account_dataspace_hint(
-- Rust: crates/iroha_core/src/nexus/space_directory.rs::pub struct UaidDataspaceBindings {
namespace Fastpq.Security.DeployAccountRows
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric
open DeployPlanKeys (Words Width)
set_option maxHeartbeats 650000
set_option maxRecDepth 8192

structure Row where
  label : Option (String × Option String × UInt64)
  uid : Option Nat
  deriving DecidableEq

abbrev Rows := AccountId → Option Row

def primary (rows : Rows) (a : AccountId) := (rows a).bind Row.label
def identity (rows : Rows) (a : AccountId) := (rows a).bind Row.uid

/-- The secondary lookup runs only on a miss. Its subject is identical to
the original key, hence the second lookup yields an empty iterator. -/
def project (w : W) (u : Words) (rows : Rows) : W :=
  let ledger := {w.ledger with account := fun a => (rows a).isSome}
  let routing := {w.fam.routing with uaid := identity rows}
  let fam := {w.fam with sameSubject := fun _ => [], routing := routing}
  DeployPlanKeys.install {w with ledger := ledger, fam := fam} {u with primary := primary rows}

theorem width (w u rows x) : Width (project w u rows) x := DeployPlanKeys.typed _ _ _

theorem subject (w u rows a) :
    existingSubject (project w u rows) a =
      if (rows a).isSome then .ok a else .error .notFound := by
  unfold existingSubject
  rfl

def alias (x : String × Option String × UInt64) : Routing.Alias :=
  ⟨x.1,x.2.1,⟨x.2.2.toNat⟩⟩

theorem reads (w u rows a) :
    let v := project w u rows
    v.ledger.account a = (rows a).isSome ∧
    v.fam.routing.primaryAlias a = (primary rows a).map alias ∧
    v.fam.routing.uaid a = identity rows a ∧
    v.fam.routing.indexedAliases a = (u.indexed a).map alias ∧
    ∀ uid, v.fam.routing.uaidBindings uid =
      (u.bindings uid).map fun p => (⟨p.1.toNat⟩,p.2) :=
  ⟨rfl,rfl,rfl,rfl,fun _ => rfl⟩

/-- Preserve an existing row, including any label and identity. An implicit
insertion changes only the missing destination in the account map. -/
def after (rows : Rows) (d : AccountId) : Rows :=
  if (rows d).isSome then rows
  else fun a => if a = d then some ⟨none,none⟩ else rows a

theorem row (rows : Rows) (d a : AccountId) :
    after rows d a = if a = d then some ((rows d).getD ⟨none,none⟩) else rows a := by
  cases h : rows d <;> by_cases eq : a = d <;> simp [after,h,eq]

theorem present (rows : Rows) (d a : AccountId) :
    (after rows d a).isSome = if a = d then true else (rows a).isSome := by
  rw [row]
  split <;> rfl

theorem unchanged (rows : Rows) (d : AccountId) :
    primary (after rows d) = primary rows ∧ identity (after rows d) = identity rows := by
  constructor <;> funext a <;> (first | unfold primary | unfold identity) <;> rw [row] <;> split
  all_goals first | rfl | subst a; cases rows d <;> rfl

theorem routing (w u rows d) :
    (project w u (after rows d)).fam.routing = (project w u rows).fam.routing := by
  obtain ⟨labels,ids⟩ := unchanged rows d
  simp only [project,DeployPlanKeys.install,labels,ids]

theorem feeAccounts {a d f w m} (ok : Admission.feeResult (charge a d) f w m) :
    m.ledger.account = w.ledger.account := by
  cases f with
  | none => change m = w at ok; rw [ok]
  | some f =>
    exact Iroha.Isi.Registry.AccountFrame.accounts (charge_within chargeClass rfl rfl rfl a d f)
      rfl ok

theorem accounts {v a dst quantity m}
    (ok : (ordinaryReceive a dst quantity).run v = .ok ((),m)) :
    m.ledger.account = fun b => if b = dst.account then true else v.ledger.account b := by
  unfold ordinaryReceive admit at ok
  rw [Admission.exec_ok_iff] at ok
  split at ok
  · rename_i yes
    rw [ok]
    funext b
    split
    · next eq => rw [eq,yes]
    · rfl
  · obtain ⟨p,z,_,fee,_,rfl⟩ := ok
    change (fun b => if b = dst.account then true else z.ledger.account b) = _
    rw [feeAccounts fee]

/-- The call can start after installing executor metadata. Only the account
predicate and the routing views have to match the projection. -/
theorem receiveFrom {w u rows v a dst quantity m}
    (acc : v.ledger.account = (project w u rows).ledger.account)
    (route : v.fam.routing = (project w u rows).fam.routing)
    (ok : (ordinaryReceive a dst quantity).run v = .ok ((),m)) :
    m.ledger.account = (project w u (after rows dst.account)).ledger.account ∧
    m.fam.routing = (project w u (after rows dst.account)).fam.routing := by
  refine ⟨?_,(DeployPlanKeys.receive ok).trans (route.trans (routing ..).symm)⟩
  rw [accounts ok,acc]
  funext b
  exact (present rows dst.account b).symm

theorem receive {w u rows a dst quantity m}
    (ok : (ordinaryReceive a dst quantity).run (project w u rows) = .ok ((),m)) :
    m.ledger.account = (project w u (after rows dst.account)).ledger.account ∧
    m.fam.routing = (project w u (after rows dst.account)).fam.routing :=
  receiveFrom rfl rfl ok

#print axioms width
#print axioms subject
#print axioms reads
#print axioms row
#print axioms present
#print axioms unchanged
#print axioms routing
#print axioms feeAccounts
#print axioms accounts
#print axioms receiveFrom
#print axioms receive

end Fastpq.Security.DeployAccountRows
