import Iroha.Core.Witness
import Iroha.Isi.Runtime.RetirementHalt

/-! Success witnesses of the obligation and retirement instructions, built on the worked example of
`Iroha.Isi.Runtime.RetirementHalt`: implementation 21 is disabled and retired, then an account
registers an escrow obligation over wire 100, completes it, and a contract registers one through its
authenticated frame. -/

namespace Iroha.Isi.Witness.RuntimeObligation
open Iroha.Isi.Runtime.Obligation

witness "iroha.runtime.retirement.finalize.v1" := Iroha.Isi.Runtime.Obligation.halt_retire
witness "iroha.runtime.obligation.register.v1" := Iroha.Isi.Runtime.Obligation.halt_register

/-- The obligation registered by `anyone` is completed by the same account. -/
theorem complete_succeeds : (complete anyone anyone).succeeds (haltWorld registeredState) = true := by
  decide +kernel

witness "iroha.runtime.obligation.complete.v1" := complete_succeeds

/-- A contract (id 5, subject account 9) with an active lifecycle binding registers an obligation. -/
def contractEnv : Env := { haltEnv with contractWire := 100, lifecycleAbi := 4, subjectOf := fun _ => ⟨9⟩ }

def contractState : State :=
  { haltState with
    lifecycles := fun c => if c = 5 then some ⟨⟨9⟩, none, some 3, true⟩ else none
    instances := fun c => if c = 5 then some 3 else none
    subjects := fun a => if a = ⟨9⟩ then some 5 else none
    manifests := fun k => if k = (5, 3) then some (some 3, some 4) else none }

theorem registerContract_succeeds :
    (registerContract contractEnv ⟨9⟩ (some ⟨5, ⟨9⟩⟩) haltRequest).succeeds (haltWorld contractState) = true := by
  decide +kernel

witness "iroha.runtime.obligation.contract.register.v1" / "AuthenticatedFrame" := registerContract_succeeds

end Iroha.Isi.Witness.RuntimeObligation
