import FastpqPayloadEncoder
import FastpqPayloadKey

/-! The tagged ordinary-key result supplies the 16-byte descriptor.
The subsequent writer prologue preserves it and the three external
ranges. Its actual save pairs supply the rows needed at return. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 780000
set_option maxRecDepth 16000

variable {disk : Stack} {s cache f : Nat} {a b c : CPU} {kp sigp tx : UInt64} {k sig : Bytes}

private theorem staged (x : Start disk s cache f a kp sigp tx k sig)
    (p : Key.Called s a b) :
    get b.mem (f+640) 16 = writeLE 8 kp.toNat ++ writeLE 8 33 ∧
    ∀ i, i < f+640 ∨ f+656 ≤ i → b.mem i = a.mem i := by
  rw [p.mem,p.x20,p.x23,show a.sp+168+8 = a.sp+176 by omega,x.ptr,x.len,
    x.sp,show f+560+80 = f+640 by omega]
  constructor
  · exact AffineFrame.read _ _ _ _ (by rw [List.length_append,CompactFields.width,CompactFields.width])
  · intro i h
    exact WideStack.outside _ _ _ i (by rw [List.length_append,CompactFields.width,CompactFields.width];omega)

private theorem held (key : Key.check disk = true) (x : Start disk s cache f a kp sigp tx k sig)
    (p : Key.Called s a b) (q : Init.Called s f b c) :
    Retained disk s cache f c.mem kp sigp tx k sig := by
  obtain ⟨desc,same⟩ := staged x p
  have rows : Rows f s c.mem kp tx :=
    ⟨q.saved.x22.trans (p.x22.trans x.x22),q.saved.x21.trans (p.x21.trans x.x21),
      q.saved.fp.trans (p.x29.trans x.fp),q.saved.lr.trans p.lr,
      (read fun i l _ => q.outside i (by omega)).trans desc⟩
  have quiet (i : Nat) (apart : i < f ∨ f+1056 ≤ i) : c.mem i = a.mem i :=
    (q.outside i (by omega)).trans (same i (by omega))
  have code (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) : c.mem i = a.mem i :=
    quiet i (by have := x.separate;omega)
  have ext (i : Nat) (atByte : External kp sigp tx i) : c.mem i = a.mem i :=
    quiet i (by have := x.clear atByte;omega)
  exact ⟨image x.image code,ready (Key.base key) x.image x.ready code,rows,
    (read fun i l h => ext i (.inl ⟨l,h⟩)).trans x.sigDesc,
    (read fun i l h => ext i (.inr (.inl ⟨l,h⟩))).trans x.tagged,
    (read fun i l h => ext i (.inr (.inr ⟨l,h⟩))).trans x.signature⟩

theorem launch (key : Key.check disk = true) (iv : Init.check disk = true)
    (x : Start disk s cache f a kp sigp tx k sig) :
    ∃ b c, Key.run s a = some b ∧ Key.Called s a b ∧ Init.run s b = some c ∧
      Init.Called s f b c ∧ Encoder disk s cache f c kp sigp tx k sig := by
  obtain ⟨b,go,p⟩ := Key.invoked key x.image x.pc x.tag
  have code (i : Nat) (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) : b.mem i = a.mem i :=
    (staged x p).2 i (by have := x.separate;omega)
  obtain ⟨c,next,q⟩ := Init.invoked iv (image x.image code) p.pc (p.sp.trans x.sp) x.separate
  have scratch : c.reg 19 = (f+720).toUInt64 := by
    rw [q.x19,p.x8,x.sp,show f+560+160 = f+720 by omega]
  have writer : Writer.Represents c.mem f (HashWriter.initial PaymentDigest.payment) :=
    ⟨q.start.iv,q.start.counter,by rw [q.start.used];rfl,rfl⟩
  exact ⟨b,c,go,p,next,q,q.pc,q.sp,q.x0.trans (p.x0.trans x.x21),q.x1,q.x2,q.x8,
    scratch,q.x20,q.x24.trans (p.x24.trans x.x24),q.fp,q.lr,writer,held key x p q⟩

#print axioms launch
end Fastpq.Security.PayloadNative
