import FastpqDeployPadReturnBranch

/-! Enter compression at the selected branch target. Decode the table
address at that PC before normalizing the captured instructions. X0
points to the copied chaining state and X1 to the bytes following the
padding tag. This path handles a single 128-byte block. -/
namespace Fastpq.Security.DeployPadReturn
open IteratorMapping (Process readX)
open PlatformProcess (bytes allow)
open DeployHash (compressEntry compressFixes table)
open DeployService (Resident)
open ScalarMachine (Caller)
open WideStack (Stack get)
open NoritoProof (Bytes)
open SignatureInput
set_option maxRecDepth 32000
set_option maxHeartbeats 1400000

private def executable (m : Process) (pc n : Nat) :=
  (List.range n).all fun i => (readX m (pc+i)).isSome

private def loadCore (m : Process) (s pc : Nat) : Option (List Nat × List UInt64) := do
  guard (executable m pc (4*117))
  let code ← DeployFile.instructions (bytes m) s pc 117
  guard (code == DeployHash.compress)
  let addr := GuardControl.address 0 pc code 15 1
  guard (allow m false addr 640)
  let ks := ScalarWords.load 80 (get (bytes m) addr 640)
  return (DeployReloc.normalize code compressFixes,ks)

def compress (m : Process) (s : Nat) (r : Request) : Option (Bytes × Sha.State) := do
  guard (r.len == 128)
  let (core,ks) ← loadCore m s r.target
  guard (allow m false r.dst 64)
  guard (allow m false r.src r.len)
  let iv ← ChallengeProgram.state (ScalarWords.load 8 (get (bytes m) r.dst 64))
  let block := get (bytes m) r.src r.len
  (CompressMachine.execute core iv block ks).map (Prod.mk block)

private theorem textAccess {a : Caller} {s cache : Nat} {b d : Stack} {m : Process}
    (fit : s+DeployMach.endVM ≤ 2^64) (h : Resident a s cache b m d)
    (p n : Nat) (lo : 0x100000000 ≤ p) (hi : p+n ≤ 0x117980000) :
    executable m (s+p) n = true ∧ allow m false (s+p) n = true := by
  change s+0x118d08000 ≤ 2^64 at fit
  have cell (i : Nat) (lt : i < n) : m (s+p+i) = some ⟨b (s+p+i),5,none⟩ := by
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
  · exact PlatformProcess.allowed (by omega) (fun i lt =>
      ⟨_,cell i lt,show IteratorMapping.readable 5 = true by decide⟩)

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

private theorem allowed {v : Bool} (ok : v = true) : (guard v : Option Unit) = some () := by
  simp [guard,ok]

private theorem core_eq {a : Caller} {s cache height : Nat} {disk b d : Stack} {m : Process}
    (img : DeployConsumer.Image disk b height s) (ok : DeployBind.check DeployMach.fileSize disk = true)
    (h : Resident a s cache b m d) :
    loadCore m s (s+compressEntry) = some (CompressCode.text,Sha.constants) := by
  have now : DeployConsumer.Image disk (bytes m) height s :=
    ⟨img.accepted,img.layout,img.text.afterReturn h.same⟩
  have good := (DeployBind.accepted ok).1
  have grant := textAccess img.layout.fits h
  have ex := (grant compressEntry (4*117) (by decide) (by decide)).1
  have data := (grant table 640 (by decide) (by decide)).2
  have code := DeployVerify.readCode now DeployHash.lengths.2.2.2.2.1 (by decide)
    DeployHash.lengths.2.2.2.2.2.2.2 (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp good).1).2
  rw [DeployHash.lengths.2.1] at code
  have ks := (DeployHash.read now good).2
  unfold DeployHash.constants at ks
  have addr : GuardControl.address 0 (s+compressEntry) DeployHash.compress 15 1 = s+table := by
    simpa only [GuardControl.address,Nat.zero_add] using (DeployHash.operands img.layout.page).deployed
  rw [← addr] at data ks
  unfold loadCore
  refine chain (allowed ex) ?_
  refine chain code ?_
  refine chain (allowed (beq_self_eq_true DeployHash.compress)) ?_
  refine chain (allowed data) ?_
  exact congrArg some (Prod.ext DeployHash.restored.2 ks)

theorem compress_eq {a : Caller} {s cache height : Nat} {disk b d : Stack} {m : Process}
    {block : Bytes} (img : DeployConsumer.Image disk b height s)
    (ok : DeployBind.check DeployMach.fileSize disk = true) (h : Resident a s cache b m d)
    (r : Request) (target : r.target = s+DeployHash.compressEntry) (len : r.len = 128)
    (src : allow m false r.src 128 = true) (dst : allow m false r.dst 64 = true)
    (read : get (bytes m) r.src 128 = block)
    (init : ScalarWords.load 8 (get (bytes m) r.dst 64) = ChallengeProgram.ivWords) :
    compress m s r =
      (CompressMachine.execute CompressCode.text Sha.iv block Sha.constants).map (Prod.mk block) := by
  have code := core_eq img ok h
  rw [← target] at code
  rw [← len] at src read
  have iv := (congrArg ChallengeProgram.state init).trans ChallengeProgram.initial_state
  unfold compress
  refine chain (allowed (beq_iff_eq.mpr len)) ?_
  refine chain code ?_
  refine chain (allowed dst) ?_
  refine chain (allowed src) ?_
  refine chain iv ?_
  exact congrArg (fun bs =>
    (CompressMachine.execute CompressCode.text Sha.iv bs Sha.constants).map (Prod.mk bs)) read

#print axioms compress_eq
end Fastpq.Security.DeployPadReturn
