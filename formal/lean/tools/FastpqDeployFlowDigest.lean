import FastpqDeployPreserveHash
import FastpqDeployAdmissionSigned

/-! Identify the state in the physical compression result with the
challenge computed from the same borrowed arguments. Both sides reduce
to the 117-word compressor on a single, fully specified block. -/
namespace Fastpq.Security.DeployFlow
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open GuardSave (Bank)
open NoritoProof (Bytes)
open SignatureInput
open DeployBind (Schedule imports)
open DeployService (Source Resident)
open DeployPadReturn (Space Access)
open DeployCaller (entry)
open DeployPreserve (Chained)
open DeployPreserve.Pad (Outcome)
set_option maxHeartbeats 200000
set_option maxRecDepth 3000

variable {a : Caller} {s cache height : Nat} {disk b d stack : Stack}
    {sig k msg : Bytes} {m proc : Process} {v other : Bank}
    {u : DeployPreserve.Pad.Returned} {final : Stack} {z : DeployCompress.Result}


private theorem entered_eq (src : Source disk b a s cache)
    (img : DeployConsumer.Image disk b height s) (valid : ScalarLink.Valid s)
    (borrow : ChallengeInputs.Borrow a b sig k msg) :
    let block := Sha.pad (sig.take 32 ++ k ++ msg)
    DeployHash.entered s a b =
      (CompressMachine.execute CompressCode.text Sha.iv block Sha.constants).map (Prod.mk block) := by
  have n : sig.length = 64 := by rw [← borrow.signature];simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have len : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  have linked := ContextLink.mapped b (fun _ => none) valid
  rw [DeployHash.entered,ChallengeInputs.loaded borrow]
  exact (DeployHash.invoke_eq img (DeployBind.accepted src.ok).1 linked valid _ _ _ _).trans
    (ChallengeMachine.called linked valid _ _ _ _ (by simp [n]) key len)

private theorem compressed {block : Bytes} {r : Bank}
    (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (live : Resident a s cache b m d) (acc : Access a m)
    (data : get (PlatformProcess.bytes m) (sp a+513) 128 = block)
    (seed : ScalarWords.load 8 (get (PlatformProcess.bytes m) (sp a+304) 64) = ChallengeProgram.ivWords)
    (link : DeployCompress.Correct a s cache b m block r z) :
    (CompressMachine.execute CompressCode.text Sha.iv block Sha.constants).map (Prod.mk block) =
      some (block,z.state) := by
  have rd := acc false (sp a+513) 128 (by omega) (by omega)
  have dst := acc false (sp a+304) 64 (by omega) (by omega)
  have core := DeployPadReturn.compress_eq img src.ok live (DeployWide.request a s) rfl rfl
    rd dst data seed
  exact core.symm.trans link.projected

theorem sameBlock (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (valid : ScalarLink.Valid s) (borrow : ChallengeInputs.Borrow a b sig k msg)
    (pad : Outcome a s cache b m d sig k msg v u final)
    (link : Chained a s cache b (Sha.pad (sig.take 32 ++ k ++ msg)) v other u z) :
    DeployHash.entered s a b = some (Sha.pad (sig.take 32 ++ k ++ msg),z.state) := by
  exact (entered_eq src img valid borrow).trans
    (compressed src img pad.live pad.acc pad.body pad.seed link.correct)

#print axioms sameBlock
end Fastpq.Security.DeployFlow
