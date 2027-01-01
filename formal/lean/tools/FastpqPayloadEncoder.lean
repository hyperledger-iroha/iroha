import FastpqPayloadHold
import FastpqPayloadWriter
import FastpqPayloadMove

/-! At the call to the bare encoder, expose the exact writer and
transaction arguments. A normal response is an open contract about
streaming writes and ABI preservation, with no output digest. A
different status byte follows the error successor. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open PaymentDigest (payment)
set_option maxHeartbeats 960000
set_option maxRecDepth 20000

structure Encoder (disk : Stack) (s cache f : Nat) (b : CPU) (kp sigp tx : UInt64)
    (k sig : Bytes) : Prop where
  pc : b.pc = s+0x106aefd38
  sp : b.sp = f
  obj : b.reg 0 = tx
  writer : b.reg 1 = f.toUInt64
  flags : b.reg 2 = 2
  result : b.reg 8 = (f+208).toUInt64
  scratch : b.reg 19 = (f+720).toUInt64
  base : b.reg 20 = f.toUInt64
  dst : b.reg 24 = (f+920).toUInt64
  fp : b.reg 29 = (f+544).toUInt64
  link : b.reg 30 = (s+0x105169b94).toUInt64
  state : Writer.Represents b.mem f (HashWriter.initial payment)
  retained : Retained disk s cache f b.mem kp sigp tx k sig

/-- A response to the encoder call. The nonvolatile registers include
the result pointer. The encoder may use arbitrary lower scratch subject
to the image and the three read-only input ranges. -/
structure Back (s f : Nat) (kp sigp tx : UInt64) (b c : CPU) : Prop where
  pc : c.pc = (b.reg 30).toNat
  sp : c.sp = b.sp
  regs : ∀ i, 19 ≤ i → i ≤ 29 → c.reg i = b.reg i
  keep : Preserved s f kp sigp tx b.mem c.mem

structure Encoded (s f : Nat) (kp sigp tx : UInt64) (b c : CPU) (ws : List Bytes) : Prop
    extends Back s f kp sigp tx b c where
  tag : c.mem (b.reg 8).toNat = 255
  state : Writer.Represents c.mem (b.reg 1).toNat (HashWriter.feed payment ws)

structure Finalizer (disk : Stack) (s cache f : Nat) (b : CPU) (kp sigp tx : UInt64)
    (k sig : Bytes) (ws : List Bytes) : Prop where
  pc : b.pc = s+0x107d9da7c
  sp : b.sp = f
  out : (b.reg 0).toNat = f+208
  input : (b.reg 1).toNat = f+304
  scratch : b.reg 19 = (f+720).toUInt64
  base : b.reg 20 = f.toUInt64
  tag : b.reg 21 = 255
  dst : b.reg 24 = (f+920).toUInt64
  link : b.reg 30 = (s+0x105169c70).toUInt64
  state : Writer.Represents b.mem (f+304) (HashWriter.feed payment ws)
  retained : Retained disk s cache f b.mem kp sigp tx k sig

variable {disk : Stack} {s cache f : Nat} {a b c : CPU} {kp sigp tx : UInt64}
  {k sig : Bytes} {ws : List Bytes}

theorem bound (chunks : List Bytes) : (HashWriter.feed payment chunks).pending.length ≤ 128 := by
  rw [HashWriter.feed_eq]
  exact (HashWriter.drained payment _ _ _).1

theorem Encoder.position (e : Encoder disk s cache f b kp sigp tx k sig)
    (r : Back s f kp sigp tx b c) : c.pc = s+0x105169b94 ∧ c.sp = f := by
  have := e.retained.executable.layout.fits
  exact ⟨by rw [r.pc,e.link,GuardPowerBytes.repr (by omega)],r.sp.trans e.sp⟩

theorem Encoder.refusal (ok : Copy.check disk = true) (x : Start disk s cache f a kp sigp tx k sig)
    (e : Encoder disk s cache f b kp sigp tx k sig) (r : Back s f kp sigp tx b c)
    (flag : c.mem (b.reg 8).toNat ≠ 255) :
    ∃ d, Copy.run s c = some d ∧ d.pc = s+0x105169ba0 ∧ d.mem = c.mem := by
  have := x.fits
  obtain ⟨pc,sp⟩ := e.position r
  rw [e.result,GuardPowerBytes.repr (by omega),← sp] at flag
  obtain ⟨d,r,p,_,m,_⟩ := Copy.refused ok (image e.retained.executable r.keep.code) pc flag
  exact ⟨d,r,p,m⟩

theorem Encoder.next (ok : Copy.check disk = true) (x : Start disk s cache f a kp sigp tx k sig)
    (e : Encoder disk s cache f b kp sigp tx k sig) (r : Encoded s f kp sigp tx b c ws) :
    ∃ d, Copy.run s c = some d ∧ Copy.Called s c d ∧
      Finalizer disk s cache f d kp sigp tx k sig ws := by
  have := x.fits
  obtain ⟨pc,sp⟩ := e.position r.toBack
  have tag := r.tag
  have rep := r.state
  rw [e.result,GuardPowerBytes.repr (by omega),← sp] at tag
  rw [e.writer,GuardPowerBytes.repr (by omega),← sp] at rep
  have fp : c.reg 29 = (c.sp+544).toUInt64 := by rw [r.regs _ (by decide) (by decide),e.fp,sp]
  obtain ⟨d,step,p⟩ := Copy.invoked ok (image e.retained.executable r.keep.code) pc
    (by omega) fp tag
  have keep : Preserved s f kp sigp tx c.mem d.mem :=
    x.keep (fun i h => p.outside i (by omega))
  have moved := Writer.moved rep (bound ws) p.copied
  have regs (i : Nat) (lo : 19 ≤ i) (hi : i ≤ 29) (diff : i ≠ 21) : d.reg i = b.reg i :=
    (p.regs i (by omega) (by omega) diff (by omega)).trans (r.regs i lo hi)
  rw [sp] at moved
  exact ⟨d,step,p,p.pc,p.stack.trans sp,by rw [p.x0,sp],by rw [p.x1,sp],
    (regs 19 (by decide) (by decide) (by decide)).trans e.scratch,
    (regs 20 (by decide) (by decide) (by decide)).trans e.base,p.x21,
    (regs 24 (by decide) (by decide) (by decide)).trans e.dst,p.link,moved,
    e.retained.transfer (Copy.base ok) (r.keep.trans keep)⟩

#print axioms bound
#print axioms Encoder.position
#print axioms Encoder.refusal
#print axioms Encoder.next
end Fastpq.Security.PayloadNative
