import Fastpq.RootTables
import Fastpq.StripeTransform
import Fastpq.FieldBasis
import Fastpq.HonestVerifier
import Fastpq.Geometry
import Fastpq.Quotient
import Fastpq.QuerySampler
import Fastpq.Security.MirChecked
import Fastpq.Security.ExecutionPath
import Fastpq.Security.AdmittedGame
import Fastpq.Security.SignedWire
import Fastpq.Security.Payment
import Fastpq.Security.ReturnedPayment
import Fastpq.Security.SymbolNames
import Fastpq.Security.BooleanReplies
import Fastpq.Security.ByteVerifier
import Fastpq.Security.CompiledVerifier
import Fastpq.Security.Implementation
import Fastpq.Security.NoritoScopeOrder
import Fastpq.Security.ObserverRouting
import Fastpq.Security.ConcreteExecution
import Fastpq.Security.DeepGame
import Fastpq.Security.EntropySuffix
import Fastpq.Security.FrameBinding
import Fastpq.Security.PayloadBytes
import Fastpq.Security.RawProjector
import Fastpq.Security.RawReadPartition
import Fastpq.Security.ReceiptGame
import Fastpq.Security.SuccessTests
import Fastpq.Security.TraceAcceptance
import Fastpq.Security.Verifier
import Fastpq.Security.WireReceipt
import Fastpq.Security.ZeroKnowledge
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
