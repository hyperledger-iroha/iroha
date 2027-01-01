import FastpqPayloadMiddleMemory

/-! Concrete register effects of the two blocks. A symbolic service
return is required between the two fetches. -/
namespace Fastpq.Security.PayloadNative.Middle
open GuardSave (CPU set)
open WideStack (Stack put)
open DeployFile (instructions)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 800000
set_option maxRecDepth 20000

def callState (b : CPU) : CPU :=
  let r := set (set b.reg 2 (b.mem (b.sp+200)).toUInt64) 8 (load b.mem (b.sp+64))
  let r := set r 8 (value b)
  let r := set (set r 0 (b.sp+208).toUInt64) 1 (b.reg 20+72)
  ⟨b.sp,b.pc+44+0x7a82f50,set r 30 (b.pc+48).toUInt64,staged b⟩

def endBank (ret : CPU) :=
  let r := set (set ret.reg 0 ret.sp.toUInt64) 1 (ret.sp+208).toUInt64
  let r := set (set r 2 0xffffffffffffffff) 3 0
  set r 30 (ret.pc+24).toUInt64

def final (ret : CPU) : CPU :=
  ⟨ret.sp,ret.pc+20-0x7d2cacc,endBank ret,put ret.mem (ret.sp+200) [0]⟩

private def increased (b : CPU) : Local :=
  let r := set (set b.reg 2 (b.mem (b.sp+200)).toUInt64) 8 (load b.mem (b.sp+64))
  ⟨⟨b.sp,b.pc+16,set r 8 (value b),put b.mem (b.sp+64) (writeLE 8 (value b).toNat)⟩,[]⟩

private def cleared (t : Local) : Local :=
  ⟨{t.cpu with pc := t.cpu.pc+20,mem := zeroed t.cpu.mem t.cpu.sp},List.replicate 16 0⟩

private theorem advanced (b : CPU) : update.foldl step ⟨b,[]⟩ = increased b := by
  have eq (v : UInt8) : v.toUInt64 = v.toNat.toUInt64 := by
    apply UInt64.toNat_inj.mp
    simp
  let r := set (set b.reg 2 (b.mem (b.sp+200)).toUInt64) 8 (load b.mem (b.sp+64))
  let u := load b.mem (b.sp+64)+(b.mem (b.sp+200)).toUInt64
  change Local.mk ⟨b.sp,b.pc+16,set r 8 u,put b.mem (b.sp+64) (writeLE 8 u.toNat)⟩ [] = _
  have val : u = value b := by unfold u value used;rw [eq]
  rw [val]
  rfl

private theorem paired (t : Local) : blank.foldl step t = cleared t := by rfl

private theorem jumped (b : CPU) :
    (send.foldl step (cleared (increased b))).cpu = callState b := by rfl

private theorem folded {s n : Nat} {a : CPU} {code : List Nat} {ops : List Op}
    (rd : instructions a.mem s a.pc n = some code) (dec : code.mapM decode = some ops) :
    block s n a = some (ops.foldl step ⟨a,[]⟩).cpu := by
  simp only [block,rd,dec,Option.bind_eq_bind,Option.bind_some,Option.pure_def]

theorem start_eq {b : CPU} {s : Nat} (rd : instructions b.mem s b.pc 12 = some first) :
    start s b = some (callState b) := by
  rw [start,folded rd decoded.1,List.foldl_append,List.foldl_append,advanced,paired,jumped]

theorem resume_eq {ret : CPU} {s : Nat} (rd : instructions ret.mem s ret.pc 6 = some last) :
    resume s ret = some (final ret) := by
  rw [resume,folded rd decoded.2]
  rfl

theorem issued {s : Nat} {b : CPU} (pc : b.pc = s+0x107d9dad0)
    (fits : b.sp+336 < 2^64) (x20 : (b.reg 20).toNat = b.sp) :
    Issued s b (callState b) := by
  have addr : (b.reg 20+72).toNat = b.sp+72 := by
    rw [UInt64.toNat_add,x20]
    change (b.sp+72)%2^64 = _
    omega
  refine ⟨?_,rfl,GuardPowerBytes.repr (show b.sp+208 < 2^64 by omega),addr,?_,?_,?_,rfl⟩
  · change b.pc+44+0x7a82f50 = _
    omega
  · change (b.mem (b.sp+200)).toUInt64.toNat = _
    simp [used]
  · intro i lo hi
    simp only [callState,GuardSave.set,
      show i ≠ 30 by omega,
      show i ≠ 1 by omega,
      show i ≠ 0 by omega,
      show i ≠ 8 by omega,
      show i ≠ 2 by omega,↓reduceIte]
  · change (b.pc+48).toUInt64 = _
    rw [pc]

theorem finalRegs (ret : CPU) (i : Nat) (lo : 19 ≤ i) (hi : i ≤ 29) :
    (final ret).reg i = ret.reg i := by
  simp only [final,endBank,GuardSave.set,
      show i ≠ 30 by omega,
      show i ≠ 3 by omega,
      show i ≠ 2 by omega,
      show i ≠ 1 by omega,
      show i ≠ 0 by omega,↓reduceIte]

#print axioms start_eq
#print axioms resume_eq
#print axioms issued
#print axioms finalRegs
end Fastpq.Security.PayloadNative.Middle
