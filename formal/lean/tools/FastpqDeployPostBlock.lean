import FastpqDeployServiceRun

/-! Compress the block read from the process returned by the short
library calls. Fetch the deployed compressor there, recheck execute
permission and decode its table address before normalizing the two
relocations. The initial state and round constants come from the
same process, with read permission checked on each byte. -/
namespace Fastpq.Security.DeployPost
open IteratorMapping (Process readX)
open PlatformProcess (bytes allow)
open DeployMach (fileSize)
open DeployHash (compressEntry compressFixes table)
open DeployService (Resident)
open DeployConsumer (Image)
open ScalarMachine (Caller)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SignatureInput
set_option maxRecDepth 32000
set_option maxHeartbeats 1400000

private def executeOK (t : Process) (pc n : Nat) :=
  (List.range n).all fun i => (readX t (pc+i)).isSome

private def inputs (s : Nat) (t : Process) : Option (List Nat × Sha.State × List UInt64) := do
  guard (executeOK t (s+compressEntry) (4*117))
  let code ← DeployFile.instructions (bytes t) s (s+compressEntry) 117
  guard (code == DeployHash.compress)
  let addr := GuardControl.address s compressEntry code 15 1
  guard (allow t false (s+0x113695be0) 16 && allow t false (s+0x11362dea0) 48 &&
    allow t false addr 640)
  let seed := DeployHash.iv (bytes t) s
  let iv ← ChallengeProgram.state (ScalarWords.load 8 (seed.map Nat.toUInt8))
  let ks := ScalarWords.load 80 (get (bytes t) addr 640)
  let core := DeployReloc.normalize code compressFixes
  return (core,iv,ks)

def entered (s : Nat) (a : Caller) (t : Process) : Option (Bytes × Sha.State) := do
  let block ← PlatformMapped.readBlock a t
  let (core,iv,ks) ← inputs s t
  (CompressMachine.execute core iv block ks).map (Prod.mk block)

variable {disk b d : Stack} {sp s cache : Nat} {a : Caller} {t : Process}
  {sig k msg : Bytes}

private theorem access (fit : s+DeployMach.endVM ≤ 2^64) (h : Resident a s cache b t d)
    (p n : Nat) (lo : 0x100000000 ≤ p) (hi : p+n ≤ 0x117980000) :
    executeOK t (s+p) n = true ∧ allow t false (s+p) n = true := by
  change s+0x118d08000 ≤ 2^64 at fit
  have cell (i : Nat) (lt : i < n) : t (s+p+i) = some ⟨b (s+p+i),5,none⟩ := by
    have loc : DeployService.Inside s (s+p+i) := by
      change s+0x100000000 ≤ _ ∧ _ < s+0x118d08000
      omega
    have before : s+p+i < s+DeployMach.image.dataConst.vm := by
      change _ < s+0x117980000
      omega
    rw [h.image _ loc,DeployService.perm,DeployStrictExit.selected before]
    rfl
  constructor
  · apply List.all_eq_true.mpr
    intro i mem
    simp only [readX,cell i (List.mem_range.mp mem),Option.bind_eq_bind,Option.bind_some,
      show IteratorMapping.executable 5 = true by decide,↓reduceIte,Option.isSome_some]
  · exact PlatformProcess.allowed (by omega) (fun i hi =>
      ⟨_,cell i hi,show IteratorMapping.readable 5 = true by decide⟩)

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

private theorem allowed {v : Bool} (ok : v = true) : (guard v : Option Unit) = some () := by
  simp [guard,ok]

private theorem inputs_eq (img : Image disk (bytes t) sp s)
    (ok : DeployHash.check fileSize disk = true) (h : Resident a s cache b t d)
    : inputs s t = some (CompressCode.text,Sha.iv,Sha.constants) := by
  have grant := access img.layout.fits h
  have ex := (grant compressEntry (4*117) (by decide) (by decide)).1
  have head := (grant 0x113695be0 16 (by decide) (by decide)).2
  have tail := (grant 0x11362dea0 48 (by decide) (by decide)).2
  have data := (grant table 640 (by decide) (by decide)).2
  have code := DeployVerify.readCode img DeployHash.lengths.2.2.2.2.1 (by decide)
    DeployHash.lengths.2.2.2.2.2.2.2 (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp ok).1).2
  rw [DeployHash.lengths.2.1] at code
  obtain ⟨seed,ks⟩ := DeployHash.read img ok
  unfold DeployHash.constants at ks
  have init : ChallengeProgram.state (ScalarWords.load 8 (ChallengeLink.ivBytes.map Nat.toUInt8)) =
      some Sha.iv := by rw [ChallengeLink.iv_eq]; rfl
  have atTable := (DeployHash.operands img.layout.page).deployed
  have read : (allow t false (s+0x113695be0) 16 && allow t false (s+0x11362dea0) 48 &&
      allow t false (GuardControl.address s compressEntry DeployHash.compress 15 1) 640) = true :=
    by rw [atTable,head,tail,data]; rfl
  rw [← seed] at init
  rw [← atTable] at ks
  unfold inputs
  refine chain (allowed ex) ?_
  refine chain code ?_
  refine chain (allowed (beq_self_eq_true DeployHash.compress)) ?_
  refine chain (allowed read) ?_
  refine chain init ?_
  exact congrArg some (Prod.ext DeployHash.restored.2 (Prod.ext rfl ks))

private theorem compressed (img : Image disk (bytes t) sp s)
    (ok : DeployHash.check fileSize disk = true) (h : Resident a s cache b t d)
    {block : Bytes} (rd : PlatformMapped.readBlock a t = some block) :
    entered s a t =
      (CompressMachine.execute CompressCode.text Sha.iv block Sha.constants).map (Prod.mk block) := by
  unfold entered
  refine chain rd ?_
  exact chain (inputs_eq img ok h) rfl

theorem entered_eq (img : Image disk b sp s) (ok : DeployBind.check fileSize disk = true)
    (borrow : ChallengeInputs.Borrow a b sig k msg)
    (h : Resident a s cache b t (PlatformBorrow.output a b)) :
    entered s a t = DeployHash.entered s a b := by
  have now : Image disk (bytes t) sp s :=
    ⟨img.accepted,img.layout,img.text.afterReturn h.same⟩
  have read := PlatformMapped.read (PlatformBorrow.regions borrow).frame h.stored
  rw [(PlatformBorrow.physical borrow).1] at read
  have good := (DeployBind.accepted ok).1
  have fit : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have valid : ScalarLink.Valid s := by
    refine ⟨img.layout.page,?_⟩
    unfold ScalarLink.base ScalarLink.span
    omega
  have linked := ContextLink.mapped b t valid
  have n : sig.length = 64 := by rw [← borrow.signature];simp [WideStack.get]
  have key : k.length = 32 := by rw [← borrow.encoded];simp [WideStack.get]
  have len : msg.length = 32 := by rw [← borrow.message];simp [WideStack.get]
  rw [compressed now good h read,DeployHash.entered,ChallengeInputs.loaded borrow]
  exact ((DeployHash.invoke_eq img good linked valid _ _ _ _).trans
    (ChallengeMachine.called linked valid _ _ _ _ (by simp [n]) key len)).symm

#print axioms entered_eq
end Fastpq.Security.DeployPost
