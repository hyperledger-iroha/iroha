import FastpqDeployCallerRoute

/-! Memory at a verifier call with a packed key 16 bytes above the
incoming SP. Use the reached register bank and stack unchanged. The two
external buffers are placed independently, outside the caller's frame
and the scratch space reserved below it. -/
namespace Fastpq.Security.DeployNative
open DeployService (Inside Clear)
open DeployMach (image endVM)
open ImportLoader (platform)
open WideStack (Stack get sp)
open PlatformSlices (Live Public)
open GuardSave (Bank CPU)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open SignatureInput (Point decodePoint)
set_option maxHeartbeats 900000
set_option maxRecDepth 16000

def OffLibrary (cache p n : Nat) : Prop :=
  p+n ≤ platform cache ∨ platform cache+0x9554 ≤ p

def OffImages (s cache p n : Nat) : Prop :=
  (p+n ≤ s+image.text.vm ∨ s+endVM ≤ p) ∧ OffLibrary cache p n

/-- The signed-message view needs a representable one-past signature
address. The mapping gives the final 32 signature bytes read-only
permission. Its first half may overlap the message. -/
structure Frame (sp s cache : Nat) (r : Bank) : Prop where
  deep : 2576 ≤ sp
  room : sp+528 < 2^64
  aligned : sp%16 = 0
  stack : OffImages s cache (sp-2576) 3104
  nonzero : 0 < (r 1).toNat
  sigFits : (r 1).toNat+64 < 2^64
  msgFits : (r 2).toNat+32 ≤ 2^64
  signature : OffImages s cache (r 1).toNat 64
  message : OffImages s cache (r 2).toNat 32
  sigApart : (r 1).toNat+64 ≤ sp-2576 ∨ sp+528 ≤ (r 1).toNat
  msgApart : (r 2).toNat+32 ≤ sp-2576 ∨ sp+528 ≤ (r 2).toNat
  distinct : (r 1).toNat+64 ≤ (r 2).toNat ∨ (r 2).toNat+32 ≤ (r 1).toNat+32

variable {s cache : Nat} {k sig : Bytes} {msg : Hash} {q : Point} {t : CPU}

private def Region (t : CPU) (i : Nat) : Prop :=
  (t.sp-2576 ≤ i ∧ i < t.sp+528) ∨
  ((t.reg 1).toNat ≤ i ∧ i < (t.reg 1).toNat+64) ∨
  ((t.reg 2).toNat ≤ i ∧ i < (t.reg 2).toNat+32)

private theorem outside (frame : Frame t.sp s cache t.reg)
    (i : Nat) (hi : Region t i) :
    ¬ Inside s i ∧ (i < platform cache ∨ platform cache+0x9554 ≤ i) := by
  have low := frame.deep
  unfold Inside
  rcases hi with hit|hit|hit
  · have a := frame.stack
    unfold OffImages OffLibrary at a
    omega
  · have a := frame.signature
    unfold OffImages OffLibrary at a
    omega
  · have a := frame.message
    unfold OffImages OffLibrary at a
    omega

/-- The deployed BL has already supplied the argument registers.
All the address, byte and point facts use that one CPU state. -/
theorem space (frame : Frame t.sp s cache t.reg)
    (key : get t.mem (t.reg 0).toNat 96 = DeployConsumer.encoding q ++ k)
    (signature : get t.mem (t.reg 1).toNat 64 = sig)
    (message : get t.mem (t.reg 2).toNat 32 = msg.toList)
    (length : (t.reg 3).toNat = 32) (point : decodePoint k = some q)
    (base : (t.reg 0).toNat = t.sp+16) :
    ∃ (al : t.sp % 16 = 0) (deep : 2560 ≤ t.sp) (fit : t.sp < 2^64),
      let a := DeployVerify.caller t al deep fit
      Clear a s cache ∧ DeployPadReturn.Space a s cache ∧ DeploySig.Space a s cache ∧
      ChallengeInputs.Borrow a t.mem sig k msg.toList ∧ SignatureExit.coordinates a t.mem = q ∧
      ReturnFrame.SignatureSafe a := by
  have low := frame.deep
  have upper := frame.room
  have deep : 2560 ≤ t.sp := by omega
  have fit : t.sp < 2^64 := by omega
  let a := DeployVerify.caller t frame.aligned deep fit
  have top : a.sp = t.sp := rfl
  have pos : sp a = t.sp-864 := by unfold sp; omega
  have pk : (a.reg 0).toNat = t.sp+16 := base
  have ps : (a.reg 1).toNat = (t.reg 1).toNat := rfl
  have pm : (a.reg 2).toNat = (t.reg 2).toNat := rfl
  have live (i : Nat) (hi : Live a i) : Region t i := by
    unfold Live Public PlatformBorrow.sigPtr PlatformBorrow.keyPtr PlatformBorrow.msgPtr at hi
    rw [pos,pk,ps,pm] at hi
    unfold Region
    omega
  have area (i : Nat) (lo : sp a-1696 ≤ i) (hi : i < sp a+641) : Region t i :=
    .inl (by omega)
  have span (i : Nat) (hi : DeploySig.Span a i) : Region t i := by
    unfold DeploySig.Span at hi
    rw [ps,pk] at hi
    unfold Region
    omega
  have sf := frame.sigFits
  have mf := frame.msgFits
  have sa := frame.sigApart
  have ma := frame.msgApart
  obtain ⟨x,y,z⟩ := DeployVerify.unpack key (SignatureInput.strict point).1
  obtain ⟨xs,ys,form⟩ := AffineArgs.decoded point
  refine ⟨frame.aligned,deep,fit,
    ⟨fun i hi => (outside frame i (live i hi)).1,
      fun i hi => (outside frame i (live i hi)).2⟩,
    ⟨by change 1696 ≤ sp a; omega,by change sp a+641 < 2^64; omega,
      fun i lo hi => (outside frame i (area i lo hi)).1,
      fun i lo hi => (outside frame i (area i lo hi)).2⟩,
    ⟨by rw [pk]; omega,by rw [ps]; omega,
      fun i hi => (outside frame i (span i hi)).1,
      fun i hi => (outside frame i (span i hi)).2,?_,?_⟩,
    ⟨?_,?_,?_,?_,length,signature,z,message⟩,?_,?_⟩
  · intro i hi
    have sep := frame.distinct
    change DeploySig.Span a i at hi
    change ¬ Live a i
    unfold DeploySig.Span at hi
    unfold Live Public PlatformBorrow.sigPtr PlatformBorrow.keyPtr PlatformBorrow.msgPtr
    rw [ps,pk] at hi
    rw [pos,pk,ps,pm]
    omega
  · intro i hi
    change DeploySig.Span a i at hi
    unfold DeploySig.Span at hi
    rw [ps,pk] at hi
    change i < sp a-1696 ∨ sp a+641 ≤ i
    omega
  · change 1344 ≤ t.sp; omega
  · unfold ChallengeInputs.below DeployVerify.caller; dsimp; omega
  · unfold ChallengeInputs.below DeployVerify.caller; dsimp; omega
  · unfold ChallengeInputs.below DeployVerify.caller; dsimp; omega
  · simp only [SignatureExit.coordinates,DeployVerify.caller,x,y,
      AffineArgs.read _ xs,AffineArgs.read _ ys]
    exact form.symm
  · unfold ReturnFrame.SignatureSafe DeployVerify.caller; dsimp; omega

#print axioms space
end Fastpq.Security.DeployNative
