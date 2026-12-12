import Sumeragi.CompiledWantedProgram

namespace Sumeragi.CompiledWanted

private theorem funded_eq (pool : Nat) (owner : Option Nat) :
    funded pool owner = (owner == some pool) := by
  cases owner <;> rfl

/-- For any projected available body and live want table, the compiled guard
returns exactly the hash used for the lookup if every admission check passes.
The hash, full configuration equality, charged storage identity and the
ready-slot lookup have their production primitive interpretations. -/
theorem key_eq (a : DelayedApply.Authority) (w : DelayedApply.Wants) (p : KuraAppend.Body) :
    key a w p = if DelayedApply.accepts a w p then some p.header.hash else none := by
  cases want : w p.header.hash with
  | none => simp [key, DelayedApply.accepts, want]
  | some height =>
    cases config : a.config height with
    | none => simp [key, DelayedApply.accepts, want, config, funded_eq]
    | some cfg =>
      by_cases h : p.header.height = height <;>
        by_cases frame : p.availabilityPool = some a.pool <;>
        by_cases payload : p.payloadPool = some a.pool <;>
        by_cases inst : p.source.instanceId = a.instanceId <;>
        by_cases eqCfg : p.source.config = cfg <;>
        simp_all [key, DelayedApply.accepts, funded_eq] <;> grind

end Sumeragi.CompiledWanted
