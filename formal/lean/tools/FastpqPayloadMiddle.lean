import FastpqPayloadMiddleRun

/-! The first BL is unconditional. The second is conditional on an
actual memcpy reply with its specified memory and register effects.
The helper makes no claim that a loader or implementation returns it. -/
namespace Fastpq.Security.PayloadNative.Middle
open GuardSave (CPU)
open WideStack (Stack get put)
open DeployConsumer (Image)
open DeployFile (instructions)
open DeployFlow.Digest (load)
set_option maxHeartbeats 710000
set_option maxRecDepth 22000

variable {disk : Stack} {b call ret : CPU} {s h : Nat}

private theorem returning (x : Issued s b call) (r : Reply call ret) (i : Nat)
    (lo : b.sp ≤ i) (apart : i < b.sp+208 ∨ b.sp+208+used b ≤ i) :
    ret.mem i = staged b i := by
  rw [r.outside i (by rw [x.sp];exact lo) (by rw [x.x0,x.x2];exact apart),x.memory]

private theorem code_ret (x : Issued s b call) (r : Reply call ret)
    (off : b.sp+336 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ b.sp) (i : Nat)
    (lo : s+0x100000000 ≤ i) (hi : i < s+0x118d08000) :
    ret.mem i = b.mem i := by
  rw [r.code i (by rw [x.pc];omega) (by rw [x.pc];omega),x.memory]
  exact kept b i (by omega)

private theorem unmodified (x : Issued s b call) (r : Reply call ret) (i : Nat)
    (apart : i < b.sp+200 ∨ b.sp+201 ≤ i) : (final ret).mem i = ret.mem i := by
  change put ret.mem (ret.sp+200) [0] i = _
  exact WideStack.outside _ _ _ _ (by rw [r.sp,x.sp]; change _ ∨ b.sp+200+1 ≤ _;omega)

private theorem padded (x : Issued s b call) (r : Reply call ret) (bound : used b ≤ 128) :
    get (final ret).mem (b.sp+208) 128 =
      get b.mem (b.sp+72) (used b) ++ List.replicate (128-used b) 0 := by
  have data := r.copied
  rw [x.x0,x.x1,x.x2,x.memory] at data
  have payload : get (staged b) (b.sp+72) (used b) = get b.mem (b.sp+72) (used b) := by
    apply List.map_congr_left
    intro j hj
    exact kept _ _ (by have := List.mem_range.mp hj;omega)
  have left : get (final ret).mem (b.sp+208) (used b) = get ret.mem (b.sp+208) (used b) := by
    apply List.map_congr_left
    intro j _
    exact unmodified x r _ (by omega)
  have tail : get (final ret).mem (b.sp+208+used b) (128-used b) =
      List.replicate (128-used b) 0 := by
    apply List.ext_getElem
    · simp [WideStack.get]
    intro i hi _
    have lt : i < 128-used b := by simpa [WideStack.get] using hi
    simp only [WideStack.get,List.getElem_map,List.getElem_range,List.getElem_replicate]
    rw [unmodified x r _ (by omega),returning x r _ (by omega) (by omega)]
    exact blanked _ _ (by omega) (by omega)
  have join (m : Stack) (p n k : Nat) : get m p n ++ get m (p+n) k = get m p (n+k) := by
    unfold WideStack.get
    rw [List.range_add,List.map_append,List.map_map]
    simp only [Function.comp_def,Nat.add_assoc]
  exact (congrArg (get (final ret).mem (b.sp+208)) (show 128 = used b + (128-used b) by omega)).trans
    ((join _ _ _ _).symm.trans (by rw [left,data,payload,tail]))

private theorem atTarget (pos : ret.pc = s+0x107d9db00) :
    (final ret).pc = s+0x100071048 := by
  have arith (p k : Nat) (eq : p = k+0x107d9db00) :
      p+20-0x7d2cacc = k+0x100071048 := by omega
  exact arith _ _ pos

private theorem stackEq (p pc : Nat) (reg : GuardSave.Bank) (mem : Stack) :
    (CPU.mk p pc reg mem).sp = p := rfl

private theorem values (ret : CPU) (p : Nat) (sp : ret.sp = p) (fits : p+336 < 2^64)
    (pos : ret.pc = s+0x107d9db00) :
    (final ret).sp = p ∧ ((final ret).reg 0).toNat = p ∧
    ((final ret).reg 1).toNat = p+208 ∧ (final ret).reg 2 = 0xffffffffffffffff ∧
    (final ret).reg 3 = 0 ∧ (final ret).reg 30 = (s+0x107d9db18).toUInt64 := by
  have h : (final ret).sp = ret.sp :=
    stackEq ret.sp (ret.pc+20-0x7d2cacc) (endBank ret) (put ret.mem (ret.sp+200) [0])
  have lr : ret.pc+24 = s+0x107d9db18 := by omega
  have f : ret.sp < 2^64 := by omega
  have g : ret.sp+208 < 2^64 := by omega
  refine ⟨h.trans sp,?_,?_,?_,?_,?_⟩
  · exact (GuardPowerBytes.repr f).trans sp
  · exact (GuardPowerBytes.repr g).trans (congrArg (·+208) sp)
  · rfl
  · rfl
  · exact congrArg Nat.toUInt64 lr

private theorem called (x : Issued s b call) (r : Reply call ret)
    (fits : b.sp+336 < 2^64)
    (off : b.sp+336 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ b.sp) (bound : used b ≤ 128)
    (pos : ret.pc = s+0x107d9db00) : Called s b (final ret) := by
  have sp := r.sp.trans x.sp
  have low (p n : Nat) (lo : b.sp ≤ p) (hi : p+n ≤ b.sp+200) :
      get (final ret).mem p n = get (staged b) p n := by
    apply List.map_congr_left
    intro i h
    have := List.mem_range.mp h
    exact (unmodified x r _ (by omega)).trans (returning x r _ (by omega) (by omega))
  obtain ⟨height,x0,x1,x2,x3,lr⟩ := values ret _ sp fits pos
  refine ⟨atTarget pos,height,x0,x1,x2,x3,lr,?_,?_,?_,?_,padded x r bound,?_,?_⟩
  · intro i lo hi
    exact (finalRegs _ i lo hi).trans ((r.regs i lo hi).trans (x.regs i lo hi))
  · rw [low b.sp 64 (by omega) (by omega)]
    apply List.map_congr_left
    intro i h
    exact kept _ _ (by have := List.mem_range.mp h;omega)
  · change load (final ret).mem (b.sp+64) = value b
    rw [← counter b]
    unfold load
    rw [low (b.sp+64) 8 (by omega) (by omega)]
  · change put ret.mem (ret.sp+200) [0] (b.sp+200) = _
    rw [sp]
    simp [WideStack.put]
  · intro i hi
    rw [unmodified x r i (by omega),returning x r i (by omega) (by omega)]
    exact kept _ _ (by omega)
  · intro i lo hi
    exact (unmodified x r i (by omega)).trans (code_ret x r off i lo hi)

theorem invoked (ok : check disk = true) (img : Image disk b.mem h s)
    (pc : b.pc = s+0x107d9dad0) (fits : b.sp+336 < 2^64)
    (x20 : (b.reg 20).toNat = b.sp)
    (off : b.sp+336 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ b.sp) (bound : used b ≤ 128) :
    ∃ call, start s b = some call ∧ Issued s b call ∧
      ∀ ret, Reply call ret → ∃ c, resume s ret = some c ∧ Called s b c ∧
        ∀ i, i < b.sp → ret.mem i = call.mem i → c.mem i = b.mem i := by
  have x := issued pc fits x20
  refine ⟨callState b,start_eq (by rw [pc];exact (fetched ok img).1),x,?_⟩
  intro ret r
  have image : Image disk ret.mem h s :=
    ⟨img.accepted,img.layout,img.text.afterReturn (code_ret x r off)⟩
  have cap : s+0x118d08000 ≤ 2^64 := img.layout.fits
  have pos : ret.pc = s+0x107d9db00 := by
    rw [r.pc,x.link,GuardPowerBytes.repr (by omega)]
  refine ⟨final ret,resume_eq (by rw [pos];exact (fetched ok image).2),
    called x r fits off bound pos,?_⟩
  intro i hi preserved
  rw [unmodified x r _ (by omega),preserved,x.memory]
  exact kept _ _ (by omega)

#print axioms invoked
end Fastpq.Security.PayloadNative.Middle
