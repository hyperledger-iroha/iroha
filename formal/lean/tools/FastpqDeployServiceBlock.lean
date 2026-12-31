import FastpqDeployServiceMap

/-! The physical block read after the seven library calls is the block
consumed by the daemon's challenge computation. A linked context serves
only to compare the two instruction projections. Its slide bounds follow
from the deployed image, and the block read uses the actual process. -/
namespace Fastpq.Security.DeployService
open WideStack (Stack)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open IteratorMapping (Process)
set_option maxRecDepth 24000
set_option maxHeartbeats 850000

theorem block {disk b : Stack} {sp s : Nat} {a : Caller} {sig k msg : Bytes} {t : Process}
    (img : DeployConsumer.Image disk b sp s) (ok : DeployBind.check DeployMach.fileSize disk = true)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (h : PlatformAccess.Stored a t (PlatformBorrow.output a b)) :
    ∃ block state, PlatformMapped.readBlock a t = some block ∧
      block = SignatureInput.Sha.pad (sig.take 32 ++ k ++ msg) ∧
      DeployHash.entered s a b = some (block,state) ∧
      ChallengeInputs.Receipt a b sig k msg block state := by
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have valid : ScalarLink.Valid s := by
    refine ⟨img.layout.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  have linked := ContextLink.mapped b t valid
  have same : DeployHash.entered s a b = ChallengeInputs.entered (ContextLink.load b t s) s a b := by
    simp only [DeployHash.entered,ChallengeInputs.entered,ChallengeInputs.hash,
      DeployHash.invoke_eq img (DeployBind.accepted ok).1 linked valid]
  obtain ⟨state,enter,receipt⟩ := PlatformBorrow.entered linked valid borrow
  exact ⟨PlatformBorrow.block a b,state,PlatformMapped.read (PlatformBorrow.regions borrow).frame h,
    receipt.padded,same.trans enter,receipt⟩

#print axioms block
end Fastpq.Security.DeployService
