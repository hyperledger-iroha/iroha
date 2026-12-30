import FastpqDeployLiftMemory
import FastpqDeployLiftLateArithmetic

/-! Join the five scalar segments of the strict lift. The root and
twice the offset are recovered through the spilled words actually
read by the caller. All three outputs of the first segment remain
in one stack until the next leaf calls. -/
namespace Fastpq.Security.DeployLiftLate
open StrictField (Fp Limbs)
open GuardSave (CPU Bank)
open GuardCarry (top base)
open GuardPre (read write)
open GuardPowerSteps (Kept)
open DeployWords (strictEntry productEntry)
open DeployLiftInputs (Pending Twice recover)
open DeployLiftCode (Site entry slots prefixRun issued run result dest)
open DeployLiftMemory (bank frame image)
open DeployLiftLateArithmetic (untouched)
set_option maxRecDepth 24000
set_option maxHeartbeats 200000

def first (slide : Nat) (s : CPU) :=
  ((run .up slide s).bind (run .root slide)).bind (run .copy slide)
def second := run .sum
def last := run .diff

structure Up (r : Bank) (x : Fp) : Prop where
  a : (r 19).toNat = x.raw.a
  b : (r 22).toNat = x.raw.b
  c : (r 25).toNat = x.raw.c
  d : (r 26).toNat = x.raw.d
  e : (r 24).toNat = x.raw.e

theorem Up.move {r t : Bank} {x : Fp} (h : Up r x)
    (k : ∀ i, 19 ≤ i → i ≠ 28 → i ≠ 30 → t i = r i) : Up t x := by
  obtain ⟨a,b,c,d,e⟩ := h
  constructor <;> simp (disch := decide) only [k,a,b,c,d,e]

theorem Up.shift {r t : Bank} {x : Fp} (h : Up r x) (k : Kept r t) : Up t x :=
  h.move (fun i hi _ ne => k i hi ne)

theorem Up.value {s : CPU} {x : Fp} (h : Up s.reg x) :
    DeployLiftLateArithmetic.up (entry s) = x.raw := by
  change Limbs.mk (s.reg 19).toNat (s.reg 22).toNat (s.reg 25).toNat (s.reg 26).toNat
    (s.reg 24).toNat = _
  rw [h.a,h.b,h.c,h.d,h.e]

structure Stored (s t : CPU) (slide : Nat) (upVal root e : Fp) : Prop where
  stk : t.sp = s.sp
  pc : t.pc = slide+strictEntry+4*370
  r20 : t.reg 20 = s.reg 20
  r21 : t.reg 21 = s.reg 21
  fp : t.reg 29 = s.reg 29
  top : t.reg 23 = GuardCarry.top.toUInt64
  factor : t.reg 28 = 19
  up : Up t.reg upVal
  one : read t.mem (s.sp+384) = some upVal
  two : read t.mem (s.sp+424) = some root
  three : read t.mem (s.sp+336) = some e
  outside : ∀ i, i < s.sp+336 ∨ s.sp+464 ≤ i → t.mem i = s.mem i

variable {k : Site} {s : CPU}

private theorem kept (i : Nat) (ok : DeployLiftLateArithmetic.retained k i)
    (fp : s.reg 29 = (s.sp+800).toUInt64) (room : s.sp+816 < 2^64) :
    (result k s).reg i = s.reg i := by
  have h : 14 ≤ i := by cases k <;> simp only [DeployLiftLateArithmetic.retained] at ok <;> omega
  rw [bank k s i h,untouched _ _ _ ok]
  by_cases hi : i = 29
  · subst i
    rw [frame _ fp room,fp];rfl
  · simp [hi,entry,DeployRootNeg.view,DeployLiftCode.start]

private theorem written (k : Site) (x : Fp) (fp : s.reg 29 = (s.sp+800).toUInt64)
    (room : s.sp+816 < 2^64) (out : slots k (prefixRun k (entry s)) = x.raw) :
    (result k s).mem = write s.mem (s.sp+dest k) x := by
  have ok : DeployLiftLateArithmetic.retained k 29 := by cases k <;> simp only [DeployLiftLateArithmetic.retained] <;> decide
  exact image _ _ _ ((untouched k _ 29 ok).trans (frame _ fp room)) out

private theorem captured (r : Bank) (q : GuardInlineOps.State) (x : Fp)
    (h : slots .up q = x.raw)
    (reg : ∀ i, 14 ≤ i → r i = (if i = 29 then s.sp+q.r i else q.r i).toUInt64) :
    Up r x := by
  have word (i p : Nat) (hi : 14 ≤ i) (ne : i ≠ 29)
      (eq : q.r i = p) (hp : p ≤ StrictField.B) :
      (r i).toNat = p := by
    rw [reg i hi,eq]
    simp only [ne,↓reduceIte]
    exact GuardPowerBytes.repr (Nat.lt_of_le_of_lt hp (by decide))
  obtain ⟨a,b,c,d,e⟩ := x.tight
  exact ⟨word 19 _ (by decide) (by decide) (congrArg Limbs.a h) a,
    word 22 _ (by decide) (by decide) (congrArg Limbs.b h) b,
    word 25 _ (by decide) (by decide) (congrArg Limbs.c h) c,
    word 26 _ (by decide) (by decide) (congrArg Limbs.d h) d,
    word 24 _ (by decide) (by decide) (congrArg Limbs.e h) e⟩

theorem preliminary (slide : Nat) (s : CPU) (x y : Fp)
    (pos : s.pc = slide+strictEntry+4*302) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (fp : s.reg 29 = (s.sp+800).toUInt64)
    (bias : s.reg 21 = base.toUInt64) (pending : Pending s.reg x)
    (arg : read s.mem (s.sp+624) = some y) :
    ∃ t, run .up slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*337 ∧
      t.reg 20 = s.reg 20 ∧ t.reg 21 = s.reg 21 ∧ t.reg 29 = s.reg 29 ∧
      t.reg 27 = s.reg 27 ∧ t.reg 23 = top.toUInt64 ∧ t.reg 14 = 19 ∧
      Up t.reg (GuardCarry.sub x y) ∧ t.mem = write s.mem (s.sp+384) (GuardCarry.sub x y) := by
  have h : (entry s).r 21 = base := by change (s.reg 21).toNat = _;rw [bias];rfl
  have a := DeployLiftLateArithmetic.preliminary _ (frame _ fp room) h
  rw [DeployLiftLateArithmetic.pendingAt _ _ pending,DeployLiftLateArithmetic.loaded _ _ _ arg,
    DeployLiftLateArithmetic.sub_eq] at a
  obtain ⟨j,k,_⟩ := DeployLiftLateArithmetic.constants (entry s)
  refine ⟨result .up s,issued .up slide s pos room valid fp,rfl,congrArg (·+4*35) pos,
    kept (k := .up) _ (.inl rfl) fp room,kept (k := .up) _ (.inr (.inl rfl)) fp room,
    kept (k := .up) _ (.inr (.inr (.inr rfl))) fp room,kept (k := .up) _ (.inr (.inr (.inl rfl))) fp room,
    ?_,?_,captured (s := s) _ _ _ a (bank .up s),written .up _ fp room a⟩
  · rw [bank _ _ _ (by decide),k];rfl
  · rw [bank _ _ _ (by decide),j];rfl

theorem doubled (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*337) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (fp : s.reg 29 = (s.sp+800).toUInt64)
    (factor : s.reg 14 = 19) (arg : recover s = some x) :
    ∃ t, run .root slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*364 ∧
      (∀ i, 19 ≤ i → i ≠ 28 → i ≠ 30 → t.reg i = s.reg i) ∧ t.reg 28 = 19 ∧
      t.mem = write s.mem (s.sp+424) (GuardCarry.double x) := by
  have h : (entry s).r 14 = 19 := by change (s.reg 14).toNat = _;rw [factor];rfl
  have a := DeployLiftLateArithmetic.doubled _ h
  rw [DeployLiftLateArithmetic.rootAt _ _ arg] at a
  refine ⟨result .root s,issued .root slide s pos room valid fp,rfl,congrArg (·+4*27) pos,
    fun i hi ne _ => kept (k := .root) _ ⟨hi,ne⟩ fp room,?_,written .root (GuardCarry.double x) fp room a⟩
  rw [bank _ _ _ (by decide),(DeployLiftLateArithmetic.constants (entry s)).2.2]
  rfl

theorem moved (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*364) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (fp : s.reg 29 = (s.sp+800).toUInt64)
    (arg : Twice s x) :
    ∃ t, run .copy slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*370 ∧
      Kept s.reg t.reg ∧ t.mem = write s.mem (s.sp+336) x := by
  have a := (DeployLiftLateArithmetic.moved (entry s)).trans (DeployLiftLateArithmetic.twiceAt _ _ arg)
  exact ⟨result .copy s,issued .copy slide s pos room valid fp,rfl,congrArg (·+4*6) pos,
    fun i hi _ => kept (k := .copy) _ hi fp room,written .copy _ fp room a⟩

theorem stored (slide : Nat) (s : CPU) (x y root e : Fp)
    (pos : s.pc = slide+strictEntry+4*302) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (fp : s.reg 29 = (s.sp+800).toUInt64)
    (bias : s.reg 21 = base.toUInt64) (pending : Pending s.reg x)
    (arg : read s.mem (s.sp+624) = some y) (a : recover s = some root) (b : Twice s e) :
    ∃ t, first slide s = some t ∧ Stored s t slide (GuardCarry.sub x y) (GuardCarry.double root) e := by
  obtain ⟨u,c1,stk1,p1,a1,b1,f1,d1,hi,n,up,m1⟩ :=
    preliminary slide s x y pos room valid fp bias pending arg
  have eq1 (i : Nat) (h : s.sp+16 ≤ i) (j : i < s.sp+88) : u.mem i = s.mem i := by
    rw [m1]
    exact GuardPowerLeaves.outside _ _ _ _ (by omega)
  have ufp : u.reg 29 = (u.sp+800).toUInt64 := by rw [f1,stk1,fp]
  have rec1 : recover u = some root :=
    (DeployLiftInputs.recovered s u stk1 (fun i h j => eq1 i (by omega) j)).trans a
  have twice1 := b.shift stk1 d1 (fun i h j => eq1 i h (by omega))
  obtain ⟨v,c2,stk2,p2,k2,factor,m2⟩ :=
    doubled slide u root p1 (by rw [stk1];exact room) valid ufp n rec1
  have vfp : v.reg 29 = (v.sp+800).toUInt64 := by
    rw [k2 29 (by decide) (by decide) (by decide),ufp,stk2]
  have twice2 : Twice v e := by
    apply twice1.shift stk2 (k2 27 (by decide) (by decide) (by decide))
    intro i _ j
    rw [m2]
    exact GuardPowerLeaves.outside _ _ _ _ (by omega)
  obtain ⟨t,c3,stk3,p3,k3,m3⟩ := moved slide v e p2 (by rw [stk2,stk1];exact room) valid vfp twice2
  have keep (i : Nat) (lo : 19 ≤ i) (ne : i ≠ 28) (nr : i ≠ 30) : t.reg i = u.reg i :=
    (k3 i lo nr).trans (k2 i lo ne nr)
  have stack := stk3.trans (stk2.trans stk1)
  rw [stk1] at m2
  rw [stk2,stk1] at m3
  refine ⟨t,by rw [first,c1,Option.bind_some,c2,Option.bind_some,c3],
    ⟨stack,p3,(keep 20 (by decide) (by decide) (by decide)).trans a1,
      (keep 21 (by decide) (by decide) (by decide)).trans b1,
      (keep 29 (by decide) (by decide) (by decide)).trans f1,
      (keep 23 (by decide) (by decide) (by decide)).trans hi,
      (k3 28 (by decide) (by decide)).trans factor,up.move keep,?_,?_,?_,?_⟩⟩
  · rw [m3,GuardPre.other _ _ _ _ (by omega),m2,GuardPre.other _ _ _ _ (by omega),m1,GuardPre.stored]
  · rw [m3,GuardPre.other _ _ _ _ (by omega),m2,GuardPre.stored]
  · rw [m3,GuardPre.stored]
  · intro i out
    rw [m3,GuardPowerLeaves.outside _ _ _ _ (by omega),
      m2,GuardPowerLeaves.outside _ _ _ _ (by omega),m1,GuardPowerLeaves.outside _ _ _ _ (by omega)]

theorem summed (slide : Nat) (s : CPU) (x y : Fp)
    (pos : s.pc = slide+strictEntry+4*374) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (fp : s.reg 29 = (s.sp+800).toUInt64)
    (factor : s.reg 28 = 19) (up : Up s.reg x) (arg : read s.mem (s.sp+584) = some y) :
    ∃ t, second slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*400 ∧
      Kept s.reg t.reg ∧ t.mem = write s.mem (s.sp+624) (GuardCarry.add x y) := by
  have h : (entry s).r 28 = 19 := by change (s.reg 28).toNat = _;rw [factor];rfl
  have a := DeployLiftLateArithmetic.summed _ (frame _ fp room) h
  rw [up.value,DeployLiftLateArithmetic.loaded _ _ _ arg] at a
  exact ⟨result .sum s,issued .sum slide s pos room valid fp,rfl,congrArg (·+4*26) pos,
    fun i hi _ => kept (k := .sum) _ hi fp room,written .sum (GuardCarry.add x y) fp room a⟩

theorem subtracted (slide : Nat) (s : CPU) (x y : Fp)
    (pos : s.pc = slide+strictEntry+4*413) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (fp : s.reg 29 = (s.sp+800).toUInt64)
    (bias : s.reg 21 = base.toUInt64) (hi : s.reg 23 = top.toUInt64) (factor : s.reg 28 = 19)
    (a : read s.mem (s.sp+544) = some x) (b : read s.mem (s.sp+584) = some y) :
    ∃ t, last slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*448 ∧
      Kept s.reg t.reg ∧ t.mem = write s.mem (s.sp+504) (GuardCarry.sub x y) := by
  have n : (entry s).r 28 = 19 := by change (s.reg 28).toNat = _;rw [factor];rfl
  have r : (entry s).r 21 = base := by change (s.reg 21).toNat = _;rw [bias];rfl
  have h : (entry s).r 23 = top := by change (s.reg 23).toNat = _;rw [hi];rfl
  have v := DeployLiftLateArithmetic.difference _ (frame _ fp room) r h n
  rw [DeployLiftLateArithmetic.loaded _ _ _ a,DeployLiftLateArithmetic.loaded _ _ _ b,
    DeployLiftLateArithmetic.sub_eq] at v
  exact ⟨result .diff s,issued .diff slide s pos room valid fp,rfl,congrArg (·+4*35) pos,
    fun i ge _ => kept (k := .diff) _ ge fp room,written .diff _ fp room v⟩

#print axioms Up.shift
#print axioms Up.value
#print axioms preliminary
#print axioms doubled
#print axioms moved
#print axioms stored
#print axioms summed
#print axioms subtracted
end Fastpq.Security.DeployLiftLate
