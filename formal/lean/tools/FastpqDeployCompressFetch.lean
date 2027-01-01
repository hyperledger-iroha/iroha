import FastpqDeployWideThrough

/-! Fetch the 117 deployed words through the executable mapping.
Resolve the table address from the loaded ADRP/ADD pair before
normalizing the two immediates. -/
namespace Fastpq.Security.DeployCompress
open IteratorMapping (Process)
open ScalarMachine (Caller)
open PlatformProcess (allow bytes)
open WideStack (Stack get sp)
open DeployService (Resident)
open DeployPadReturn (Request Access)
open DeployHash (compressEntry table compressFixes)
open NoritoProof (Bytes)
open SignatureInput
set_option maxRecDepth 30000
set_option maxHeartbeats 1000000

def core (m : Process) (pc : Nat) : Option (List Nat × List UInt64) := do
  let code ← ContextLink.words m pc 117
  guard (code == DeployHash.compress)
  let addr := GuardControl.address 0 pc code 15 1
  guard (allow m false addr 640)
  return (DeployReloc.normalize code compressFixes,ScalarWords.load 80 (get (bytes m) addr 640))

def inputs (m : Process) (r : Request) : Option (Sha.State × Bytes) := do
  guard (r.len = 128)
  guard (allow m false r.dst 64)
  guard (allow m false r.src r.len)
  let iv ← ChallengeProgram.state (ScalarWords.load 8 (get (bytes m) r.dst 64))
  return (iv,get (bytes m) r.src r.len)

variable {a : Caller} {disk b d : Stack} {height s cache : Nat} {m : Process}

private theorem mapped (live : Resident a s cache b m d) (pc : Nat)
    (is ws : List Nat)
    (h : is.mapM (fun i => DeployFile.fetch (bytes m) s (pc+4*i)) = some ws) :
    is.mapM (fun i => IteratorMapping.fetch m (pc+4*i)) = some ws := by
  induction is generalizing ws with
  | nil => exact h
  | cons i is ih =>
    rw [List.mapM_cons] at h ⊢
    obtain ⟨w,rd,rest⟩ := Option.bind_eq_some_iff.mp h
    obtain ⟨tail,ok,done⟩ := Option.bind_eq_some_iff.mp rest
    rw [DeployService.fetched live rd,ih tail ok]
    exact done

private theorem chain {α β : Type} {x : Option α} {f : α → Option β} {v : α} {out : Option β}
    (ok : x = some v) (rest : f v = out) : (x >>= f) = out := by rw [ok]; exact rest

private theorem allowed {v : Bool} (ok : v = true) : (guard v : Option Unit) = some () := by
  simp [guard,ok]

theorem core_eq (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (live : Resident a s cache b m d) :
    core m (s+compressEntry) = some (CompressCode.text,Sha.constants) := by
  have now : DeployConsumer.Image disk (bytes m) height s :=
    ⟨img.accepted,img.layout,img.text.afterReturn live.same⟩
  have good := (DeployBind.accepted ok).1
  have code := DeployVerify.readCode now DeployHash.lengths.2.2.2.2.1 (by decide)
    DeployHash.lengths.2.2.2.2.2.2.2 (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp good).1).2
  rw [DeployHash.lengths.2.1] at code
  have words : ContextLink.words m (s+compressEntry) 117 = some DeployHash.compress :=
    mapped live (s+compressEntry) (List.range 117) DeployHash.compress code
  have addr : GuardControl.address 0 (s+compressEntry) DeployHash.compress 15 1 = s+table := by
    simpa only [GuardControl.address,Nat.zero_add] using (DeployHash.operands img.layout.page).deployed
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have grant : allow m false (s+table) 640 = true := by
    apply PlatformProcess.allowed (by unfold table; omega)
    intro i hi
    have lo : DeployService.Inside s (s+table+i) := by
      change s+0x100000000 ≤ _ ∧ _ < s+0x118d08000
      unfold table; omega
    have bound : s+table+i < s+DeployMach.image.dataConst.vm := by
      change _ < s+0x117980000
      unfold table; omega
    refine ⟨_,live.image _ lo,?_⟩
    rw [DeployService.perm,DeployStrictExit.selected bound]
    exact (show IteratorMapping.readable 5 = true by decide)
  have ks := (DeployHash.read now good).2
  unfold DeployHash.constants at ks
  rw [← addr] at grant ks
  unfold core
  refine chain words ?_
  refine chain (allowed (beq_self_eq_true DeployHash.compress)) ?_
  refine chain (allowed grant) ?_
  exact congrArg some (Prod.ext DeployHash.restored.2 ks)

theorem inputs_eq {block : Bytes} (acc : Access a m)
    (body : get (bytes m) (sp a+513) 128 = block)
    (seed : ScalarWords.load 8 (get (bytes m) (sp a+304) 64) = ChallengeProgram.ivWords) :
    inputs m (DeployWide.request a s) = some (Sha.iv,block) := by
  have dst := acc false (sp a+304) 64 (by omega) (by omega)
  have src := acc false (sp a+513) 128 (by omega) (by omega)
  simp only [inputs,DeployWide.request,dst,src,guard,↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some,body,seed,ChallengeProgram.initial_state]

#print axioms core_eq
#print axioms inputs_eq
end Fastpq.Security.DeployCompress
