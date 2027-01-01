import FastpqDeployUpdateChain
import FastpqDeployUpdateBridge
import FastpqDeploySigSave

/-! Enter the verifier caller with its borrowed arguments. Load and run
each update in the process left by the previous return. Resume at the
third restored link with the context read from that process. -/
namespace Fastpq.Security.DeployCaller
open IteratorMapping (Process)
open WideStack (Stack sp get)
open ImportBinder (Bank)
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open PlatformCoherence (changeData)
set_option maxRecDepth 24000
set_option maxHeartbeats 800000
noncomputable section

def scratch (a : Caller) (b : Stack) (sig : Bytes) (reg : Nat → Bank) : State :=
  ⟨ChallengeStack.view a b sig,reg 7,fun i => DecoderRefinement.writeLE 16 (reg 8 i),reg 9 0%2⟩

def execute (s : Nat) (a : Caller) (m : Process) (reg : Nat → Bank) (t : State) :
    Option Pending := do
  let code ← DeployUpdate.decode s m
  let seeded ← DeploySig.save s a m
  let init ← initializeAt s a seeded t.mem
  let start := changeData seeded (store a 96 (get init 96 208))
  let u ← DeployUpdate.chain s a start reg t.x code
  let call ← DeployUpdate.bridge a u.proc u.base u.regs.x30 t
  let tail ← DeployUpdate.padding a reg
  complete s a u.proc call tail

end
end Fastpq.Security.DeployCaller
