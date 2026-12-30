import FastpqDeployConsumerResume
import FastpqSignatureExit

/-! Recover the two affine coordinates and the three live slices at the
daemon call. The argument registers must name the original buffers.
Equality of their contents alone would not establish stack separation. -/
namespace Fastpq.Security.DeployVerify
open DeployConsumer
open GuardSave (CPU Bank)
open WideStack (Stack get)
open SourceAdmission (Hash)
open NoritoProof (Bytes)
open SignatureInput (Point decodePoint verifyEd)
open ScalarMachine (Caller)
open DecoderRefinement (writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 900000
variable {disk m : Stack} {sp slide : Nat} {r : Bank} {a b : CPU}
  {k sig : Bytes} {msg : Hash} {q : Point}

private theorem movedPointers {bytes : Bytes}
    (h : Image disk a.mem sp slide) (args : Args k sig bytes a.mem sp slide r)
    (pre : ForCopy sp slide r q a) (call : dispatch slide a = some b) :
    b.reg 1 = r 1 ∧ b.reg 2 = r 2 := by
  have stk := pre.stack
  have room := h.layout.room
  have len := args.keyWidth
  have cap := args.key.fits
  have sep := args.key.apart
  obtain ⟨t,run,_,out⟩ := DeployConsumerPack.executed (ptr:=(a.reg 25).toNat)
    (h.block 534 29 (by decide)) (by omega) (by rw [pre.key];omega)
    (by rw [pre.key];omega) pre.point (key:=k) (by rw [pre.key,← len];exact args.key.value)
  have same : Outside sp a.mem t := fun i hi => out i (by omega)
  let u : CPU := {a with mem := t,pc := a.pc+4*29}
  have pos : u.pc = pc slide 563 := by change a.pc+4*29 = _;rw [pre.pc_eq];rfl
  rw [dispatch,DeployStrictExit.selected (show a.pc = pc slide 534 ∧ (a.reg 27).toNat = a.sp+112 from
      ⟨pre.pc_eq,pre.target⟩),run,Option.bind_some] at call
  change send slide u = some b at call
  rw [sent (a:=u) (h.kept same) pos] at call
  cases call
  exact ⟨pre.sig,pre.msg⟩

theorem pointers {bytes : Bytes} (h : Image disk m sp slide)
    (args : Args k sig bytes m sp slide r)
    {v w : DeployDalekCaller.Volatile} {slots : KeySchedule.Slots} {tmp : Stack} {regs : Bank}
    (reached : toVerifier m sp slide r v w slots tmp regs = some b) :
    b.reg 1 = r 1 ∧ b.reg 2 = r 2 := by
  obtain ⟨u,q,e,out,arg,img,point,_⟩ := coordinates h args (passed h args reached) v w
  obtain ⟨c,construct,post⟩ := exposed img out point slots tmp regs
  obtain ⟨d,pop,pre,argD,imgD⟩ := restored img arg out post
  simp only [toVerifier,e,bind,Option.bind_some,out.position,out.stack,and_self,↓reduceIte,
    construct,pop] at reached
  exact movedPointers imgD argD pre reached

theorem unpack {p : Nat} (key : get m p 96 = encoding q ++ k) (len : k.length = 32) :
    get m p 32 = writeLE 32 q.x ∧ get m (p+32) 32 = writeLE 32 q.y ∧
    get m (p+64) 32 = k := by
  have size : (encoding q ++ k).length = 96 := by rw [List.length_append,DeployConsumer.size,len]
  have read : get m p (encoding q ++ k).length = encoding q ++ k := by rw [size,key]
  have x := DeployFile.slice read 0 32 (by omega)
  have y := DeployFile.slice read 32 32 (by omega)
  have z := DeployFile.slice read 64 32 (by omega)
  rw [List.drop_zero,List.take_append_of_le_length (by rw [DeployConsumer.size];omega),
    encoding,List.take_append_of_le_length (by rw [CompactFields.width];omega),
    List.take_of_length_le (by rw [CompactFields.width];omega)] at x
  have dropX : ((writeLE 32 q.x) ++ (writeLE 32 q.y ++ k)).drop 32 = writeLE 32 q.y ++ k := by
    simpa only [CompactFields.width] using List.drop_left (l₁ := writeLE 32 q.x) (l₂ := writeLE 32 q.y ++ k)
  rw [encoding,List.append_assoc,dropX] at y
  rw [List.take_append_of_le_length (by rw [CompactFields.width];omega),
    List.take_of_length_le (by rw [CompactFields.width];omega)] at y
  rw [← DeployConsumer.size q,List.drop_left,List.take_of_length_le (by omega)] at z
  exact ⟨x,y,z⟩

/-- Keep the actual SP and registers as the scalar machine's entry. -/
def caller (b : CPU) (aligned : b.sp % 16 = 0) (depth : 2560 ≤ b.sp) (fit : b.sp < 2^64) :
    Caller := ⟨b.sp,aligned,by omega,fit,b.reg⟩

theorem borrowed (h : Image disk b.mem sp slide)
    (args : Args k sig msg.toList b.mem sp slide r)
    (entry : AtVerifier k sig msg.toList sp slide r q b) (ok : decodePoint k = some q)
    (ptr : b.reg 1 = r 1 ∧ b.reg 2 = r 2) :
    ∃ (aligned : b.sp % 16 = 0) (depth : 2560 ≤ b.sp) (fit : b.sp < 2^64),
      let c := caller b aligned depth fit
      ChallengeInputs.Borrow c b.mem sig k msg.toList ∧
      SignatureExit.coordinates c b.mem = q ∧ ReturnFrame.SignatureSafe c := by
  have stk := entry.stack
  have lo := h.layout.low
  have hi := h.layout.room
  have al := h.layout.aligned
  have len : msg.toList.length = 32 := by simp
  have s := args.signature.apart
  have sf := args.signature.fits
  have t := args.message.apart
  have tf := args.message.fits
  rw [args.sigWidth,← ptr.1] at s sf
  rw [len,← ptr.2] at t tf
  obtain ⟨x,y,z⟩ := unpack entry.key args.keyWidth
  obtain ⟨xs,ys,point⟩ := AffineArgs.decoded ok
  have p := entry.buffer
  refine ⟨by omega,by omega,by omega,⟨?_,?_,?_,?_,entry.length.trans len,
    entry.signature,z,?_⟩,?_,?_⟩
  · change 1344 ≤ b.sp;omega
  · unfold ChallengeInputs.below caller;dsimp;omega
  · unfold ChallengeInputs.below caller;dsimp;omega
  · unfold ChallengeInputs.below caller;dsimp;omega
  · have e := entry.message;rw [len] at e;exact e
  · simp only [SignatureExit.coordinates,caller,x,y,AffineArgs.read _ xs,AffineArgs.read _ ys]
    exact point.symm
  · unfold ReturnFrame.SignatureSafe caller;dsimp;omega

#print axioms pointers
#print axioms unpack
#print axioms borrowed
end Fastpq.Security.DeployVerify
