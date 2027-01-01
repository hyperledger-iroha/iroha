import FastpqPayloadWorkspace
import FastpqPayloadFrame
import FastpqPayloadMiddle
import FastpqPayloadResponses

/-! The second writer move preserves the feed representation. At memcpy,
exhibit one admissible reply and quantify over every reply preserving the
referenced external bytes below the callee stack. The next machine state
is at the compression call, before its result. -/
namespace Fastpq.Security.PayloadNative
open WideStack (Stack)
open GuardSave (CPU)
open NoritoProof (Bytes)
open PaymentDigest (payment)
set_option maxHeartbeats 960000
set_option maxRecDepth 22000

variable {disk : Stack} {s cache f : Nat} {a b c d : CPU} {kp sigp tx : UInt64}
  {k sig : Bytes} {ws : List Bytes}

theorem Finalizer.enter (ok : Frame.check disk = true)
    (x : Start disk s cache f a kp sigp tx k sig)
    (v : Finalizer disk s cache f b kp sigp tx k sig ws) :
    ∃ c, Frame.run s b = some c ∧ Frame.Entered s (f-512) b c ∧
      Workspace disk s cache f c kp sigp tx k sig ∧ c.pc = s+0x107d9dad0 ∧
      Writer.Represents c.mem c.sp (HashWriter.feed payment ws) := by
  have depth := x.space.1
  have cap := x.fits
  have sp := v.sp
  obtain ⟨c,run,e⟩ := Frame.invoked (f:=f-512) ok v.retained.executable v.pc
    (by omega) (by omega) (by rw [sp,v.out]) (by rw [sp,v.input])
  have cs := e.sp
  have keep : Preserved s f kp sigp tx b.mem c.mem :=
    x.keep (fun i h => e.outside i (by omega))
  have move := e.copied
  rw [sp,← cs] at move
  have dst : b.reg 0 = (c.sp+720).toUInt64 := by
    rw [← (show (b.reg 0).toNat = c.sp+720 by rw [v.out];omega)]
    simp
  refine ⟨c,run,e,⟨by omega,e.x19.trans dst,?_,?_,
    (e.regs 21 (by decide) (by decide)).trans v.tag,
    (e.regs 24 (by decide) (by decide)).trans v.dst,?_,?_,?_,
    v.retained.transfer (Frame.base ok) keep⟩,e.pc,Writer.moved v.state (bound ws) move⟩
  · rw [cs,e.x20]
  · rw [cs,e.fp]
  · rw [cs,e.saved19,v.scratch]
  · rw [cs,e.saved20,v.base]
  · rw [cs,e.saved30,v.link]

private theorem arguments (rep : Writer.Represents c.mem c.sp (HashWriter.feed payment ws))
    (p : Middle.Called s c d) : Arguments s d ws := by
  have len : Middle.used c = (HashWriter.feed payment ws).pending.length := rep.used
  have widen : (Middle.used c).toUInt64 = (c.mem (c.sp+200)).toUInt64 := by
    unfold Middle.used
    apply UInt64.toNat_inj.mp
    rw [GuardPowerBytes.repr (by have := (c.mem (c.sp+200)).toNat_lt;omega)]
    simp
  refine ⟨p.pc,p.x0.trans p.sp.symm,by rw [p.x1,p.sp],p.x2,p.x3,p.link,?_,?_,?_,?_⟩
  · rw [p.x0,p.chain,rep.chain]
  · rw [p.x0,p.counter,widen,Writer.counter rep]
  · rw [p.x1,p.block,len,rep.pending]
    rfl
  · rw [p.sp,p.cleared]

theorem Workspace.invoke (ok : Middle.check disk = true)
    (x : Start disk s cache f a kp sigp tx k sig)
    (w : Workspace disk s cache f c kp sigp tx k sig)
    (pc : c.pc = s+0x107d9dad0)
    (rep : Writer.Represents c.mem c.sp (HashWriter.feed payment ws)) :
    ∃ call, Middle.start s c = some call ∧ Middle.Issued s c call ∧
      (∃ ret, Middle.Reply call ret ∧ Lower kp sigp tx c.sp call ret) ∧
      ∀ ret, Middle.Reply call ret → Lower kp sigp tx c.sp call ret →
        ∃ d, Middle.resume s ret = some d ∧ Middle.Called s c d ∧
          Workspace disk s cache f d kp sigp tx k sig ∧ Arguments s d ws := by
  have frame := w.frame
  have cap := x.fits
  have low : (c.reg 20).toNat = c.sp := by rw [w.base,GuardPowerBytes.repr (by omega)]
  have used : Middle.used c ≤ 128 := by rw [Middle.used,rep.used];exact bound ws
  have sep := w.apart x
  obtain ⟨call,run,init,resume⟩ := Middle.invoked ok w.retained.executable pc
    (by omega) low sep used
  obtain ⟨t,reply,same⟩ := reply_exists init used sep
  refine ⟨call,run,init,⟨t,reply,fun i lo _ => same i lo⟩,?_⟩
  intro ret result outside
  obtain ⟨d,step,p,lower⟩ := resume ret result
  have keep : Preserved s f kp sigp tx c.mem d.mem :=
    w.protect x p.code (fun i lo ext => lower i lo (outside i lo ext)) p.outside
  exact ⟨d,step,p,w.kept (Middle.base ok) p.sp p.regs keep
    (fun i lo _ => p.outside i (by omega)),arguments rep p⟩

#print axioms Finalizer.enter
#print axioms Workspace.invoke
end Fastpq.Security.PayloadNative
