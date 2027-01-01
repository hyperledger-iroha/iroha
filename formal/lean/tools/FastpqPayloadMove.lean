import FastpqPayloadMoveRun

/-! Return from the payload encoder. Failure stops before the first
error copy. Success stops at entry to the hash finalizer. -/
namespace Fastpq.Security.PayloadNative.Copy
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployFile (instructions)
set_option maxHeartbeats 650000
set_option maxRecDepth 24000

structure Called (s : Nat) (a b : CPU) : Prop where
  pc : b.pc = s+0x107d9da7c
  stack : b.sp = a.sp
  x0 : (b.reg 0).toNat = a.sp+208
  x1 : (b.reg 1).toNat = a.sp+304
  x21 : b.reg 21 = 255
  link : b.reg 30 = (s+0x105169c70).toUInt64
  regs : ∀ i, i ≠ 0 → i ≠ 1 → i ≠ 21 → i ≠ 30 → b.reg i = a.reg i
  copied : get b.mem (a.sp+304) 208 = get a.mem a.sp 208
  outside : ∀ i, i < a.sp+304 ∨ a.sp+512 ≤ i → b.mem i = a.mem i

variable {disk : Stack} {s h : Nat} {a : CPU}

def passed (a : CPU) : CPU := {a with pc := a.pc+152,reg := set a.reg 21 255}
def failed (a : CPU) : CPU :=
  {a with pc := a.pc+12,reg := set a.reg 21 (a.mem (a.sp+208)).toUInt64}

private theorem tested (rd : instructions a.mem s a.pc 3 = some gate) :
    DeployFlow.Digest.block s 3 a =
      some (if a.mem (a.sp+208) = 255 then passed a else failed a) := by
  simp only [DeployFlow.Digest.block,rd,decoded.1,
    Option.bind_eq_bind,Option.bind_some,Option.pure_def]
  let z := (a.mem (a.sp+208)).toUInt64
  change some {a with pc := a.pc+8+(if decide (z.toUInt32.toNat = 255) then 144 else 4),reg := set a.reg 21 z} = _
  unfold z
  by_cases t : a.mem (a.sp+208) = 255
  · rw [DeployStrictExit.selected t,t]
    rfl
  · have miss : (a.mem (a.sp+208)).toUInt64.toUInt32.toNat ≠ 255 := by
      intro e
      apply t
      apply UInt8.toNat_inj.mp
      simpa using e
    simp only [t,miss,decide_false,Bool.false_eq_true,↓reduceIte]
    rfl

theorem refused (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105169b94) (tag : a.mem (a.sp+208) ≠ 255) :
    ∃ b, run s a = some b ∧ b.pc = s+0x105169ba0 ∧ b.sp = a.sp ∧ b.mem = a.mem ∧
      b.reg = set a.reg 21 (a.mem (a.sp+208)).toUInt64 := by
  have rd : instructions a.mem s a.pc 3 = some gate := by rw [pc];exact (fetched ok img).1
  have pos : (failed a).pc = s+0x105169ba0 := by change a.pc+12 = _;omega
  have miss : (failed a).pc ≠ s+0x105169c2c := by omega
  refine ⟨failed a,?_,pos,rfl,rfl,rfl⟩
  have e := tested rd
  simp only [tag,↓reduceIte] at e
  unfold run
  refine DeployWide.bindAt e ?_
  simp only [miss,↓reduceIte]

theorem invoked (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x105169b94) (fits : a.sp+1056 < 2^64)
    (fp : a.reg 29 = (a.sp+544).toUInt64) (tag : a.mem (a.sp+208) = 255) :
    ∃ b, run s a = some b ∧ Called s a b := by
  obtain ⟨gateRead,bodyRead⟩ := fetched ok img
  have rd : instructions a.mem s a.pc 3 = some gate := by rw [pc];exact gateRead
  have pos : (passed a).pc = s+0x105169c2c := by change a.pc+152 = _;omega
  have code : instructions (passed a).mem s (passed a).pc 17 = some body := by
    rw [pos];exact bodyRead
  have f : ((passed a).reg 29).toNat = (passed a).sp+544 := by
    change (a.reg 29).toNat = a.sp+544
    rw [fp,GuardPowerBytes.repr (by omega)]
  have p0 := GuardPowerBytes.repr (show a.sp+208 < 2^64 by omega)
  have p1 := GuardPowerBytes.repr (show a.sp+304 < 2^64 by omega)
  refine ⟨output (passed a),?_,?_,rfl,p0,p1,rfl,?_,?_,copied a.mem a.sp,outside a.mem a.sp⟩
  · have e := tested rd
    rw [DeployStrictExit.selected tag] at e
    unfold run
    refine DeployWide.bindAt e ?_
    rw [DeployStrictExit.selected pos]
    exact invoke_eq code f fits
  · change (passed a).pc+64+0x2c33e10 = _
    omega
  · change ((passed a).pc+68).toUInt64 = _
    rw [pos]
  · intro i n0 n1 n21 n30
    simp only [output,passed,GuardSave.set,n0,n1,n21,n30,↓reduceIte]

#print axioms refused
#print axioms invoked
end Fastpq.Security.PayloadNative.Copy
