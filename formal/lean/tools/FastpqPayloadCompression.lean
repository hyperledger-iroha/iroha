import FastpqPayloadWorkspace
import FastpqPayloadStore

/-! The remaining compression obligation is local to one call. Its
contract uses the input chain and the block, counter and flags at the
machine-selected addresses. The output digest, slot, caller PC and
registers after RET are conclusions of the wrapper proof. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open PaymentDigest (payment)
set_option maxHeartbeats 1020000
set_option maxRecDepth 19000

def compressed (b : CPU) (h : BlakeCore.Digest) : BlakeCore.Digest :=
  payment.compress h (get b.mem (b.reg 1).toNat 128)
    (load b.mem ((b.reg 0).toNat+64)) (decide (b.reg 2 = 0xffffffffffffffff))

/-- Successful response for the final, unkeyed case with zero second
flag. No ABI or correct-computation claim about the callee is implicit
in the instruction decoder. -/
structure Compressed (s : Nat) (kp sigp tx : UInt64) (b c : CPU) (h : BlakeCore.Digest) : Prop where
  chain : get b.mem (b.reg 0).toNat 64 = Init.chain h
  flags : b.reg 2 = 0xffffffffffffffff ∧ b.reg 3 = 0
  pc : c.pc = (b.reg 30).toNat
  sp : c.sp = b.sp
  regs : ∀ i, 19 ≤ i → i ≤ 29 → c.reg i = b.reg i
  result : get c.mem (b.reg 0).toNat 64 = Init.chain (compressed b h)
  code : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → c.mem i = b.mem i
  low : Lower kp sigp tx b.sp b c
  high : ∀ i, b.sp+336 ≤ i → c.mem i = b.mem i

variable {disk : Stack} {s cache f : Nat} {a b c : CPU} {kp sigp tx : UInt64}
  {k sig : Bytes} {ws : List Bytes}

/-- Satisfiability of the call conditions, independently of any
claim about the actual callee. -/
theorem compression_exists (x : Start disk s cache f a kp sigp tx k sig)
    (w : Workspace disk s cache f b kp sigp tx k sig) (arg : Arguments s b ws) :
    ∃ c, Compressed s kp sigp tx b c (HashWriter.feed payment ws).chain := by
  let bs := Init.chain (compressed b (HashWriter.feed payment ws).chain)
  have width : bs.length = 64 := by simp [bs,Init.chain]
  let t := put b.mem (b.reg 0).toNat bs
  have unchanged (i : Nat) (apart : i < b.sp ∨ b.sp+64 ≤ i) : t i = b.mem i :=
    WideStack.outside _ _ _ _ (by rw [width,arg.x0];exact apart)
  have := w.apart x
  exact ⟨{b with pc := (b.reg 30).toNat,mem := t},arg.chain,⟨arg.x2,arg.x3⟩,
    rfl,rfl,fun _ _ _ => rfl,AffineFrame.read _ _ _ bs width,
    fun i l h => unchanged i (by omega),fun i l _ => unchanged i (.inl l),
    fun i l => unchanged i (by omega)⟩

theorem Arguments.finalized (arg : Arguments s b ws) :
    compressed b (HashWriter.feed payment ws).chain =
      HashWriter.finish payment (HashWriter.feed payment ws) := by
  unfold compressed
  rw [arg.block,arg.count,arg.x2]
  rfl

theorem Compressed.raw (arg : Arguments s b ws)
    (r : Compressed s kp sigp tx b c (HashWriter.feed payment ws).chain) :
    get c.mem c.sp 32 = (HashWriter.oneShot payment ws.flatten).toList := by
  have stored := r.result
  rw [arg.finalized,arg.x0,← r.sp] at stored
  rw [← HashWriter.streaming]
  exact Writer.output32 stored

theorem Workspace.store (ok : Store.check disk = true)
    (x : Start disk s cache f a kp sigp tx k sig)
    (w : Workspace disk s cache f b kp sigp tx k sig) (arg : Arguments s b ws)
    (r : Compressed s kp sigp tx b c (HashWriter.feed payment ws).chain) :
    ∃ d, Store.run s c = some d ∧ Store.Returned c d ∧ d.sp = f ∧
      DeployFlow.Normal.HashReturn.Input disk s cache d kp sigp tx k sig
        (HashWriter.oneShot payment ws.flatten) := by
  have base := Store.base ok
  have u := w.kept base r.sp r.regs (w.protect x r.code r.low r.high)
    (fun i lo _ => r.high i (by omega))
  have enough := x.fits
  have room := u.retained.executable.layout.fits
  have frame := u.frame
  have pc : c.pc = s+0x107d9db18 := by rw [r.pc,arg.lr,GuardPowerBytes.repr (by omega)]
  obtain ⟨d,ran,z⟩ := Store.returned ok u.retained.executable pc (by omega) u.dst u.base u.fp
  have same : Preserved s f kp sigp tx c.mem d.mem :=
    x.keep (fun i h => z.outside i (by omega) (by omega) (by omega))
  have sp := z.sp.trans frame
  have back : d.pc = s+0x105169c70 := by rw [z.pc,u.link,GuardPowerBytes.repr (by omega)]
  have raw : get d.mem (f+208) 32 = (HashWriter.oneShot payment ws.flatten).toList := by
    rw [show f+208 = c.sp+720 by omega,z.stored]
    exact r.raw arg
  exact ⟨d,ran,z,sp,(u.retained.transfer base same).input x sp back
    (z.x19.trans u.scratch) (z.x20.trans u.writer)
    ((z.regs 21 (by decide) (by decide)).trans u.tag)
    ((z.regs 24 (by decide) (by decide)).trans u.outer) raw⟩

#print axioms compression_exists
#print axioms Arguments.finalized
#print axioms Compressed.raw
#print axioms Workspace.store
end Fastpq.Security.PayloadNative
