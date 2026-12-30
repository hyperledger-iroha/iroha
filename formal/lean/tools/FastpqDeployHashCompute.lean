import FastpqDeployHashImage
import FastpqDeployVerifyCall

/-! Read the split IV, compression table and normalized instruction slices
in the daemon memory at the verifier call. Run the three updates, padding
and compression on those inputs. The equality below also covers a failed
read or an unsupported message length inside the arithmetic projection. -/
namespace Fastpq.Security.DeployHash
open WideStack (Stack get)
open DeployMach (fileSize)
open DeployConsumer (Image)
open IteratorMapping (Process)
open ScalarMachine (Caller)
open NoritoProof (Bytes)
open SignatureInput
set_option maxRecDepth 36000
set_option maxHeartbeats 2000000

def iv (m : Stack) (slide : Nat) :=
  (get m (slide+0x113695be0) 16 ++ get m (slide+0x11362dea0) 48).map UInt8.toNat

def constants (m : Stack) (slide : Nat) :=
  ScalarWords.load 80 (get m (slide+table) 640)

variable {disk m : Stack} {sp slide : Nat} {proc : Process}

theorem read (h : Image disk m sp slide) (ok : check fileSize disk = true) :
    iv m slide = ChallengeLink.ivBytes ∧ constants m slide = Sha.constants := by
  have good := (recovered h ok).1
  have literal := (DeployVerify.readData h good).1
  unfold DeployVerify.present DeployVerify.literals at literal
  simp only [List.all_cons,List.all_nil,Bool.and_eq_true,beq_iff_eq] at literal
  have head : get m (slide+0x113695be0) 16 = DeployVerify.iv.take 16 := literal.2.1
  have tail : get m (slide+0x11362dea0) 48 = DeployVerify.iv.drop 16 := literal.1
  have t := h.text.region (.inr rfl) lengths.2.2.2.2.2.1
    (beq_iff_eq.mp (Bool.and_eq_true_iff.mp ok).2)
  rw [lengths.2.2.1] at t
  rw [iv,head,tail,constants,t]
  exact ⟨rfl,rfl⟩

def invoke (m : Stack) (slide : Nat) (s : Stack) (r key msg : Bytes) :
    Option (Bytes × Sha.State) := do
  let (body,update) ← DeployVerify.recover m slide (slide+DeployReloc.entry)
  let _ ← ChallengeProgram.decode slide ((body.drop 54).take 66)
  let (pad,compress) ← recover m slide
  let seed := iv m slide
  let q ← ChallengeMachine.feed update update update s seed r key msg
  let (start,block) ← ChallengeMachine.finalize pad s seed q
  (CompressMachine.execute compress start block (constants m slide)).map (Prod.mk block)

private theorem slice : (GroupLink.body.drop 54).take 66 = ChallengeLink.text := by
  decide +kernel

private theorem chain {α β : Type} {x : Option α} {y : α} {f : α → Option β} {out : Option β}
    (ok : x = some y) (rest : f y = out) : x.bind f = out := by rw [ok]; exact rest

def fixed (s : Stack) (r key msg : Bytes) := do
  let q ← ChallengeMachine.feed ContextUpdate.text ContextUpdate.text ContextUpdate.text
    s ChallengeLink.ivBytes r key msg
  let (start,block) ← ChallengeMachine.finalize ContextPad.text s ChallengeLink.ivBytes q
  (CompressMachine.execute CompressCode.text start block Sha.constants).map (Prod.mk block)

private theorem disk_run (h : Image disk m sp slide) (ok : check fileSize disk = true)
    (v : ScalarLink.Valid slide) (s : Stack) (r key msg : Bytes) :
    invoke m slide s r key msg = fixed s r key msg := by
  obtain ⟨base,left⟩ := recovered h ok
  have right := (DeployVerify.recovered h base).1
  obtain ⟨first,second⟩ := read h ok
  unfold invoke
  refine chain right ?_
  refine chain (show ChallengeProgram.decode slide ((GroupLink.body.drop 54).take 66) =
    some (ChallengeProgram.targets slide) by rw [slice,ChallengeProgram.decoded v]) ?_
  refine chain left ?_
  rw [first,second]
  rfl

private theorem image_run (linked : ContextLink.Mapped proc slide) (v : ScalarLink.Valid slide)
    (s : Stack) (r key msg : Bytes) :
    ChallengeMachine.invoke proc slide s r key msg = fixed s r key msg := by
  have loaded := ContextLink.loaded linked v
  have code : ContextLink.words proc (slide+ChallengeLink.entry) 66 = some ChallengeLink.text :=
    ChallengeLink.code (ContextLink.challenge linked) v
  have seed := ChallengeLink.data (ContextLink.challenge linked)
  have ks := loaded.table
  rw [← CompressMachine.pointer v] at ks
  unfold ChallengeMachine.invoke
  refine chain code ?_
  refine chain (ChallengeProgram.decoded v) ?_
  refine chain seed ?_
  refine chain loaded.update ?_
  refine chain loaded.update ?_
  refine chain loaded.update ?_
  unfold fixed
  apply congrArg
  funext q
  refine chain loaded.pad ?_
  apply congrArg
  funext sb
  rcases sb with ⟨start,block⟩
  refine chain loaded.compressor ?_
  refine chain ks ?_
  rw [CompressCode.values]

theorem invoke_eq (h : Image disk m sp slide) (ok : check fileSize disk = true)
    (linked : ContextLink.Mapped proc slide) (v : ScalarLink.Valid slide)
    (s : Stack) (r key msg : Bytes) :
    invoke m slide s r key msg = ChallengeMachine.invoke proc slide s r key msg :=
  (disk_run h ok v s r key msg).trans (image_run linked v s r key msg).symm

def entered (slide : Nat) (a : Caller) (m : Stack) :=
  let (sig,key,msg) := ChallengeInputs.load a m
  invoke m slide (ChallengeStack.view a m sig) (sig.take 32) key msg

def compute (proc : Process) (slide : Nat) (a : Caller) (m : Stack) := do
  let sig := get m (a.reg 1).toNat 64
  let (block,t) ← entered slide a m
  let mem := ChallengeStack.compressed a m sig block t
  let again := ChallengeStack.recover a m sig block t
  let u ← AffineMachine.execute proc slide a mem sig again (SignatureExit.coordinates a m)
  SignatureExit.group proc slide u

theorem compute_eq (h : Image disk m sp slide) (ok : check fileSize disk = true)
    (linked : GroupLink.Mapped proc slide) (v : ScalarLink.Valid slide) (a : Caller) :
    compute proc slide a m = SignatureExit.compute proc slide a m := by
  have same : entered slide a m = ChallengeInputs.entered proc slide a m := by
    simp only [entered,ChallengeInputs.entered,ChallengeInputs.hash,
      invoke_eq h ok (ImportLink.context linked.1) v]
  simp only [compute,same,SignatureExit.compute,SignatureExit.frameArgs,bind,Option.bind_assoc]

#print axioms read
#print axioms invoke_eq
#print axioms compute_eq
end Fastpq.Security.DeployHash
