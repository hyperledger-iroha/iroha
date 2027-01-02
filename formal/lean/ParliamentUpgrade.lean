import ParliamentUpgrade.BootstrapRefinement
import ParliamentUpgrade.CorpusClosure
import ParliamentUpgrade.ChildAdminRefinement
import ParliamentUpgrade.GovernedProgress
import ParliamentUpgrade.WorklistIdentity
import ParliamentUpgrade.Examples
import ParliamentUpgrade.Economics
import ParliamentUpgrade.EconomicRoll
import ParliamentUpgrade.EconomicParticipation
import ParliamentUpgrade.PlantService
import ParliamentUpgrade.ParliamentSupport
import ParliamentUpgrade.Publication
import ParliamentUpgrade.ReceiptCustody
import ParliamentUpgrade.UpgradeHistory
import ParliamentUpgrade.ObligationRefinement
import Lean

/-! SORA Parliament decisions, runtime enactment and activation. Audit the transitive
axiom dependencies of every theorem in the imported proof modules. -/

open Lean Elab Command in
run_cmd do
  let env ← getEnv
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for mod in env.header.modules, data in env.header.moduleData do
    unless `ParliamentUpgrade |>.isPrefixOf mod.module do continue
    for info in data.constants do
      if info.isAxiom then throwError "unexpected axiom in ParliamentUpgrade: {info.name}"
      unless info.isTheorem do continue
      for ax in ← liftCoreM (collectAxioms info.name) do
        unless allowed.contains ax do
          throwError "{info.name} depends on unapproved axiom {ax}"
