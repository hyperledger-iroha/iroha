import PlanComparison
import Lean

/-! Audit the proof term from the payment witness down to the admission checks,
Network writer, lazy slot, instruction interpreter and first differing byte. -/
open Lean Elab Command
open Fastpq.Security
set_option maxHeartbeats 3000000

private partial def walk (env : Environment) (n : Name) : StateM NameSet Unit := do
  if (← get).contains n then return
  modify (·.insert n)
  let view := (privateToUserName? n).getD n
  unless (`Fastpq.Security.PlanComparison).isPrefixOf view ||
      (`Fastpq.Security.PlanPublication).isPrefixOf view ||
      view.toString.startsWith "Fastpq.Security.Dispatch" ||
      (`Fastpq.Security.ExecutorMemo).isPrefixOf view do return
  let some info := env.find? n | return
  let some value := info.value? (allowOpaque := true) | return
  for child in value.getUsedConstants do
    walk env child

run_cmd do
  let root := ``PlanComparison.captured_witness
  for ax in ← liftCoreM (collectAxioms root) do
    unless #[`propext,`Classical.choice,`Quot.sound].contains ax do
      throwError "{root} depends on unapproved axiom {ax}"
  let env ← getEnv
  let reached := ((walk env root).run {}).run.2
  for name in #[
      ``PlanComparison.external,
      ``PlanComparison.bound,
      ``PlanComparison.prepared,
      ``DispatchFeeMir.projected,
      ``DispatchConstructor.verified,
      ``PlanPublication.captured_witness,
      ``PlanPublication.bound,
      ``PlanBounds.captured_witness,
      ``DispatchRetention.retained,
      ``DispatchRetention.response,
      ``DispatchRetention.receipt,
      ``DispatchRetention.count,
      ``DispatchRetention.consumed,
      ``DispatchRetention.complete,
      ``DispatchRetention.issued,
      ``DispatchRetention.covered,
      ``DispatchQuarantine.decision,
      ``DispatchQuarantine.absent,
      ``DispatchQuarantine.atSlot,
      ``DispatchQuarantine.firstSlots,
      ``DispatchQuarantine.membership,
      ``DispatchQuarantine.exactOrder,
      ``DispatchQuarantine.sorted,
      ``DispatchQuarantine.unique,
      ``DispatchAdmission.selected,
      ``DispatchAdmission.reached,
      ``DispatchAdmission.gate,
      ``DispatchAdmission.localAbort,
      ``DispatchAdmission.enabled,
      ``DispatchAdmission.available,
      ``DispatchAdmission.atSlot,
      ``DispatchAdmission.accepted,
      ``DispatchValidation.approved,
      ``DispatchValidation.guards,
      ``DispatchValidation.checked,
      ``DispatchValidation.used,
      ``DispatchValidation.notReused,
      ``DispatchValidation.fallback,
      ``DispatchValidation.payloadDenied,
      ``DispatchValidation.denied,
      ``DispatchValidation.verified,
      ``DispatchValidation.presented,
      ``DispatchValidation.missing,
      ``DispatchReceipt.lookup_eq,
      ``DispatchReceipt.scratch,
      ``DispatchReceipt.staged,
      ``DispatchReceipt.field,
      ``DispatchReceipt.envelope,
      ``DispatchReceipt.flatten,
      ``DispatchFreeze.accepted,
      ``DispatchFreeze.finished,
      ``DispatchFreeze.rowStep,
      ``DispatchFreeze.prepared,
      ``DispatchFreeze.zipped,
      ``DispatchFreeze.projected,
      ``DispatchFreeze.route,
      ``DispatchFreeze.permuted,
      ``DispatchFreeze.ordered,
      ``DispatchNetwork.once,
      ``DispatchOrder.external,
      ``DispatchOrder.ordinary,
      ``DispatchOrder.attempted,
      ``DispatchOrder.ordered,
      ``DispatchOrder.windows_order,
      ``DispatchOrder.chunk_order,
      ``DispatchOrder.pass_order,
      ``DispatchOrder.done_append,
      ``DispatchOrder.done_cons,
      ``DispatchOrder.order_perm,
      ``DispatchOrder.fixed,
      ``DispatchNetwork.located,
      ``DispatchNetwork.pending,
      ``DispatchNetwork.writer,
      ``DispatchNetwork.rewritten,
      ``DispatchNetwork.preserved,
      ``DispatchNetwork.fields,
      ``DispatchNetwork.direct,
      ``DispatchNetwork.layout,
      ``DispatchCache.selected,
      ``DispatchCache.replies,
      ``DispatchAcquire.successive,
      ``DispatchMemcmpSelection.selected,
      ``DispatchMemcmpSelection.mounted,
      ``DispatchMemcmpSelection.framed,
      ``DispatchMemcmpFrame.preserved,
      ``DispatchMemcmpFrame.code,
      ``DispatchMemcmpFrame.later,
      ``DispatchMemcmpFrame.reused,
      ``DispatchMemcmpFrame.again,
      ``DispatchMemcmpFrame.agreement,
      ``DispatchMemcmpFrame.readable,
      ``DispatchMemcmpFrame.platform,
      ``DispatchMemcmpFrame.call,
      ``DispatchMemcmpStub.framedJump,
      ``DispatchMemcmpStub.framed,
      ``DispatchMemcmpStub.transferred,
      ``DispatchMemcmpStub.stacked,
      ``DispatchMemcmpStub.projection,
      ``DispatchMemcmpSelection.layout,
      ``DispatchMemcmpImage.supplied,
      ``DispatchMemcmpImage.mapped,
      ``DispatchMemcmpOption.corresponds,
      ``DispatchMemcmpOption.tested,
      ``DispatchMemcmpLayout.agree,
      ``DispatchMemcmpLayout.windows,
      ``DispatchMemcmpLayout.arguments,
      ``DispatchMemcmpLayout.codes,
      ``DispatchMemcmpCall.compared,
      ``DispatchMemcmpCall.enters,
      ``DispatchMemcmpCall.fetched,
      ``DispatchMemcmpBranches.called,
      ``DispatchMemcmpBranches.census,
      ``DispatchMemcmpStub.first,
      ``DispatchMemcmpStub.hot,
      ``DispatchMemcmpStub.probed,
      ``DispatchMemcmpStub.resolved,
      ``DispatchMemcmpLink.target,
      ``DispatchMemcmpLink.instruction,
      ``DispatchMemcmpLink.lane,
      ``DispatchMemcmpProcess.receipt,
      ``DispatchMemcmpProcess.projected,
      ``DispatchMemcmp.contract,
      ``DispatchMemcmp.executed,
      ``DispatchMemcmp.unique,
      ``DispatchLanes.first,
      ``DispatchLanes.low] do
    unless reached.contains name do throwError "{root} does not use {name}"
    IO.println s!"{root} uses {name}"
