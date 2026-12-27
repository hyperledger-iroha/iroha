import Amx.RelayReservation
import Amx.RelayHistory
import Amx.RelayHistoricalHandoff
import Amx.RelayRestartWindow
import Amx.RelayExpiry
import Amx.RestoredDecision
import Amx.HandoffSettlement
import Amx.Examples
import Amx.Voting
import Lean

/-! Native AMX coordinator, participant and handoff safety and conditional progress. Check
the full transitive axiom dependencies of each theorem, including its imported ISI proofs. -/

open Lean Elab Command in
run_cmd do
  let env ← getEnv
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for mod in env.header.modules, data in env.header.moduleData do
    unless `Amx |>.isPrefixOf mod.module do continue
    for info in data.constants do
      if info.isAxiom then throwError "unexpected axiom in AMX: {info.name}"
      unless info.isTheorem do continue
      for ax in ← liftCoreM (collectAxioms info.name) do
        unless allowed.contains ax do
          throwError "{info.name} depends on unapproved axiom {ax}"
