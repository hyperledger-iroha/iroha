import FastpqDeployNormalWrapperCode

/-! At the six-word setup the caller's frame pointer is SP+480.
The SUB computes the message address SP+360. Only two paired stores
below the caller's SP can change memory before dispatcher entry. -/
namespace Fastpq.Security.DeployFlow.Normal
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployService (Locations)
open DeployAdmission (Ready Incoming Output Prepared)
open NoritoProof (Bytes)
open SourceAdmission (Hash)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 1000000
set_option maxRecDepth 25000

structure Before (s cache : Nat) (a : CPU) (kp sigp : UInt64)
    (k sig : Bytes) (msg : Hash) : Prop where
  frame : DeployNative.Frame (a.sp-64-528) s cache
    (set (set a.reg 1 sigp) 2 (a.sp+360).toUInt64)
  fp : (a.reg 29).toNat = a.sp+480
  stackFits : a.sp+496 < 2^64
  away : a.sp+496 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ a.sp-64
  sigFits : (a.reg 21).toNat+456+16 ≤ 2^64
  descApart : (a.reg 21).toNat+456+16 ≤ a.sp-64-96 ∨ a.sp ≤ (a.reg 21).toNat+456
  sigApart : sigp.toNat+64 ≤ a.sp-64 ∨ a.sp ≤ sigp.toNat
  keyFits : kp.toNat+33 ≤ 2^64
  keyApart : kp.toNat+33 ≤ a.sp-64-528-2576 ∨ a.sp ≤ kp.toNat
  sigDesc : get a.mem ((a.reg 21).toNat+456) 16 = writeLE 8 sigp.toNat ++ writeLE 8 64
  keyDesc : get a.mem (a.sp+80) 16 = writeLE 8 kp.toNat ++ writeLE 8 33
  tagged : get a.mem kp.toNat 33 = 0 :: k
  signature : get a.mem sigp.toNat 64 = sig
  message : get a.mem (a.sp+360) 32 = msg.toList

structure Entered (disk : Stack) (s cache : Nat) (a b : CPU) (kp sigp : UInt64)
    (k sig : Bytes) (msg : Hash) : Prop where
  image : Image disk b.mem (b.sp-528-1216) s
  ready : Ready disk b.mem s cache
  pos : b.pc = DeployAdmission.pc s 0
  input : Incoming s cache b kp sigp k sig msg
  stack : b.sp = a.sp-64
  mem : b.mem = saved s a
  x8 : (b.reg 8).toNat = b.sp
  x19 : b.reg 19 = (a.sp+160).toUInt64
  link : (b.reg 30).toNat = s+0x107d7e54c
  output : Output s (b.reg 8)

variable {disk : Stack} {s cache : Nat} {a : CPU} {kp sigp : UInt64} {k sig : Bytes} {msg : Hash}

private theorem input {b : CPU} (args : Before s cache a kp sigp k sig msg)
    (stack : b.sp = a.sp-64)
    (x0 : (b.reg 0).toNat = (a.reg 21).toNat+456)
    (x1 : (b.reg 1).toNat = a.sp+80)
    (h2 : b.reg 2 = (a.sp+360).toUInt64) (x3 : (b.reg 3).toNat = 32)
    (keep : ∀ i, i < a.sp-64 ∨ a.sp ≤ i → b.mem i = a.mem i) :
    Incoming s cache b kp sigp k sig msg := by
  have h := args.stackFits
  have sf := args.sigFits
  have da := args.descApart
  have ka := args.keyApart
  have x2 : (b.reg 2).toNat = a.sp+360 := by rw [h2]; exact GuardPowerBytes.repr (by omega)
  have read (p n : Nat) (sep : p+n ≤ a.sp-64 ∨ a.sp ≤ p) : get b.mem p n = get a.mem p n := by
    apply List.map_congr_left
    intro i hi
    exact keep _ (by have := List.mem_range.mp hi; omega)
  obtain ⟨tag,key⟩ := Prepared.splitKey args.tagged
  have ds : get b.mem (b.reg 0).toNat 16 = writeLE 8 sigp.toNat ++ writeLE 8 64 := by
    rw [x0,read _ _ (by omega),args.sigDesc]
  have dk : get b.mem (b.reg 1).toNat 16 = writeLE 8 kp.toNat ++ writeLE 8 33 := by
    rw [x1,read _ _ (by omega),args.keyDesc]
  obtain ⟨ps,ls⟩ := Prepared.descriptor (by decide) ds
  obtain ⟨pk,lk⟩ := Prepared.descriptor (by decide) dk
  refine ⟨?_,⟨by omega,by omega,by omega,
    by omega,by omega,ps,ls,pk,lk,?_⟩,args.keyFits,by omega,?_,?_,?_,x3⟩
  · rw [stack]; exact DeployAdmission.reframe args.frame rfl h2
  · rw [keep _ (by omega),tag]
  · rw [read _ _ (by omega),key]
  · rw [read _ _ args.sigApart,args.signature]
  · rw [x2,read _ _ (by omega),args.message]

theorem arrived (ok : check disk = true) (l : Locations s cache)
    (img : Image disk a.mem (a.sp-64-528-1216) s) (ready : Ready disk a.mem s cache)
    (pos : a.pc = s+entry) (args : Before s cache a kp sigp k sig msg) :
    ∃ b, enter s a = some b ∧ Entered disk s cache a b kp sigp k sig msg := by
  let b := initial s a
  have h := args.stackFits
  have deep := args.frame.deep
  have stack : b.sp = a.sp-64 := rfl
  have away := args.away
  have sf := args.sigFits
  have x0 : (b.reg 0).toNat = (a.reg 21).toNat+456 := GuardPowerBytes.repr (by omega)
  have x1 : (b.reg 1).toNat = a.sp+80 := GuardPowerBytes.repr (by omega)
  have x8 : (b.reg 8).toNat = b.sp := GuardPowerBytes.repr (by omega)
  have keep (i : Nat) (sep : i < a.sp-64 ∨ a.sp ≤ i) : b.mem i = a.mem i := by
    change saved s a i = _
    simp (disch := simp only [CompactFields.width];omega) only
      [saved,ReturnSave.store,ChallengeStack.pair,WideStack.outside]
  have keepImage : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → b.mem i = a.mem i :=
    fun i lo hi => keep i (by omega)
  have lim : s+0x118d08000 ≤ 2^64 := l.fit
  refine ⟨b,enter_eq ok img pos args.fp,
    ⟨img.accepted,img.layout,img.text.afterReturn keepImage⟩,
    DeployBind.moved (DeployAdmission.base (base ok)) l.page l.fit ready keepImage,
    rfl,?_,stack,rfl,x8,rfl,GuardPowerBytes.repr (by omega),?_⟩
  · exact input args stack x0 x1 rfl rfl keep
  · unfold Output
    omega

#print axioms arrived
end Fastpq.Security.DeployFlow.Normal
