import Sumeragi.AvailabilityBroadcast
import Sumeragi.AvailabilityInterpolation
import Sumeragi.AvailabilityWitness
import Sumeragi.Chain
import Sumeragi.Durability
import Sumeragi.Finality
import Sumeragi.Pacemaker
import Sumeragi.Recovery
import Sumeragi.SafetyWitness
import Sumeragi.LivenessWitness
import Sumeragi.LaneSafetyWitness
import Sumeragi.LaneLiveness
import Lean

/-! Safety and conditional liveness of the Sumeragi protocol model. Building this
target also checks the transitive axiom dependencies of its theorems, including
private lemmas and concrete executions. -/

open Lean Elab Command in
run_cmd do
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
