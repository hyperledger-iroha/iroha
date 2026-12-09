import Iroha.Core.Witness
import Iroha.Isi.Runtime.TriggerReach
import Iroha.Isi.Runtime.MultisigCurrent
import Iroha.Isi.Runtime.ContainmentOverlap

/-! Success witnesses of the trigger registrations (C10 and current-binding), of the current-binding
multisig proposal and of the emergency containment (taken from the worked example of
`Iroha.Isi.Runtime.ContainmentOverlap`). -/

namespace Iroha.Isi.Witness.RuntimeTrigger
open Iroha.Isi.Runtime
open Iroha.Isi.Runtime.Obligation (Selection)

witness "iroha.runtime.contain.v1" := Iroha.Isi.Runtime.Containment.run1

def emptyLedger : Ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩
def emptyAuthz : Authz := ⟨fun _ => [], fun _ => [], fun _ => none⟩

def selection : Selection := ⟨0, 1, 2, [], [9], [], []⟩

/-! ## Triggers -/

section Triggers
open Triggers

def env : Env :=
  ⟨fun _ => some true, fun _ _ => true, fun _ _ => false, fun _ _ _ _ => true, fun _ _ => true,
    fun _ => some 7, fun _ _ _ _ _ => some 1⟩

/-- A pipeline trigger of account 3 that runs forever and is deterministic. -/
def action : Action :=
  ⟨1, ⟨3⟩, some 5, .pipeline, 0, none, false, true, true, some none, 0, [], none, false, true, 0⟩

def state : State :=
  ⟨10, 1000, selection, selection, fun _ => none, false, 1, 100, 100, 10, some (4, 4), [],
    fun _ _ => true, fun _ => none, fun _ => none, fun _ => none, fun _ => false, fun _ => none, 0,
    fun _ => none, fun _ => none, fun _ => 0, fun _ => none, false, 9⟩

theorem c10_succeeds : (registerC10 env [] ⟨3⟩ action).succeeds ⟨emptyLedger, emptyAuthz, state⟩ = true := by
  decide +kernel

witness "iroha.trigger.c10.register.v1" := c10_succeeds

theorem current_succeeds :
    (registerCurrent env [] ⟨3⟩ action).succeeds ⟨emptyLedger, emptyAuthz, state⟩ = true := by
  decide +kernel

witness "iroha.runtime.consent.trigger.current.v1" := current_succeeds

end Triggers

/-! ## Multisig proposal -/

section Multisig
open MultisigCurrent

def multisigEnv : Env :=
  ⟨fun _ => some true, fun _ => true, fun _ _ n => n, id, fun _ _ => ⟨0⟩, fun _ _ => true, fun _ => true⟩

/-- Account 5 is a multisig of member 1 with a lifetime of 100. -/
def multisigState : State :=
  ⟨1, 1000, selection, selection, fun _ => none,
    fun a => if a = ⟨5⟩ then some ⟨[⟨1⟩], true, 100, none⟩ else none,
    fun _ => none, fun _ => none, fun _ => none⟩

theorem propose_succeeds :
    (propose multisigEnv ⟨1⟩ ⟨⟨5⟩, 1, 9, none⟩).succeeds ⟨emptyLedger, emptyAuthz, multisigState⟩ = true := by
  decide +kernel

witness "iroha.runtime.consent.multisig.current.v1" := propose_succeeds

end Multisig

end Iroha.Isi.Witness.RuntimeTrigger
