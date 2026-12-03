import Lean

/-! Axiom checks shared by the Sumeragi and signed availability proof targets. -/
namespace Sumeragi
open Lean Elab Command

/-- Check all imported Sumeragi theorems, including private lemmas and their
transitive dependencies. -/
def auditImportedProofs : CommandElabM Unit := do
  let env ← getEnv
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for mod in env.header.modules, data in env.header.moduleData do
    unless `Sumeragi |>.isPrefixOf mod.module do continue
    for info in data.constants do
      if info.isAxiom then throwError "unexpected axiom in Sumeragi: {info.name}"
      unless info.isTheorem do continue
      for ax in ← liftCoreM (collectAxioms info.name) do
        unless allowed.contains ax do
          throwError "{info.name} depends on unapproved axiom {ax}"

end Sumeragi
