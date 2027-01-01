import FastpqAuthorityInitial
import FastpqDeployNormalStep

/-! Transfer the dispatcher input to ordinary admission only on the
branch that passes the transaction itself. The input leaves the tag,
prepared pointer and eligibility tests to the code. -/
namespace Fastpq.Security.AuthorityNative.Route
open GuardSave (CPU set)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open DeployFlow.Normal
set_option maxHeartbeats 880000
set_option maxRecDepth 20000

structure Input (disk : Stack) (s cache f : Nat) (a : CPU) (sigp : UInt64)
    (sig : Bytes) : Prop where
  image : DeployConsumer.Image disk a.mem (f+560-64-528-1216) s
  ready : DeployAdmission.Ready disk a.mem s cache
  pc : a.pc = s+Step.entry
  sp : a.sp = f+3792
  room : Step.Room s a
  frame : DeployNative.Frame (f+560-64-528) s cache
    (set (set a.reg 1 sigp) 2 (f+920).toUInt64)
  fits : f+1056 < 2^64
  away : f+1056 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ f-512
  sigFits : (Step.tx a.mem (a.reg 1).toNat).toNat+456+16 ≤ 2^64
  descApart : (Step.tx a.mem (a.reg 1).toNat).toNat+456+16 ≤ f-512 ∨
    f+1056 ≤ (Step.tx a.mem (a.reg 1).toNat).toNat+456
  sigApart : sigp.toNat+64 ≤ f-512 ∨ f+1056 ≤ sigp.toNat
  descClear : Step.Clear a.sp ((Step.tx a.mem (a.reg 1).toNat).toNat+456) 16
  sigClear : Step.Clear a.sp sigp.toNat 64
  sigDesc : get a.mem ((Step.tx a.mem (a.reg 1).toNat).toNat+456) 16 =
    writeLE 8 sigp.toNat ++ writeLE 8 64
  signature : get a.mem sigp.toNat 64 = sig
  slot : get a.mem (s+0x117e8c4e8) 8 = writeLE 8 (DispatchMemcmpLink.entry cache)

theorem entered {disk : Stack} {s cache f : Nat} {a : CPU} {sigp : UInt64} {sig : Bytes}
    (ok : Step.check disk = true) (x : Input disk s cache f a sigp sig) :
    ∃ b, Step.run s a = some b ∧ Step.Selected s a b ∧
      (Step.verify a → Step.direct a →
        Initial disk s cache f b sigp (Step.tx a.mem (a.reg 1).toNat) sig) := by
  obtain ⟨b,run,selected,img⟩ := Step.executed ok x.image x.pc x.room
  refine ⟨b,run,selected,?_⟩
  intro verify direct
  obtain ⟨pc,_,_,arg⟩ := selected.normal verify direct
  have saved (i : Nat) (gap : i < a.sp-96 ∨ a.sp ≤ i) : b.mem i = a.mem i := by
    rw [selected.mem]
    exact Step.outside a i x.room.depth gap
  have code (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
      b.mem i = a.mem i := saved i (by have := x.room.off;omega)
  have kept {p n : Nat} (clear : Step.Clear a.sp p n) :
      get b.mem p n = get a.mem p n :=
    PayloadNative.read fun i lo hi => saved i (by unfold Step.Clear at clear;omega)
  have frame := x.frame
  exact ⟨img,PayloadNative.ready (Step.base ok) x.image x.ready code,pc,
    by have := selected.sp;have := x.sp;omega,
    ⟨frame.deep,frame.room,frame.aligned,frame.stack,frame.nonzero,frame.sigFits,
      frame.msgFits,frame.signature,frame.message,frame.sigApart,frame.msgApart,frame.distinct⟩,
    x.fits,x.away,arg,x.sigFits,x.descApart,x.sigApart,
    (kept x.descClear).trans x.sigDesc,(kept x.sigClear).trans x.signature,
    (PayloadNative.read fun i lo hi => code i (by omega) (by omega)).trans x.slot⟩

#print axioms entered
end Fastpq.Security.AuthorityNative.Route
