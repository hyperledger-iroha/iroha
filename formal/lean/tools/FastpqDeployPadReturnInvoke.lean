import FastpqDeployPadReturnCore
import FastpqDeployPadReturnFetch
import FastpqDeployPadReturnAccess

/-! Resume at the padding return address. Fetch the verifier continuation
and run the compressor on the state and tagged block in the same process.
The earlier block projection has the same result when its block read
agrees, even if its private frame differs. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process readX)
open PlatformProcess (bytes allow)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open DeployService (Resident)
open DeployHash (compressEntry table)
open NoritoProof (Bytes)
open SignatureInput
set_option maxRecDepth 32000
set_option maxHeartbeats 1400000

def invoke (s : Nat) (m : Process) (base pc x21 : Nat) : Option (Bytes × Sha.State) := do
  let code ← callerWords m pc
  let req ← select m base pc x21 code
  compress m s req

private theorem bindAt {α β : Type} {x : Option α} {f : α → Option β} {out : Option β}
    (v : α) (ok : x = some v) (rest : f v = out) : x.bind f = out := by rw [ok]; exact rest

variable {a : Caller} {s cache height : Nat} {disk b : Stack} {block : Bytes}

theorem invoked {d : Stack} {m : Process} (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (room : sp a+641 < 2^64) (acc : Access a m)
    (tag : bytes m (sp a+512) = 0) (read : get (bytes m) (sp a+513) 128 = block)
    (init : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords) :
    invoke s m (sp a) (s+DeployReloc.entry+4*112) (sp a+512) =
      (CompressMachine.execute CompressCode.text Sha.iv block Sha.constants).map (Prod.mk block) := by
  have req := selected img.layout.fits room (acc false (sp a+512) 1 (by omega) (by omega))
  simp only [tag,↓reduceIte] at req
  have src := acc false (sp a+513) 128 (by omega) (by omega)
  have dst := acc false (sp a+304) 64 (by omega) (by omega)
  unfold invoke
  refine bindAt _ (callerWords_eq img ok h) ?_
  refine bindAt _ req ?_
  exact compress_eq img ok h _ rfl rfl src dst read init

private theorem granted {v : Bool} (ok : v = true) : (guard v : Option Unit) = some () := by
  simp [guard,ok]

/-- The previous projection reads its split IV from the deployed image
and its input block from the copied context. It needs no tag on the stack. -/
theorem post_eq {d0 : Stack} {m0 : Process} (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h0 : Resident a s cache b m0 d0) (eq : PlatformMapped.readBlock a m0 = some block) :
    DeployPost.entered s a m0 =
      (CompressMachine.execute CompressCode.text Sha.iv block Sha.constants).map (Prod.mk block) := by
  have bound : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have cell (p : Nat) (lo : s+0x100000000 ≤ p) (hi : p < s+0x117980000) :
      m0 p = some ⟨b p,5,none⟩ := by
    have inside : DeployService.Inside s p := by
      change s+0x100000000 ≤ _ ∧ _ < s+0x118d08000
      omega
    change p < s+DeployMach.image.dataConst.vm at hi
    rw [h0.image _ inside,DeployService.perm,DeployStrictExit.selected hi]
    rfl
  have exec : ((List.range (4*117)).all fun i => (readX m0 (s+compressEntry+i)).isSome) =
      true := by
    apply List.all_eq_true.mpr
    intro i mem
    have small := List.mem_range.mp mem
    have atPC := cell (s+compressEntry+i) (by unfold compressEntry; omega)
      (by unfold compressEntry; omega)
    simp only [readX,atPC,Option.bind_eq_bind,Option.bind_some,
      show IteratorMapping.executable 5 = true by decide,↓reduceIte,Option.isSome_some]
  have grant (p n : Nat) (lo : 0x100000000 ≤ p) (hi : p+n ≤ 0x117980000) :
      allow m0 false (s+p) n = true := by
    exact PlatformProcess.allowed (by omega) (fun i lt =>
      ⟨_,cell (s+p+i) (by omega) (by omega),show IteratorMapping.readable 5 = true by decide⟩)
  have now : DeployConsumer.Image disk (bytes m0) height s :=
    ⟨img.accepted,img.layout,img.text.afterReturn h0.same⟩
  have good := (DeployBind.accepted ok).1
  have code := DeployVerify.readCode now DeployHash.lengths.2.2.2.2.1 (by decide)
    DeployHash.lengths.2.2.2.2.2.2.2 (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp good).1).2
  rw [DeployHash.lengths.2.1] at code
  have addr := (DeployHash.operands img.layout.page).deployed
  have rd : (allow m0 false (s+0x113695be0) 16 && allow m0 false (s+0x11362dea0) 48 &&
      allow m0 false (GuardControl.address s compressEntry DeployHash.compress 15 1) 640) = true := by
    rw [addr,grant 0x113695be0 16 (by decide) (by decide),
      grant 0x11362dea0 48 (by decide) (by decide),grant table 640 (by decide) (by decide)]
    rfl
  obtain ⟨seed,ks⟩ := DeployHash.read now good
  unfold DeployHash.constants at ks
  rw [← addr] at ks
  have init : ChallengeProgram.state (ScalarWords.load 8
      ((DeployHash.iv (bytes m0) s).map Nat.toUInt8)) = some Sha.iv := by
    rw [seed,ChallengeLink.iv_eq]
    exact ChallengeProgram.initial_state
  unfold DeployPost.entered
  refine bindAt _ eq ?_
  refine bindAt (CompressCode.text,Sha.iv,Sha.constants) ?_ rfl
  refine bindAt _ (granted exec) ?_
  refine bindAt _ code ?_
  refine bindAt _ (granted (beq_self_eq_true DeployHash.compress)) ?_
  refine bindAt _ (granted rd) ?_
  refine bindAt _ init ?_
  exact congrArg some (Prod.ext DeployHash.restored.2 (Prod.ext rfl ks))

#print axioms invoked
#print axioms post_eq
end Fastpq.Security.DeployPadReturn
