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
  ⟨fun _ => some true, fun _ _ => true, fun _ _ => false, fun _ _ => true, fun _ _ => true,
    fun _ => some 7, fun _ _ _ _ _ => some 1, [2], 3, [11]⟩

/-- Wire 3 binds interface 10 to native implementation 11. The host stays active at 9. -/
def triggerSelection : Selection :=
  {selection with active := [9, 10, 11], bindings := [⟨3, 10, 11⟩]}

/-- A pipeline trigger of account 3 that runs forever and is deterministic. -/
def action : Action :=
  ⟨1, ⟨3⟩, some 5, .pipeline, 0, none, false, true, true, some none, 0, [], none, false, true, 0⟩

def state : State :=
  ⟨10, 1000, triggerSelection, triggerSelection, fun _ => none, false, 1, 100, 10, some (4, 4), .absent, [],
    fun _ _ => true, fun _ => none, fun _ => none, fun _ => none, fun _ => false, fun _ => none, 0,
    fun _ => none, fun _ => none, fun _ => 0, fun _ => none, false⟩

theorem c10_succeeds : (registerC10 env [] ⟨3⟩ action).succeeds ⟨emptyLedger, emptyAuthz, state⟩ = true := by
  decide +kernel

witness "iroha.trigger.c10.register.v1" := c10_succeeds

/-- The executing selection must authorize this exact wire, even if the canonical
selection authorizes registration and the ordinary host remains active. -/
theorem c10_requires_service_and_trigger_binding :
    let accepts := fun (s : Selection) => (registerC10 env [] ⟨3⟩ action).succeeds
      ⟨emptyLedger, emptyAuthz, {state with executing := s}⟩
    accepts {triggerSelection with services := 4} = false ∧
    accepts {triggerSelection with bindings := []} = false ∧
    accepts {triggerSelection with bindings := [⟨4, 10, 11⟩]} = false ∧
    accepts {triggerSelection with bindings := [⟨3, 10, 12⟩]} = false := by decide +kernel

/-- At height 10, restrictions on either side of the binding can refuse new work. -/
theorem c10_checks_effective_restrictions :
    let accepts := fun (d : Nat) (r : Obligation.Restriction) =>
      (registerC10 env [] ⟨3⟩ action).succeeds
        ⟨emptyLedger, emptyAuthz, {state with executing.restrictions := [(d, r)]}⟩
    accepts 10 ⟨.closed, 10⟩ = false ∧ accepts 11 ⟨.completionOnly, 10⟩ = false ∧
    accepts 11 ⟨.disabled, 9⟩ = false ∧ accepts 10 ⟨.closed, 11⟩ = true ∧
    accepts 11 ⟨.deprecated, 10⟩ = true := by decide +kernel

theorem current_succeeds :
    (registerCurrent env [] ⟨3⟩ action).succeeds ⟨emptyLedger, emptyAuthz, state⟩ = true := by
  decide +kernel

witness "iroha.runtime.consent.trigger.current.v1" := current_succeeds

/-- At height ten both instructions ask a committed list about the submitting account. -/
theorem registration_list :
    let c10 := fun (p : Registry.TriggerPolicy.Registrars) =>
      (registerC10 env [] ⟨3⟩ action).succeeds ⟨emptyLedger, emptyAuthz, {state with registrars := p}⟩
    let current := fun (p : Registry.TriggerPolicy.Registrars) =>
      (registerCurrent env [] ⟨3⟩ action).succeeds ⟨emptyLedger, emptyAuthz, {state with registrars := p}⟩
    c10 (.listed [⟨3⟩]) = true ∧ c10 (.listed [⟨4⟩]) = false ∧ c10 (.listed []) = false ∧
    c10 .unreadable = false ∧ current (.listed [⟨3⟩]) = true ∧ current (.listed [⟨4⟩]) = false ∧
    current (.listed []) = false ∧ current .unreadable = false := by decide +kernel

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
    fun _ => none, fun _ => none, fun _ => none, fun _ => false⟩

theorem propose_succeeds :
    (propose multisigEnv ⟨1⟩ ⟨⟨5⟩, 1, 9, none⟩).succeeds ⟨emptyLedger, emptyAuthz, multisigState⟩ = true := by
  decide +kernel

/-- The same proposal is refused when the checkpoint reserved its occurrence. -/
theorem propose_reserved_refused :
    (propose multisigEnv ⟨1⟩ ⟨⟨5⟩, 1, 9, none⟩).succeeds
      ⟨emptyLedger, emptyAuthz, {multisigState with reserved := fun i => i == 1}⟩ = false := by
  decide +kernel

witness "iroha.runtime.consent.multisig.current.v1" := propose_succeeds

end Multisig

end Iroha.Isi.Witness.RuntimeTrigger
