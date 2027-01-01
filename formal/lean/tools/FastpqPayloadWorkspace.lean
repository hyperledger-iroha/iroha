import FastpqPayloadEncoder

/-! Invariants of the nested 512-byte finalizer frame. The addresses
of the return PC and restored registers refer to memory, independently
of the volatile values left in registers by either child call. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU)
open WideStack (Stack get)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open PaymentDigest (payment)
set_option maxHeartbeats 840000
set_option maxRecDepth 16000

structure Workspace (disk : Stack) (s cache f : Nat) (b : CPU) (kp sigp tx : UInt64)
    (k sig : Bytes) : Prop where
  frame : b.sp+512 = f
  dst : b.reg 19 = (b.sp+720).toUInt64
  base : b.reg 20 = b.sp.toUInt64
  fp : b.reg 29 = (b.sp+496).toUInt64
  tag : b.reg 21 = 255
  outer : b.reg 24 = (f+920).toUInt64
  scratch : load b.mem (b.sp+488) = (f+720).toUInt64
  writer : load b.mem (b.sp+480) = f.toUInt64
  link : load b.mem (b.sp+504) = (s+0x105169c70).toUInt64
  retained : Retained disk s cache f b.mem kp sigp tx k sig

variable {disk : Stack} {s cache f : Nat} {a b c : CPU} {kp sigp tx : UInt64}
  {k sig : Bytes} {ws : List Bytes}

theorem Workspace.kept (ok : DeployFlow.Normal.HashReturn.check disk = true)
    (w : Workspace disk s cache f b kp sigp tx k sig)
    (sp : c.sp = b.sp) (regs : ∀ i, 19 ≤ i → i ≤ 29 → c.reg i = b.reg i)
    (same : Preserved s f kp sigp tx b.mem c.mem)
    (frame : ∀ i, b.sp+464 ≤ i → i < b.sp+512 → c.mem i = b.mem i) :
    Workspace disk s cache f c kp sigp tx k sig := by
  have word (off : Nat) (lo : 464 ≤ off) (hi : off ≤ 504) :
      load c.mem (c.sp+off) = load b.mem (b.sp+off) := by
    rw [sp]
    unfold load
    rw [read (m:=b.mem) (t:=c.mem) (p:=b.sp+off) (n:=8)
      (fun i l h => frame i (by omega) (by omega))]
  refine ⟨by rw [sp,w.frame],?_,?_,?_,(regs 21 (by decide) (by decide)).trans w.tag,
    (regs 24 (by decide) (by decide)).trans w.outer,
    (word 488 (by decide) (by decide)).trans w.scratch,
    (word 480 (by decide) (by decide)).trans w.writer,
    (word 504 (by decide) (by decide)).trans w.link,w.retained.transfer ok same⟩
  · rw [regs _ (by decide) (by decide),w.dst,sp]
  · rw [regs _ (by decide) (by decide),w.base,sp]
  · rw [regs _ (by decide) (by decide),w.fp,sp]

theorem Workspace.apart (x : Start disk s cache f a kp sigp tx k sig)
    (w : Workspace disk s cache f b kp sigp tx k sig) :
    b.sp+336 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ b.sp := by
  have := x.away
  have := w.frame
  omega

/-- Only the referenced external bytes below the second frame need to
survive. The subroutine may otherwise reuse lower stack space. -/
def Lower (kp sigp tx : UInt64) (sp : Nat) (b c : CPU) : Prop :=
  ∀ i, i < sp → External kp sigp tx i → c.mem i = b.mem i

theorem Workspace.protect (x : Start disk s cache f a kp sigp tx k sig)
    (w : Workspace disk s cache f b kp sigp tx k sig)
    (code : ∀ i, s+0x100000000 ≤ i → i < s+0x118d08000 → c.mem i = b.mem i)
    (low : Lower kp sigp tx b.sp b c)
    (high : ∀ i, b.sp+336 ≤ i → c.mem i = b.mem i) :
    Preserved s f kp sigp tx b.mem c.mem := by
  have := w.frame
  refine ⟨code,?_,fun i lo _ => high _ (by omega)⟩
  intro i h
  rcases x.clear h with l|r
  · exact low _ (by omega) h
  · exact high _ (by omega)

/-- Values passed to the last compression. The counter and block are
read from addresses selected by X0 and X1. -/
structure Arguments (s : Nat) (b : CPU) (ws : List Bytes) : Prop where
  pc : b.pc = s+0x100071048
  x0 : (b.reg 0).toNat = b.sp
  x1 : (b.reg 1).toNat = b.sp+208
  x2 : b.reg 2 = 0xffffffffffffffff
  x3 : b.reg 3 = 0
  lr : b.reg 30 = (s+0x107d9db18).toUInt64
  chain : get b.mem (b.reg 0).toNat 64 = Init.chain (HashWriter.feed payment ws).chain
  count : load b.mem ((b.reg 0).toNat+64) =
    ((HashWriter.feed payment ws).count+(HashWriter.feed payment ws).pending.length).toUInt64
  block : get b.mem (b.reg 1).toNat 128 = HashWriter.pad (HashWriter.feed payment ws).pending
  cleared : b.mem (b.sp+200) = 0

theorem Arguments.length (arg : Arguments s b ws) (fit : ws.flatten.length < 2^64) :
    (load b.mem ((b.reg 0).toNat+64)).toNat = ws.flatten.length := by
  rw [arg.count]
  exact (HashWriter.final_count payment ws fit).1

#print axioms Workspace.kept
#print axioms Workspace.apart
#print axioms Workspace.protect
#print axioms Arguments.length
end Fastpq.Security.PayloadNative
