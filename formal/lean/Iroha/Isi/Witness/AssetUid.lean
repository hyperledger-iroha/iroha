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

witness "iroha.asset.uid.policy.set.v1" := uid_policy_succeeds
witness "iroha.asset.uid.system.set.v1" := uid_system_succeeds
witness "iroha.asset.uid.policy.reader.set.v1" := uid_reader_succeeds
witness "iroha.asset.uid.enrollment.activate.v1" := uid_activate_succeeds

end Iroha.Isi.Witness.Asset
