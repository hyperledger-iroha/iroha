import PlanPublication
import Lean

/-! Check the payment proof's use of the cold, warm and retry arguments.
Only terms in declaration values create edges. A name mentioned only in
the statement or imported by the module is insufficient. -/
open Lean Elab Command
open Fastpq.Security
set_option maxHeartbeats 3000000

private partial def walk (env : Environment) (n : Name) : StateM NameSet Unit := do
  if (← get).contains n then return
  modify (·.insert n)
  let view := (privateToUserName? n).getD n
  unless (`Fastpq.Security.PlanPublication).isPrefixOf view ||
      view.toString.startsWith "Fastpq.Security.Dispatch" ||
      (`Fastpq.Security.ExecutorMemo).isPrefixOf view do return
  let some info := env.find? n | return
  let some value := info.value? (allowOpaque := true) | return
  for child in value.getUsedConstants do
    walk env child

run_cmd do
  let root := ``PlanPublication.captured_witness
  for ax in ← liftCoreM (collectAxioms root) do
    unless #[`propext,`Classical.choice,`Quot.sound].contains ax do
      throwError "{root} depends on unapproved axiom {ax}"
  let env ← getEnv
  let reached := ((walk env root).run {}).run.2
  for name in #[``PlanBounds.captured_witness, ``PlanPublication.bound,
      ``DispatchLookup.available, ``DispatchCache.selected, ``DispatchCache.replies,
      ``DispatchCache.returned, ``DispatchCache.joined, ``DispatchCache.completed,
      ``DispatchCache.winner, ``DispatchAcquire.order_iff, ``ExecutorMemo.computed,
      ``DispatchWarm.returns, ``DispatchAcquire.successive, ``DispatchAcquire.load,
      ``DispatchPublication.published, ``DispatchPublication.stable,
      ``DispatchPublication.preserve, ``DispatchAtomic.release,
      ``DispatchAtomic.claim_iff, ``DispatchAtomic.preserved,
      ``DispatchWriter.initialized, ``DispatchWriter.written, ``DispatchWriter.submitted,
      ``DispatchWriter.inserted, ``DispatchWriter.taken, ``ExecutorMemo.returned,
      ``ExecutorMemo.reached] do
    unless reached.contains name do throwError "{root} does not use {name}"
    IO.println s!"{root} uses {name}"
