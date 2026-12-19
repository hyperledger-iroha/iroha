import Iroha.Isi.Witness.AccountInstanceBase
import Iroha.Isi.Account.CodeDeploy

/-! Success witness of the atomic direct deployment (world in `AccountInstanceBase`): alice, at
deployment nonce 3, deploys hash 7 to the derived address 200 under the alias `vault::dsp`, whose
live target is her running instance 100. After genesis and without a registration crypto policy,
deployment creates the new address’s protocol subject,
the alias is released, instance 100 is suspended, the new instance is activated with its trigger
and its pending `hajimari`, the alias is bound to it and the nonce advances. -/

namespace Iroha.Isi.Witness.Account
open Iroha Iroha.Isi.Registry Iroha.Isi.Account Iroha.Isi.Account.Deploy

def readNonce (s : String) : Option Nat := some (Nat.ofDigitChars 10 s.toList 0)

theorem readNonce_toString (n : Nat) : readNonce (toString n) = some n := by simp [readNonce]

/-- Alice's nonce 3 in data space 5 derives address 200; nonces are decimal strings. -/
def deployEnv : Deploy.Environment :=
  ⟨instEnv, fun _ who n id => if who = alice ∧ n = 3 ∧ id = ⟨5⟩ then some 200 else none, readNonce,
    fun n _ => readNonce_toString n⟩

def emptyDeploy : Deploy.State := by fill_state

def deployRegistry : LifecycleAccount.State :=
  {emptyDeploy.registry with
    context := ⟨5, 3, none⟩, initialGenesis := false, beforePolicy := none,
    accountClass := fun a => if a = alice then .singleKey (some 0) else .protocol,
    details := fun a =>
      if a = alice then some ⟨alice, [("contract_deploy_nonce", "3")], none, []⟩ else none}

/-- One other namespace is protected. -/
def deployState : Deploy.State :=
  {emptyDeploy with
    activation := instContext, registry := deployRegistry,
    wallet := {emptyDeploy.wallet with wallets := fun _ => .ok none}, namespaces := some (some ["apps"])}

def deployWorld : World Deploy.State := ⟨instLedger, instAuthz, deployState⟩

def deployInput : Deploy.Input := ⟨3, 200, 7, vault, some 1000, some 100⟩

theorem commit_deployment_succeeds :
    (Deploy.exec deployEnv alice deployInput).succeeds deployWorld = true := by decide +kernel

def deployed (v : World Deploy.State) : Bool :=
  let s := v.fam.activation
  v.ledger.account instNext && (v.fam.registry.directory instNext).isSome &&
    (v.fam.registry.details instNext).any (fun row =>
      row.account == instNext && row.metadata.isEmpty && row.uaid.isNone && row.opaqueIds.isEmpty) &&
    (s.core.binding.instances 100).isNone &&
    s.core.binding.instances 200 == some 7 && s.aliases.aliases vault == some 200 &&
    (s.aliases.bindings 100).isNone && (s.aliases.bindings 200).any (·.name == vault) &&
    s.subjectAddresses instNext == some 200 && s.core.artifacts.instances == [(some 5, 7)] &&
    (s.core.triggers.ids 3).isNone && s.core.triggers.ids 4 == some .byCall &&
    s.pending 200 == some (some ⟨60, none, 7⟩) &&
    (match Deploy.nonce deployEnv v.fam alice with | .ok n => n == 4 | .error _ => false) &&
    !v.authz.holds alice runTrigger3

theorem commit_deployment_effect :
    (match (Deploy.exec deployEnv alice deployInput).run deployWorld with
      | .ok ((), v) => deployed v | .error _ => false) = true := by decide +kernel

/-- Even with a readable policy the public registration cannot create this subject. -/
theorem public_protocol_registration_refused :
    (LifecycleAccount.execBare alice instNext []).succeeds
      ⟨instLedger,instAuthz,{deployRegistry with beforePolicy := some [0]}⟩ = false := by decide +kernel

/-- A retained binding whose account disappeared cannot be repaired by redeployment. -/
theorem missing_retained_subject_refused :
    (let w := {deployWorld with ledger := {instLedger with account := fun a => a = alice}}
     (Activation.fetchSubject (project activationLens w) 100).isOk) = false := by decide +kernel

theorem retained_hash_mismatch_refused :
    (let w := {deployWorld with fam.activation.core.binding.instances := fun _ => none}
     (Activation.fetchSubject (project activationLens w) 100).isOk) = false := by decide +kernel

/-- A consistent but inactive binding can reactivate, never redeploy. -/
def inactiveWorld : World Deploy.State :=
  let b : Contract.Binding := ⟨instSubject,{running with active := none}⟩
  let binding := {Contract.write instBinding 100 b with instances := fun _ => none}
  {deployWorld with fam.activation.core.binding := binding}

theorem inactive_binding_cannot_be_replaced :
    (Deploy.setup inactiveWorld alice 100).isOk = false := by decide +kernel

theorem inactive_binding_remains_available_for_activation :
    (Activation.pinSubject (project activationLens inactiveWorld) 100).isOk = true := by decide +kernel

theorem reverse_collision_refused_before_creation :
    (let w := {deployWorld with fam.activation.subjectAddresses := fun _ => some 100}
     (Deploy.setup w alice 200).isOk) = false := by decide +kernel

theorem reserved_subject_refused :
    (Deploy.restore 200).succeeds
      {deployWorld with fam.registry.sccpEscrows := [instNext]} = false := by decide +kernel

theorem retired_subject_refused :
    (Deploy.restore 200).succeeds
      {deployWorld with fam.registry.retiredRetail := fun a => a = instNext} = false := by decide +kernel

witness "iroha.instruction.v1::smart_contract_code::CommitContractDeployment" :=
  commit_deployment_succeeds

end Iroha.Isi.Witness.Account
