import Fastpq.RootTables
import Fastpq.StripeTransform
import Fastpq.FieldBasis
import Fastpq.HonestVerifier
import Fastpq.Geometry
import Fastpq.Quotient
import Fastpq.QuerySampler
import Fastpq.Security.Verifier
import Fastpq.Security.ZeroKnowledge
import Fastpq.Security.ConcreteExecution
import Fastpq.Security.DeepClassical
import Fastpq.Security.MaskLawEndpoint
import Fastpq.Security.PurifiedReplay
import Fastpq.Security.RawSwitch
import Fastpq.Security.WalkRefinement
import Fastpq.Security.DeepReader
import Fastpq.Security.RawSwap
import Fastpq.Security.RawTargets
import Fastpq.Security.VerifierLog
import Fastpq.Security.RawSequence
import Fastpq.Examples
import Lean

/-! Source-reviewed FASTPQ algebra, challenge sampling, conditional security
reductions, bundle safety and worker progress. Audit every imported FASTPQ
theorem and its transitive dependencies. -/

open Lean Elab Command in
run_cmd do
  let env ← getEnv
  let allowed := [``propext, ``Classical.choice, ``Quot.sound]
  for mod in env.header.modules, data in env.header.moduleData do
    unless `Fastpq |>.isPrefixOf mod.module do continue
    for info in data.constants do
      if info.isAxiom then throwError "unexpected axiom in Fastpq: {info.name}"
      unless info.isTheorem do continue
      for ax in ← liftCoreM (collectAxioms info.name) do
        unless allowed.contains ax do
          throwError "{info.name} depends on unapproved axiom {ax}"
