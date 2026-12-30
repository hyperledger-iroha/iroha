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

/-- Both signed manifest forms must meet the current ceiling. The older artifact's
interface still participates in compatibility checking when its trace is now too long. -/
theorem activation_rechecks_replacement_trace_ceiling :
    let accepts := fun (governed : Bool) (ceiling : Nat) =>
      let verify := {instArtifacts.verify with
        artifact := fun _ _ b =>
          (verifyByte b).map (fun v => {v with zk := true, cycles := if v.hash == 6 then 1200 else 1000})}
      let a := {instArtifacts with verify, cycleCeiling := ceiling}
      let artifacts := if governed then {a with
        manifests := Code.put a.manifests art none
        c10Manifests := Code.put a.c10Manifests art (a.manifests art)
        c10Hosts := Code.put a.c10Hosts art (some codeRuntime.c10HostId)} else a
      let core := {instCore with artifacts}
      (Activation.exec instEnv alice 100 1 7).succeeds
        {activationWorld with fam := {instContext with core}}
    accepts false 1000 = true ∧ accepts false 999 = false ∧
      accepts true 1000 = true ∧ accepts true 999 = false := by decide +kernel

/-- Closing the code wire prevents activation. Closing only the trigger wire affects
the upgrade exactly when the replacement declares a trigger. -/
example :
    let accepts := fun (closed : Nat) (hasTrigger : Bool) =>
      let selection := {codeRuntime.selection with restrictions := [⟨closed, .disabled, 5⟩]}
      let artifacts := {instArtifacts with
        runtime := {codeRuntime with selection}
        manifests := Code.put instArtifacts.manifests art none
        c10Manifests := Code.put instArtifacts.c10Manifests art (instArtifacts.manifests art)
        c10Hosts := Code.put instArtifacts.c10Hosts art (some codeRuntime.c10HostId)}
      let core := {instCore with artifacts, descriptors := fun c =>
        if !hasTrigger && c.codeHash == some 7 then [] else instCore.descriptors c}
      (Activation.exec instEnv alice 100 1 7).succeeds
        {activationWorld with fam := {instContext with core}}
    accepts 10 false = false ∧ accepts 13 true = false ∧
    accepts 13 false = true ∧ accepts 99 true = true := by decide +kernel

/-- An unknown ABI fails authentication even when the replacement is valid. -/
theorem upgrade_rejects_unverified_predecessor :
    let verify := {instArtifacts.verify with
      advertisedHash := fun b => if b = [6] then some 99 else some 1}
    let core := {instCore with artifacts := {instArtifacts with verify}}
    (match Activation.upgrade {instContext with core} 100 6 7 with
      | .error .verification => true
      | _ => false) = true := by decide +kernel

/-- Only an existing predecessor with an exact retired stamp is exempt from
the interface comparison. A missing predecessor or invalid successor still fails. -/
theorem retired_predecessor_requires_verified_replacement :
    let accepts := fun (stored valid : Bool) =>
      let verify := {instArtifacts.verify with
        advertisedHash := fun b => if b == [7] && valid then some 1 else some 99}
      let bytes := if stored then some retiredProgram else none
      let artifacts := {instArtifacts with verify, code := Code.put instArtifacts.code ⟨5, 6⟩ bytes}
      let core := {instCore with artifacts}
      (Activation.upgrade {instContext with core} 100 6 7).isOk
    accepts true true = true ∧ accepts true false = false ∧ accepts false true = false := by
  decide +kernel

/-- Only a stored, recognized retired header can skip predecessor admission.
The replacement must authenticate even when no schema comparison is possible. -/
theorem retired_predecessor_requires_admitted_replacement :
    let stamp := Activation.retiredStamps.head!
    let header : Code.Bytes := [0x49, 0x56, 0x4d, 0] ++ List.replicate (stamp.1 - 37) 0
    let retired := header ++ (1 :: stamp.2)
    let accepts := fun (prior : Option Code.Bytes) (next : Code.Bytes) =>
      let artifacts := {instArtifacts with code := fun k =>
        if k.hash == 6 then prior else some next}
      let core := {instCore with artifacts}
      match Activation.upgrade {instContext with core} 100 6 7 with
      | .ok () => true
      | .error _ => false
    accepts (some retired) [7] = true ∧ accepts (some retired) [8] = false ∧
    accepts (some (header ++ (2 :: stamp.2))) [7] = false ∧ accepts none [7] = false := by
  decide +kernel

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
