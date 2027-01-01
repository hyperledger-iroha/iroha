import FastpqAuthorityReplies
import FastpqAuthorityCompare

/-! The comparison's zero low word identifies the parsed key with
the witness. The descriptor stores leave that key in place, and the
callee's saved pairs supply the ordinary caller's register values. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack)
open NoritoProof (Bytes)
set_option maxRecDepth 20000
set_option maxHeartbeats 950000

theorem settled {a b c d e : CPU} {disk : Stack} {s cache f : Nat}
    {sigp tx : UInt64} {sig k : Bytes} {m : IteratorMapping.Process}
    (ok : Checked disk) (x : Initial disk s cache f a sigp tx sig)
    (parsed : Parsed s f sigp tx a b k) (valid : Gate.Valid b)
    (fit : (Gate.pointer b).toNat+33 ≤ 2^64)
    (away : (Gate.pointer b).toNat+33 ≤ f+560-64-528-2576 ∨ f+1056 ≤ (Gate.pointer b).toNat)
    (ret : Compare.Returned s cache m b c d) (hit : (d.reg 0).toUInt32 = 0)
    (done : Decode.Returned d e) :
    PayloadNative.Start disk s cache f e (Gate.pointer b) sigp tx k sig := by
  have sp := ret.sp.trans parsed.sp
  have unchanged (i : Nat) (out : i < f ∨ f+1056 ≤ i) : e.mem i = b.mem i := by
    rw [done.outside i (by omega),ret.mem]
  have keep := parsed.keep.trans (x.borrow unchanged)
  have tagged := (Compare.tagged valid ret parsed.witness).mp hit
  have frame := x.frame
  refine ⟨keep.image x.image,PayloadNative.ready ok.prior.base x.image x.ready keep.code,?_,
    by rw [done.sp,sp],?_,x.fits,x.away,?_,?_,?_,?_,?_,?_,?_,
    x.sigFits,fit,x.descApart,away,x.sigApart,
    (PayloadNative.read keep.descriptor).trans x.sigDesc,?_,
    (PayloadNative.read keep.signature).trans x.signature⟩
  · have lim : s+0x118d08000 ≤ 2^64 := x.image.layout.fits
    rw [done.pc,ret.mem,sp]
    change (DeployFlow.Digest.load b.mem (f+552)).toNat = _
    rw [parsed.saved30,GuardPowerBytes.repr (by omega)]
  · exact ⟨frame.deep,frame.room,frame.aligned,frame.stack,frame.nonzero,
      frame.sigFits,frame.msgFits,frame.signature,frame.message,frame.sigApart,
      frame.msgApart,frame.distinct⟩
  · rw [done.x21,ret.mem,sp]; exact parsed.saved21
  · rw [done.x22,ret.mem,sp]; exact parsed.saved22
  · rw [done.x24,ret.mem,sp]; exact parsed.saved24
  · rw [done.x29,ret.mem,sp]; exact parsed.saved29
  · rw [done.sp]; exact done.tag
  · rw [done.sp]; exact done.ptr.trans ret.x21
  · rw [done.sp]; exact done.len.trans ret.x24
  · exact (PayloadNative.read fun i lo hi => unchanged i (by omega)).trans tagged

#print axioms settled
end Fastpq.Security.AuthorityNative
