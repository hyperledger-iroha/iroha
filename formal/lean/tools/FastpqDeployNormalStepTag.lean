import FastpqDeployNormalStepEntry

/-! The unsigned selector keeps the wrapping addition only above
999999999. The next compare is signed, so high-bit values which
fall through must be distinguished from the zero tested by CBZ. -/
namespace Fastpq.Security.DeployFlow.Normal.Step
open GuardSave (CPU)
open WideStack (Stack)
open DeployFile (instructions)
set_option maxHeartbeats 1300000
set_option maxRecDepth 21000

def count (v : Nat) := if v > 999999999 then (v+3294967296)%2^32 else 2
def skip (v : Nat) : Prop := 1 < count v ∧ count v < 2^31
instance (v : Nat) : Decidable (skip v) := by unfold skip;infer_instance

def kind (m : Stack) (x : Nat) := (word m (x+136)).toNat%2^32

theorem zero {v : Nat} (cap : v < 2^32) : count v = 0 ↔ v = 1000000000 := by
  unfold count
  split <;> omega

private theorem restore (v : Nat) (cap : v < 2^32) :
    v.toUInt64.toNat % 2^32 = v := by
  rw [GuardPowerBytes.repr (by omega),Nat.mod_eq_of_lt cap]

def counted (a : CPU) := (tagOps.foldl step ⟨a,false⟩).cpu

private theorem reg (a : CPU) :
    (counted a).reg 9 = (count (kind a.mem (a.reg 19).toNat)).toUInt64 := by
  let v := kind a.mem (a.reg 19).toNat
  let left := ((tagOps.take 4).foldl step ⟨a,false⟩)
  let mid := fun x => (((tagOps.drop 4).take 4).foldl step x)
  let right := fun x => ((tagOps.drop 8).foldl step x)
  have h (b : Local) : (right b).cpu.reg 9 =
      (if decide ((b.cpu.reg 25).toNat%2^32 > (b.cpu.reg 24).toNat%2^32)
       then (b.cpu.reg 9).toNat%2^32 else (b.cpu.reg 10).toNat%2^32).toUInt64 := by rfl
  let pair (v k : Nat) := (v.toUInt64.toNat%65536+65536*k).toUInt64
  have k (b : Local) : (mid b).cpu.reg 9 =
      (((b.cpu.reg 25).toNat%2^32+(pair 13824 50277).toNat%2^32)%2^32).toUInt64 := by
    simp only [mid,tagOps,List.drop_succ_cons,List.drop_zero,List.take_succ_cons,List.take_zero,
      List.foldl_cons,List.foldl_nil,step,GuardSave.set,↓reduceIte]
    rfl
  have r24 : (mid left).cpu.reg 24 = pair 51711 15258 := by rfl
  have threshold : (pair 51711 15258).toNat%2^32 = 999999999 := by decide +kernel
  have offset : (pair 13824 50277).toNat%2^32 = 3294967296 := by decide +kernel
  have r10 : (mid left).cpu.reg 10 = 2 := by rfl
  have r25 : (mid left).cpu.reg 25 = word a.mem ((a.reg 19).toNat+136) := by rfl
  have r : left.cpu.reg 25 = word a.mem ((a.reg 19).toNat+136) := by rfl
  change (right (mid left)).cpu.reg 9 = _
  rw [h,k,r24,r25,r10,r,threshold,offset]
  change (if decide (v > 999999999) then
    ((v+3294967296)%2^32).toUInt64.toNat%2^32 else 2).toUInt64 = (count v).toUInt64
  rw [restore _ (Nat.mod_lt _ (by decide))]
  simp only [count,decide_eq_true_eq] <;> rfl

private theorem tested (a : CPU) :
    (counted a).pc = a.pc+44+(if skip (kind a.mem (a.reg 19).toNat) then 420 else 4) := by
  let v := kind a.mem (a.reg 19).toNat
  let y := (counted a).reg 9
  have cap : count v < 2^32 := by unfold count; split <;> omega
  change a.pc+44+(if decide (1 < y.toNat%2^32 ∧ y.toNat%2^32 < 2^31) then 420 else 4) =
    a.pc+44+(if skip v then 420 else 4)
  have aux (z : UInt64) (equal : z = (count v).toUInt64) :
      a.pc+44+(if decide (1 < z.toNat%2^32 ∧ z.toNat%2^32 < 2^31) then 420 else 4) =
      a.pc+44+(if skip v then 420 else 4) := by
    simp only [equal,restore (count v) cap,decide_eq_true_eq,skip] <;> rfl
  exact aux y (reg a)

def routes (s : Nat) (b : CPU) : Option CPU := do
  let c ← block s 12 b
  if c.pc = s+0x105bc7050 then block s 2 c else some c

def atChoice (a : CPU) := (([Op.core (.addSP 27 2168),.cbz 9 72]).foldl step
    ⟨counted a,false⟩).cpu

def destination (s v : Nat) : Nat :=
  if skip v then s+0x105bc71f0 else if v = 1000000000 then s+0x105bc709c else s+0x105bc7058

structure Routed (s : Nat) (a b : CPU) : Prop where
  pc : b.pc = destination s (kind a.mem (a.reg 19).toNat)
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  x21 : b.reg 21 = a.reg 21
  x22 : b.reg 22 = a.reg 22
  x28 : b.reg 28 = a.reg 28
  x27 : b.pc = s+0x105bc709c → b.reg 27 = (a.sp+2168).toUInt64

private theorem unaffected (a : CPU) : (counted a).sp = a.sp ∧ (counted a).mem = a.mem ∧
    (counted a).reg 21 = a.reg 21 ∧ (counted a).reg 22 = a.reg 22 ∧
    (counted a).reg 28 = a.reg 28 := by
  exact ⟨rfl,rfl,rfl,rfl,rfl⟩

private theorem keep (a : CPU) :
    (atChoice a).sp = a.sp ∧ (atChoice a).mem = a.mem ∧
    (atChoice a).reg 21 = a.reg 21 ∧ (atChoice a).reg 22 = a.reg 22 ∧
    (atChoice a).reg 28 = a.reg 28 ∧ (atChoice a).reg 27 = (a.sp+2168).toUInt64 := by
  have aux (b : CPU) :
      let y := ([Op.core (.addSP 27 2168),.cbz 9 72].foldl step ⟨b,false⟩).cpu
      y.sp = b.sp ∧ y.mem = b.mem ∧ y.reg 21 = b.reg 21 ∧ y.reg 22 = b.reg 22 ∧
      y.reg 28 = b.reg 28 ∧ y.reg 27 = (b.sp+2168).toUInt64 := by
    exact ⟨rfl,rfl,rfl,rfl,rfl,rfl⟩
  obtain ⟨e,f,i,j,k,l⟩ := aux (counted a)
  obtain ⟨sp,mem,r21,r22,r28⟩ := unaffected a
  exact ⟨e.trans sp,f.trans mem,i.trans r21,j.trans r22,k.trans r28,l.trans (by rw [sp])⟩

private theorem pcChoice (a : CPU) :
    (atChoice a).pc = (counted a).pc+4+(if ((counted a).reg 9).toNat%2^32 = 0 then 72 else 4) := by
  have aux (b : CPU) :
      let y := ([Op.core (.addSP 27 2168),.cbz 9 72].foldl step ⟨b,false⟩).cpu
      y.pc = b.pc+4+(if (b.reg 9).toNat%2^32 = 0 then 72 else 4) := by rfl
  exact aux (counted a)

theorem routed {a : CPU} {s : Nat} (code : Code a.mem s) (pos : a.pc = s+0x105bc7020) :
    ∃ b, routes s a = some b ∧ Routed s a b := by
  let v := kind a.mem (a.reg 19).toNat
  have eq : block s 12 a = some (counted a) :=
    folded (by rw [pos];exact code.kind) decoded.2.2.2.1
  have p : (counted a).pc = s+0x105bc7020+44+(if skip v then 420 else 4) := by
    rw [tested,pos]
  unfold routes
  rw [eq,Option.bind_eq_bind,Option.bind_some]
  by_cases high : skip v
  · rw [DeployStrictExit.selected high] at p
    rw [otherwiseBranch (show (counted a).pc ≠ s+0x105bc7050 by omega)]
    obtain ⟨sp,mem,r21,r22,r28⟩ := unaffected a
    refine ⟨_,rfl,?_,sp,mem,r21,r22,r28,by intro;omega⟩
    exact p.trans (by change _ = destination s v;rw [destination,DeployStrictExit.selected high])
  · rw [otherwiseBranch high] at p
    have q : (counted a).pc = s+0x105bc7050 := by omega
    rw [DeployStrictExit.selected q]
    have rd : instructions (counted a).mem s (counted a).pc 2 = some ticket := by
      rw [q,(unaffected a).2.1];exact code.test
    obtain ⟨sp,mem,r21,r22,r28,r27⟩ := keep a
    refine ⟨atChoice a,folded rd decoded.2.2.2.2.1,?_,sp,mem,r21,r22,r28,fun _ => r27⟩
    rw [pcChoice]
    change _ = destination s v
    have cap : count v < 2^32 := by unfold count;split <;> omega
    have width : v < 2^32 := Nat.mod_lt _ (by decide)
    have aux (x : Nat) (w : UInt64) (eqx : x = s+0x105bc7050) (eqw : w = (count v).toUInt64) :
        x+4+(if w.toNat%2^32 = 0 then 72 else 4) = destination s v := by
      simp only [eqx,eqw,restore (count v) cap,zero width,destination,otherwiseBranch high]
      split <;> omega
    exact aux _ _ q (reg a)

#print axioms zero
#print axioms routed
end Fastpq.Security.DeployFlow.Normal.Step
