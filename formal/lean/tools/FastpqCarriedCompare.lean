import FastpqCarriedCompareCode

/-! Equivalence between the seven register comparisons and equality
of the two 50-byte ranges. The two halfword loads replace X8 and X9
only after every other access through those base registers. -/
namespace Fastpq.Security.CarriedNative.Compare
open WideStack (Stack get)
open GuardSave (CPU Bank set)
open DeployFlow.Normal.Copy (read stored)
set_option maxRecDepth 28000
set_option maxHeartbeats 1450000

def same (m : Stack) (p q : Nat) : Bool :=
  read m p 8 == read m q 8 && read m (p+8) 8 == read m (q+8) 8 &&
  read m (p+16) 8 == read m (q+16) 8 && read m (p+24) 8 == read m (q+24) 8 &&
  read m (p+32) 8 == read m (q+32) 8 && read m (p+40) 8 == read m (q+40) 8 &&
  read m (p+48) 2 == read m (q+48) 2

private theorem equal (m : Stack) (p q n : Nat) (cap : n ≤ 8) :
    read m p n = read m q n ↔ get m p n = get m q n := by
  constructor
  · intro eq
    rw [← stored m p n cap,eq,stored m q n cap]
  · intro eq
    unfold DeployFlow.Normal.Copy.read
    rw [eq]

private theorem peel (m : Stack) (p q n : Nat) :
    get m p (8+n) = get m q (8+n) ↔
      read m p 8 = read m q 8 ∧ get m (p+8) n = get m (q+8) n := by
  rw [equal m p q 8 (by decide),← DeployLiftCopy.join,← DeployLiftCopy.join]
  exact ⟨fun eq => List.append_inj eq (by simp [WideStack.get]),
    fun h => by rw [h.1,h.2]⟩

theorem same_iff (m : Stack) (p q : Nat) :
    same m p q = true ↔ get m p 50 = get m q 50 := by
  rw [peel m p q 42,peel m _ _ 34,peel m _ _ 26,peel m _ _ 18,
    peel m _ _ 10,peel m _ _ 2,← equal m _ _ 2 (by decide)]
  simp only [same,Bool.and_eq_true,beq_iff_eq,and_assoc,Nat.add_assoc,Nat.reduceAdd]

def zFlag (r : Bank) : Bool :=
  r 10 == r 12 && r 11 == r 13 && r 14 == r 16 && r 15 == r 17 &&
    r 0 == r 2 && r 1 == r 3 && r 8 == r 9

private theorem tested (t : Local) :
    (tests.foldl step t).cpu = {t.cpu with
      pc := if zFlag t.cpu.reg then t.cpu.pc+28+364 else t.cpu.pc+28+4} := by rfl

private def values (a : CPU) (p q : Nat) : Bank :=
  let r := set (set a.reg 8 (a.sp+104).toUInt64) 9 ((a.reg 27).toNat+308).toUInt64
  let r := set (set r 10 (read a.mem (a.sp+105) 8)) 11 (read a.mem (a.sp+113) 8)
  let r := set (set r 12 (read a.mem q 8)) 13 (read a.mem (q+8) 8)
  let r := set (set r 14 (read a.mem (a.sp+121) 8)) 15 (read a.mem (p+25) 8)
  let r := set (set r 16 (read a.mem (q+16) 8)) 17 (read a.mem (q+24) 8)
  let r := set (set r 0 (read a.mem (p+33) 8)) 1 (read a.mem (p+41) 8)
  let r := set (set r 2 (read a.mem (q+32) 8)) 3 (read a.mem (q+40) 8)
  set (set r 8 (read a.mem (p+49) 2)) 9 (read a.mem (q+48) 2)

private def bank (a : CPU) := values a (a.sp+104) ((a.reg 27).toNat+308)

private theorem loaded (a : CPU) (fits : a.sp+800 < 2^64)
    (txFits : (a.reg 27).toNat+472 ≤ 2^64) :
    loads.foldl step ⟨a,false⟩ = ⟨{a with pc := a.pc+52,reg := bank a},false⟩ := by
  have raw : loads.foldl step ⟨a,false⟩ = ⟨{a with
      pc := a.pc+52
      reg := values a (a.sp+104).toUInt64.toNat ((a.reg 27).toNat+308).toUInt64.toNat},false⟩ := rfl
  rw [raw,GuardPowerBytes.repr (show a.sp+104 < 2^64 by omega),
    GuardPowerBytes.repr (show (a.reg 27).toNat+308 < 2^64 by omega)]
  rfl

private theorem regs (a : CPU) (i : Nat) (lo : 19 ≤ i) (_hi : i ≤ 29) :
    bank a i = a.reg i := by
  have other (r : Bank) (d : Nat) (v : UInt64) (small : d < 19) : set r d v i = r i := by
    simp only [GuardSave.set,show i ≠ d by omega,↓reduceIte]
  simp (disch := decide) only [bank,values,other]

private theorem applied (a : CPU) :
    zFlag (bank a) = same a.mem (a.sp+105) ((a.reg 27).toNat+308) := by rfl

structure Returned (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  regs : ∀ i, 19 ≤ i → i ≤ 29 → b.reg i = a.reg i
  choice : (get a.mem (a.sp+105) 50 = get a.mem ((a.reg 27).toNat+308) 50 ∧
      b.pc = s+0x109e24194) ∨
    (get a.mem (a.sp+105) 50 ≠ get a.mem ((a.reg 27).toNat+308) 50 ∧
      b.pc = s+0x109e2402c)

theorem executed {disk : Stack} {s h : Nat} {a : CPU}
    (ok : check disk = true) (img : DeployConsumer.Image disk a.mem h s)
    (pc : a.pc = s+0x109e23fd8) (fits : a.sp+800 < 2^64)
    (txFits : (a.reg 27).toNat+472 ≤ 2^64) :
    ∃ b, run s a = some b ∧ Returned s a b := by
  have fetch : DeployFile.instructions a.mem s a.pc 21 = some words := by
    rw [pc]
    exact fetched ok img
  let out : CPU := {a with
    reg := bank a
    pc := if same a.mem (a.sp+105) ((a.reg 27).toNat+308) then a.pc+444 else a.pc+84}
  refine ⟨out,?_,rfl,rfl,regs a,?_⟩
  · simp only [run,fetch,decoded,Option.bind_eq_bind,Option.bind_some,Option.pure_def,
      List.foldl_append,loaded a fits txFits,tested,applied]
    rfl
  · have dest : out.pc = if get a.mem (a.sp+105) 50 = get a.mem ((a.reg 27).toNat+308) 50
        then s+0x109e24194 else s+0x109e2402c := by
      simp only [out,same_iff,pc]
    rw [dest]
    split
    · exact .inl ⟨by assumption,rfl⟩
    · exact .inr ⟨by assumption,rfl⟩

#print axioms same_iff
#print axioms executed
end Fastpq.Security.CarriedNative.Compare
