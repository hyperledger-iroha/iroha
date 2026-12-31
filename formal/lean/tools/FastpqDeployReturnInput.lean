import FastpqDeployCallerRun

/-! V12 stores the second half of the signature at SP+96. The first
half remains readable in the same process and lies outside the work area
used for padding, reduction, affine setup and the final comparison. -/
namespace Fastpq.Security.DeployReturn
open ScalarMachine (Caller)
open IteratorMapping (Process)
open NoritoProof (Bytes)
open WideStack (Stack sp get)
open DeployService (Resident)
open DeployPadReturn (patch patch_allow patch_away)
open PlatformProcess (allow bytes)
set_option maxRecDepth 24000
set_option maxHeartbeats 800000

variable {disk b : Stack} {height s cache : Nat} {a : Caller} {m mid : Process}

private theorem stagedPatch (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m b)
    (staged : DeploySig.stage s a m = some mid) :
    mid = patch m (sp a+96) (get (bytes m) ((a.reg 1).toNat+32) 32) := by
  have code := DeployWide.span img ok h 11 2 (by rw [DeployReloc.sizes.1]; decide)
  unfold DeploySig.stage at staged
  rw [code] at staged
  have copy : (do
      guard (allow m false ((a.reg 1).toNat+32) 32)
      guard (allow m true (sp a+96) 32)
      return patch m (sp a+96) (get (bytes m) ((a.reg 1).toNat+32) 32)) = some mid := staged
  obtain ⟨_,_,next⟩ := Option.bind_eq_some_iff.mp copy
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp next
  exact (Option.some.inj done).symm

theorem signatureRead {sig k msg : Bytes}
    (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m b)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (staged : DeploySig.stage s a m = some mid) :
    allow mid false (a.reg 1).toNat 32 = true ∧
    get (bytes mid) (a.reg 1).toNat 32 = sig.take 32 ∧
    ((a.reg 1).toNat+32 ≤ sp a-80 ∨ sp a+641 ≤ (a.reg 1).toNat) := by
  have live (i : Nat) (hi : i < 32) : PlatformSlices.Live a ((a.reg 1).toNat+i) := by
    exact .inr (.inl (by unfold PlatformBorrow.sigPtr; omega))
  have fit := Nat.le_of_lt (PlatformBorrow.regions borrow).first
  have rd := PlatformAccess.grant h.stored false fit live
  have room : 1344 ≤ a.sp := borrow.room
  have reg := borrow.signatureRegion
  unfold ChallengeInputs.below at reg
  have apart : (a.reg 1).toNat+32 ≤ sp a-80 ∨ sp a+641 ≤ (a.reg 1).toNat := by
    unfold sp
    omega
  rw [stagedPatch img ok h staged,patch_allow,
    patch_away _ _ _ _ _ (by simp only [WideStack.get,List.length_map,List.length_range]; omega)]
  refine ⟨rd,Eq.trans ?_ (PlatformBorrow.prefixBytes borrow),by omega⟩
  apply List.map_congr_left
  intro i hi
  exact PlatformProcess.bytes_at (h.stored _ (live i (List.mem_range.mp hi)))

#print axioms signatureRead
end Fastpq.Security.DeployReturn
