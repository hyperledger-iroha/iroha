import FastpqDeployFlowIssue
import FastpqDeployImportChain

/-! Thread the same X27 and X28 through the three update returns.
The chain follows the register effects of each of the five imported
copies, including both zero-length copies. -/
namespace Fastpq.Security.DeployFlow
open IteratorMapping (Process)
open WideStack (get)
open ImportBinder (Bank)
open ScalarMachine (Caller)
open DeployBind (Dispatch)
open PlatformExec (Job)
open PlatformCoherence (changeData)
open DeployCaller (Call State initializeAt store)
open DeployPreserve.Imports (Pair)
set_option maxRecDepth 24000
set_option maxHeartbeats 600000

def issuePair (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank) (t : State) (r : Pair) :
    Option ((Process × Call × List (Dispatch × Job)) × Pair) := do
  let code ← DeployUpdate.decode s m
  let seeded ← DeploySig.save s a m
  let init ← initializeAt s a seeded t.mem
  let start := changeData seeded (store a 96 (get init 96 208))
  let (u,next) ← DeployPreserve.Imports.chain s a start reg t.x code r
  let call ← DeployUpdate.bridge a u.proc u.base u.regs.x30 t
  let tail ← DeployUpdate.padding a reg
  return ((u.proc,call,tail),next)

theorem issuePair_eq (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank) (t : State) (r : Pair) :
    issuePair s a m reg t r = (issue s a m reg t).map (fun x => (x,r)) := by
  simp only [issuePair,issue,DeployPreserve.Imports.chain_eq,Option.bind_eq_bind,Option.pure_def,
    Option.bind_map,Option.map_bind,Function.comp_def,Option.map_some]

#print axioms issuePair_eq
end Fastpq.Security.DeployFlow
