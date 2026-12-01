import Iroha.Isi.Witness.AccountInstanceBase

/-! Success witnesses of the direct contract instance activation and deactivation (world in
`AccountInstanceBase`). Alice upgrades the running instance 100 from hash 6 to hash 7: trigger 3
and the permission over it are removed, trigger 4 is installed, the `kaizen` hook is staged and the
revision advances. Alice then (in the original world) deactivates the instance. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Account

def activationWorld : World Activation.Context := ⟨instLedger, instAuthz, instContext⟩
def instanceWorld : World Instance.State := ⟨instLedger, instAuthz, instCore⟩

theorem activate_instance_succeeds :
    (Activation.exec instEnv alice 100 1 7).succeeds activationWorld = true := by decide +kernel

def activated (v : World Activation.Context) : Bool :=
  let s := v.fam
  s.core.binding.instances 100 == some 7 &&
    (s.core.binding.bindings 100).any (fun b => b.lifecycle.active == some 7 &&
      b.lifecycle.retained == some 7 && b.lifecycle.revision == 2) &&
    s.core.artifacts.instances == [(some 5, 7)] && (s.core.triggers.ids 3).isNone &&
    s.core.triggers.ids 4 == some .byCall && s.pending 100 == some (some ⟨60, some 6, 7⟩) &&
    s.ordinal == 1 && !v.authz.holds alice runTrigger3

theorem activate_instance_effect :
    (match (Activation.exec instEnv alice 100 1 7).run activationWorld with
      | .ok ((), v) => activated v | .error _ => false) = true := by decide +kernel

theorem deactivate_instance_succeeds :
    (Instance.Deactivate.exec alice 100 1).succeeds instanceWorld = true := by decide +kernel

def deactivated (v : World Instance.State) : Bool :=
  (v.fam.binding.instances 100).isNone &&
    (v.fam.binding.bindings 100).any (fun b => b.lifecycle.active.isNone &&
      b.lifecycle.retained == some 6 && b.lifecycle.revision == 2) &&
    v.fam.artifacts.instances.isEmpty && (v.fam.triggers.ids 3).isNone &&
    !v.authz.holds alice runTrigger3

theorem deactivate_instance_effect :
    (match (Instance.Deactivate.exec alice 100 1).run instanceWorld with
      | .ok ((), v) => deactivated v | .error _ => false) = true := by decide +kernel

witness "iroha.instruction.v1::smart_contract_code::ActivateContractInstance" := activate_instance_succeeds
witness "iroha.instruction.v1::smart_contract_code::DeactivateContractInstance" :=
  deactivate_instance_succeeds

end Iroha.Isi.Witness.Account
