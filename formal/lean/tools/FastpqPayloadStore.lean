import FastpqPayloadStoreMemory

/-! The post-compression return. The result here is the raw 32-byte
state at SP. No claim about how compression computed it, or about any
later digest normalization, is needed for this copy and frame rule. -/
namespace Fastpq.Security.PayloadNative.Store
open DeployFlow
open Digest (load)
open GuardSave (CPU set)
open WideStack (Stack get put)
open DeployConsumer (Image)
set_option maxHeartbeats 1050000
set_option maxRecDepth 20000

structure Returned (a b : CPU) : Prop where
  sp : b.sp = a.sp+512
  pc : b.pc = (load a.mem (a.sp+504)).toNat
  x19 : b.reg 19 = load a.mem (a.sp+488)
  x20 : b.reg 20 = load a.mem (a.sp+480)
  x27 : b.reg 27 = load a.mem (a.sp+472)
  x28 : b.reg 28 = load a.mem (a.sp+464)
  x29 : b.reg 29 = load a.mem (a.sp+496)
  lr : b.reg 30 = load a.mem (a.sp+504)
  regs : ∀ i, 21 ≤ i → i ≤ 26 → b.reg i = a.reg i
  stored : get b.mem (a.sp+720) 32 = get a.mem a.sp 32
  outside : ∀ i, (i < a.sp+72 ∨ a.sp+201 ≤ i) → (i < a.sp+336 ∨ a.sp+464 ≤ i) →
    (i < a.sp+720 ∨ a.sp+752 ≤ i) → b.mem i = a.mem i
  erased : ∀ i, ((a.sp+72 ≤ i ∧ i < a.sp+201) ∨ (a.sp+336 ≤ i ∧ i < a.sp+464)) →
    b.mem i = 0

private def restore (a : CPU) : CPU :=
  let m := a.mem
  let p := a.sp
  let r := set (set a.reg 29 (load m (p+496))) 30 (load m (p+504))
  let r := set (set r 20 (load m (p+480))) 19 (load m (p+488))
  let r := set (set r 28 (load m (p+464))) 27 (load m (p+472))
  ⟨p+512,(load m (p+504)).toNat,r,m⟩

private theorem leave_cpu (u : Local) : (leave.foldl step u).cpu = restore u.cpu := by rfl

private theorem zeros_cpu (u : Local) (fp : (u.cpu.reg 29).toNat = u.cpu.sp+496) :
    (zeros.foldl step u).cpu = {u.cpu with pc := u.cpu.pc+20,mem := clear u.cpu.mem u.cpu.sp} := by
  let q := (u.cpu.reg 29).toNat
  change CPU.mk u.cpu.sp (u.cpu.pc+20) u.cpu.reg
    (zap (zap (zap (zap u.cpu.mem (q-128) 32) (q-160) 32) (q-64) 32) (q-96) 32) = _
  dsimp only [q]
  rw [fp,show u.cpu.sp+496-128 = u.cpu.sp+368 by omega,show u.cpu.sp+496-160 = u.cpu.sp+336 by omega,
    show u.cpu.sp+496-64 = u.cpu.sp+432 by omega,show u.cpu.sp+496-96 = u.cpu.sp+400 by omega]
  rfl

private def transferAt (m : Stack) (fp dst back : Nat) :=
  let m' := put m dst (get m (fp-back) 16)
  let m' := put m' (dst+48) (get m (fp-(back-48)) 16)
  let m' := put m' (dst+32) (get m (fp-(back-32)) 16)
  put m' (dst+16) (get m (fp-(back-16)) 16)

private theorem at_eq (m : Stack) (p dst back : Nat) (lo : 48 ≤ back) (hi : back ≤ 496) :
    transferAt m (p+496) dst back = transfer m (p+(496-back)) dst := by
  unfold transferAt transfer
  rw [show p+496-back = p+(496-back) by omega,
    show p+496-(back-48) = p+(496-back)+48 by omega,
    show p+496-(back-32) = p+(496-back)+32 by omega,
    show p+496-(back-16) = p+(496-back)+16 by omega]

private theorem low_cpu (u : Local) (fp : (u.cpu.reg 29).toNat = u.cpu.sp+496) :
    (low.foldl step u).cpu = ⟨u.cpu.sp, u.cpu.pc+32, u.cpu.reg,
      transfer u.cpu.mem (u.cpu.sp+336) (u.cpu.sp+72)⟩ := by
  change CPU.mk u.cpu.sp (u.cpu.pc+32) u.cpu.reg
    (transferAt u.cpu.mem (u.cpu.reg 29).toNat (u.cpu.sp+72) 160) = _
  rw [fp,at_eq _ _ _ _ (by decide) (by decide)]

private theorem high_cpu (u : Local) (fp : (u.cpu.reg 29).toNat = u.cpu.sp+496)
    (x20 : (u.cpu.reg 20).toNat = u.cpu.sp) :
    (high.foldl step u).cpu = ⟨u.cpu.sp, u.cpu.pc+32, u.cpu.reg,
      transfer u.cpu.mem (u.cpu.sp+400) (u.cpu.sp+136)⟩ := by
  change CPU.mk u.cpu.sp (u.cpu.pc+32) u.cpu.reg
    (transferAt u.cpu.mem (u.cpu.reg 29).toNat ((u.cpu.reg 20).toNat+136) 96) = _
  rw [fp,x20,at_eq _ _ _ _ (by decide) (by decide)]

private theorem result_cpu (u : Local) :
    (result.foldl step u).cpu =
    let m := zap u.cpu.mem (u.cpu.sp+200) 1
    ⟨u.cpu.sp, u.cpu.pc+12, u.cpu.reg,
      put m (u.cpu.reg 19).toNat (get m u.cpu.sp 16 ++ get m (u.cpu.sp+16) 16)⟩ := by rfl

private theorem execute (a : CPU)
    (x19 : (a.reg 19).toNat = a.sp+720)
    (x20 : (a.reg 20).toNat = a.sp)
    (fp : (a.reg 29).toNat = a.sp+496) :
    ((zeros ++ low ++ high ++ result ++ leave).foldl step ⟨a,fun _ => []⟩).cpu =
      restore {a with mem := finish a.mem a.sp} := by
  simp only [List.foldl_append]
  rw [leave_cpu,result_cpu,high_cpu _ fp x20,low_cpu _ fp,zeros_cpu _ fp]
  change restore ⟨a.sp,a.pc+96,a.reg,
    put (scrub a.mem a.sp) (a.reg 19).toNat
      (get (scrub a.mem a.sp) a.sp 16 ++ get (scrub a.mem a.sp) (a.sp+16) 16)⟩ = _
  rw [x19,result_pair]
  rfl

private theorem post (a : CPU) : Returned a (restore {a with mem := finish a.mem a.sp}) := by
  have saved (d : Nat) (lo : 464 ≤ d) (hi : d ≤ 504) :
      load (finish a.mem a.sp) (a.sp+d) = load a.mem (a.sp+d) := by
    unfold load
    suffices e : get (finish a.mem a.sp) (a.sp+d) 8 = get a.mem (a.sp+d) 8 by rw [e]
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact outside _ _ _ (by omega) (by omega) (by omega)
  refine ⟨rfl,congrArg UInt64.toNat (saved 504 (by decide) (by decide)),
    saved 488 (by decide) (by decide),saved 480 (by decide) (by decide),
    saved 472 (by decide) (by decide),saved 464 (by decide) (by decide),
    saved 496 (by decide) (by decide),saved 504 (by decide) (by decide),?_,
    stored a.mem a.sp,outside a.mem a.sp,erased a.mem a.sp⟩
  intro i lo hi
  simp only [restore,GuardSave.set,show i ≠ 27 by omega,show i ≠ 28 by omega,
    show i ≠ 19 by omega,show i ≠ 20 by omega,show i ≠ 29 by omega,show i ≠ 30 by omega,↓reduceIte]

theorem returned {disk : Stack} {s h : Nat} {a : CPU}
    (ok : check disk = true) (img : Image disk a.mem h s)
    (pc : a.pc = s+0x107d9db18) (fits : a.sp+1568 < 2^64)
    (x19 : a.reg 19 = (a.sp+720).toUInt64)
    (x20 : a.reg 20 = a.sp.toUInt64)
    (fp : a.reg 29 = (a.sp+496).toUInt64) :
    ∃ b, run s a = some b ∧ Returned a b := by
  refine ⟨_,?_,post a⟩
  rw [folded ok img pc,execute a]
  · rw [x19,GuardPowerBytes.repr (by omega)]
  · rw [x20,GuardPowerBytes.repr (by omega)]
  · rw [fp,GuardPowerBytes.repr (by omega)]

#print axioms returned
end Fastpq.Security.PayloadNative.Store
