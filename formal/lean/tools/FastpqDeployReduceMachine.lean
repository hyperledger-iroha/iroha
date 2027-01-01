import FastpqDeployReduceCall

/-! Match the complete inline reduction template to the verifier object
and the wide reduction interpreter. Its entry PC is word 13, after the
caller's digest preparation, and the normal exit is word 89. -/
namespace Fastpq.Security.DeployReduce
open WideStack (Stack)
open NoritoProof (Bytes)
set_option maxRecDepth 30000
set_option maxHeartbeats 1500000

def inlineReduce (xs : List UInt64) : Option Nat := do
  WideMachine.calculate (WideLink.text.take 13 ++ (← assemble template)) xs

theorem assembled : assemble template = some (WideLink.text.drop 13) := by decide +kernel

theorem archived {size : Nat} {lib : Stack} (good : DeployObject.certify size lib = true) :
    ∃ ws rows, DeployObject.extract size lib = some (ws,rows) ∧
      assemble template = some ((ws.drop 133).take 76) := by
  refine ⟨_,_,(DeployObject.source good).body,?_⟩
  rw [assembled]
  decide +kernel

theorem reduction (xs : List UInt64) (count : xs.length = 8) :
    inlineReduce xs = some (ScalarWords.value xs % SignatureInput.order) := by
  rw [inlineReduce,assembled,Option.bind_eq_bind,Option.bind_some,List.take_append_drop]
  exact WideMachine.reduction xs count

theorem result (bs : Bytes) (len : bs.length = 64) :
    call inlineReduce bs = DeployMir.values.reduce bs :=
  call_eq bs len inlineReduce reduction

#print axioms assembled
#print axioms archived
#print axioms reduction
#print axioms result
end Fastpq.Security.DeployReduce
