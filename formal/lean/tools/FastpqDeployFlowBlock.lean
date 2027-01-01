import FastpqDeployFlowDigest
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
set_option maxHeartbeats 420000
set_option maxRecDepth 28000

variable {a : Caller} {s cache height : Nat} {disk b d stack : Stack}
    {sig k msg : Bytes} {m proc : Process} {v other : Bank}
    {u : DeployPreserve.Pad.Returned} {final : Stack} {z : DeployCompress.Result}

private theorem combine {α β γ : Type} {x : Option α} {v : α}
    (f : α → Option β) (g : β → Option γ) (eq : x = some v) :
    (f v).bind g = x.bind (fun w => (f w).bind g) := by
  rw [eq]
  rfl

theorem samePoint (src : Source disk b a s cache) (img : DeployConsumer.Image disk b height s)
    (valid : ScalarLink.Valid s) (borrow : ChallengeInputs.Borrow a b sig k msg)
    (pad : Outcome a s cache b m d sig k msg v u final)
    (link : Chained a s cache b (Sha.pad (sig.take 32 ++ k ++ msg)) v other u z)
    {lr : UInt64}
    (step : (DeployCompress.groupFrom s a lr z).map DeployGroup.Output.point =
      (DeployWide.projected proc s a b sig (SignatureExit.coordinates a b)
        (Sha.pad (sig.take 32 ++ k ++ msg),z.state)).bind (SignatureExit.group proc s)) :
    (DeployCompress.groupFrom s a lr z).map DeployGroup.Output.point =
      DeployHash.compute proc s a b := by
  have eq := sameBlock src img valid borrow pad link
  have lifted := combine (DeployWide.projected proc s a b sig (SignatureExit.coordinates a b))
    (SignatureExit.group proc s) eq
  rw [← borrow.signature] at lifted step
  exact step.trans lifted

#print axioms samePoint
end Fastpq.Security.DeployFlow
