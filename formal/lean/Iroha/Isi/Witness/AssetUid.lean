import Iroha.Isi.Witness.AssetNumBase
import Iroha.Isi.Asset.UidEnrollment

/-! Success witnesses of the four UID configuration instructions. Alice owns the global
definition 10. The policy installs a first-revision policy with alice as member, the system
registration enrols bob, the reader grant installs a first-revision enabled reader for a contract
whose subject is alice, and activation reconciles alice's balance (she is a policy member). -/

namespace Iroha.Isi.Witness.Asset
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Uid

def uidPolicy : Uid.Policy := ⟨def1, 7, 1, [alice], by decide, none, .utc, none, none⟩

def uidBase : Uid.State :=
  {uid0 with
    encPolicy := fun _ => true, encBinding := fun _ => true, encSystem := fun _ => true,
    encReader := fun _ => true, encEnrollment := fun _ => true}

def uidWorld : World Uid.State := ⟨ledger0, emptyAuthz, uidBase⟩

theorem uid_policy_succeeds : (SetPolicy.exec alice uidPolicy).succeeds uidWorld = true := by
  decide +kernel

theorem uid_system_succeeds :
    (SetSystem.exec alice ⟨def1, bob, 1, true⟩).succeeds uidWorld = true := by decide +kernel

def readerWorld : World Uid.State :=
  {uidWorld with fam := {uidBase with
    contractInstances := fun c => c = ⟨9⟩, contractSubjects := fun a => if a = alice then some ⟨9⟩ else none}}

theorem uid_reader_succeeds :
    (SetReader.exec alice ⟨def1, ⟨9⟩, 1, true⟩).succeeds readerWorld = true := by decide +kernel

/-- Alice already belongs to policy 7 of definition 10 and holds a positive balance. -/
def enrolledWorld : World Uid.State :=
  {uidWorld with fam := {uidBase with
    policies := fun k => if k = (def1, 7) then .stored uidPolicy else .absent,
    bindings := fun k => if k = (def1, alice) then .stored ⟨def1, alice, 7⟩ else .absent,
    assetKeys := fun d => if d = def1 then [⟨alice, def1, .global⟩] else []}}

theorem uid_activate_succeeds : (Activate.exec alice def1).succeeds enrolledWorld = true := by
  decide +kernel

/-! ### Staking custody -/

/-- Bob holds an enabled system row at revision 1 and `custody` names the staking accounts. -/
def custodyWorld (governed : Bool) (custody : StakingCustody) : World Uid.State :=
  {uidWorld with fam := {uidBase with
    systems := fun k => if k = (def1, bob) then .stored ⟨def1, bob, 1, true⟩ else .absent,
    enrollments := fun d => if governed && d = def1 then .stored ⟨def1, 5⟩ else .absent,
    staking := custody}}

/-- Under enrollment, the slash sink of the pending policy and an escrow with bonded stake cannot be
disabled. Each part of the condition matters: a later enabled row, an empty bucket, another
currency and an asset without enrollment are all admitted. -/
theorem uid_system_custody_stays :
    let set := fun (on : Bool) (w : World Uid.State) => (SetSystem.exec alice ⟨def1, bob, 2, on⟩).succeeds w
    let sink := fun (d : AssetDefId) => (⟨none, some ⟨d, alice, bob⟩, []⟩ : StakingCustody)
    let bonded := fun (q : Nat) => (⟨none, none, [(⟨bob, def1, .global⟩, q)]⟩ : StakingCustody)
    set false (custodyWorld true (sink def1)) = false ∧ set false (custodyWorld true (bonded 5)) = false ∧
    set true (custodyWorld true (sink def1)) = true ∧ set false (custodyWorld true (bonded 0)) = true ∧
    set false (custodyWorld true (sink ⟨11⟩)) = true ∧ set false (custodyWorld false (sink def1)) = true := by
  decide +kernel

/-- Activation needs an enabled enrollment for the escrow and the slash sink: alice is a policy
member and bob has no row. -/
theorem uid_activate_custody_enrolled :
    let activate := fun (escrow sink : AccountId) => (Activate.exec alice def1).succeeds
      {enrolledWorld with fam := {enrolledWorld.fam with staking := ⟨some ⟨def1, escrow, sink⟩, none, []⟩}}
    activate alice alice = true ∧ activate alice bob = false ∧ activate bob alice = false := by
  decide +kernel

witness "iroha.asset.uid.policy.set.v1" := uid_policy_succeeds
witness "iroha.asset.uid.system.set.v1" := uid_system_succeeds
witness "iroha.asset.uid.policy.reader.set.v1" := uid_reader_succeeds
witness "iroha.asset.uid.enrollment.activate.v1" := uid_activate_succeeds

end Iroha.Isi.Witness.Asset
