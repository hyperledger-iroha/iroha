import FastpqDeployCalls
import FastpqGuardPowerMember

/-! In the node image the final preimage calculation is inline.
Words 460 to 474 supply the power, its square and the final product.
All three calls share memory. X29 must survive both prior calls. -/
namespace Fastpq.Security.DeployStrictTail
open StrictField (Fp)
open GuardSave (CPU Bank set)
open WideStack (Stack)
open DeployWords (strictEntry productEntry squareNEntry)
open GuardPowerSteps (Kept)
open GuardPowerBytes (repr)
open GuardPowerCaller (Op)
open GuardPre (read write)
set_option maxHeartbeats 140000
set_option maxRecDepth 16384

inductive Inst where
  | base (op : Op)
  | movz (d v : Nat)

def decode (w : Nat) : Option Inst :=
  if w/2^21 = 0x294 then some (.movz (w%32) (w/32%65536))
  else (GuardPowerCaller.decode w).map Inst.base

def step (s : CPU) : Inst → CPU
  | .base op => GuardPowerCaller.step s op
  | .movz d v => {s with reg := set s.reg d v.toUInt64,pc := s.pc+4}

def code (i : Nat) := ((DeployWords.strict.drop i).take 4).mapM decode
def issue (s : CPU) (i : Nat) := (code i).map fun ops => ops.foldl step s

theorem sites :
    code 467 = some [.base (.add 0 336),.base (.sub 1 216),.movz 2 1,.base (.bl (4*0x4550))] ∧
    code 471 = some [.base (.sub 8 216),.base (.add 0 336),.base (.sub 1 256),
      .base (.bl (4*0x902b))] := ⟨rfl,rfl⟩

def pc (slide i : Nat) := slide+strictEntry+4*i
def sq (r : Bank) (sp slide : Nat) :=
  set (set (set (set r 0 (sp+336).toUInt64) 1 (sp+584).toUInt64) 2 1) 30 (pc slide 471).toUInt64
def mul (r : Bank) (sp slide : Nat) :=
  set (set (set (set r 8 (sp+584).toUInt64) 0 (sp+336).toUInt64)
    1 (sp+544).toUInt64) 30 (pc slide 475).toUInt64

theorem sub (i n : Nat) : (i+n).toUInt64 - n.toUInt64 = i.toUInt64 := by
  change UInt64.ofNat (i+n) - UInt64.ofNat n = _
  rw [UInt64.ofNat_add,UInt64.add_sub_cancel]

theorem squareArgs (s : CPU) (sp slide : Nat) (stk : s.sp = sp) (pos : s.pc = pc slide 467)
    (fp : s.reg 29 = (sp+800).toUInt64) :
    issue s 467 = some ⟨sp,slide+squareNEntry,sq s.reg sp slide,s.mem⟩ := by
  rw [issue,sites.1]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,GuardPowerFrame.subStep,stk,pos,show (0:Nat) ≠ 31 by decide,↓reduceIte]
  have k : set s.reg 0 (sp+336).toUInt64 29 = (sp+800).toUInt64 := fp
  rw [k,sub (sp+584) 216]
  simp only [sq,pc,squareNEntry,strictEntry,Nat.add_assoc]
  rfl

theorem mulArgs (s : CPU) (sp slide : Nat) (stk : s.sp = sp) (pos : s.pc = pc slide 471)
    (fp : s.reg 29 = (sp+800).toUInt64) :
    issue s 471 = some ⟨sp,slide+productEntry,mul s.reg sp slide,s.mem⟩ := by
  rw [issue,sites.2]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,GuardPowerFrame.subStep,stk,pos,show (0:Nat) ≠ 31 by decide,↓reduceIte]
  have k (v) : set (set s.reg 8 v) 0 (sp+336).toUInt64 29 = (sp+800).toUInt64 := fp
  rw [k,fp,sub (sp+584) 216,sub (sp+544) 256]
  simp only [mul,pc,productEntry,strictEntry,Nat.add_assoc]

theorem top {slide : Nat} (v : slide+productEntry+520 < 2^64) (i : Nat) (h : i ≤ 475) :
    pc slide i < 2^64 := by unfold pc strictEntry; unfold productEntry at v;omega

def left (x : Fp) := GuardField.once (GuardPower.run x)
def value (x : Fp) := GuardProduct.run (left x) x

def next (slide : Nat) (s : CPU) := (issue s 467).bind (DeployCalls.square slide)
def last (slide : Nat) (s : CPU) := (issue s 471).bind (DeployCalls.product slide)

/-- No write touches the saved pairs, the next packing destination,
the original operand at +544, or any byte outside these three ranges. -/
def Stable (sp : Nat) (s t : Stack) :=
  ∀ i, (i < sp-512 ∨ sp ≤ i) → (i < sp+336 ∨ sp+376 ≤ i) →
    (i < sp+584 ∨ sp+624 ≤ i) → t i = s i

theorem Stable.trans {sp : Nat} {s t u : Stack} (a : Stable sp s t) (b : Stable sp t u) :
    Stable sp s u :=
  fun i h j k => (b i h j k).trans (a i h j k)

theorem saved (s : Stack) (sp : Nat) (r : Bank) (x : Fp) (low : 512 ≤ sp) :
    Stable sp s (write (GuardLeafFrame.save s sp r) (sp+584) x) := by
  intro i hi _ k
  rw [GuardPowerLeaves.outside _ _ _ _ k,GuardLeafFrame.outside_byte _ _ _ _ (by omega) (by omega)]

theorem squared (t : CPU) (sp slide : Nat) (x : Fp)
    (pos : t.pc = pc slide 467) (stk : t.sp = sp) (fp : t.reg 29 = (sp+800).toUInt64)
    (low : 512 ≤ sp) (room : sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (h : read t.mem (sp+584) = some (GuardPower.run x)) (v : read t.mem (sp+544) = some x) :
    ∃ u, next slide t = some u ∧ u.pc = pc slide 471 ∧ u.sp = sp ∧ Kept t.reg u.reg ∧
      read u.mem (sp+336) = some (left x) ∧ read u.mem (sp+544) = some x ∧ Stable sp t.mem u.mem := by
  let r := sq t.reg sp slide
  obtain ⟨w,run,k,_⟩ := DeployCalls.once ⟨sp,slide+squareNEntry,r,t.mem⟩
    slide (sp+584) (sp+336) (pc slide 471) _ rfl (by show 16 ≤ sp;omega)
    (repr (by omega)) (repr (by omega)) rfl (repr (top valid _ (by decide)))
    (Nat.le_add_right ..) (Nat.le_add_right ..) h
  have same : Kept t.reg r := by
    intro i hi ne
    simp only [r,sq,GuardSave.set,ne,show i ≠ 0 by omega,show i ≠ 1 by omega,
      show i ≠ 2 by omega,↓reduceIte]
  rw [next,squareArgs t sp slide stk pos fp,Option.bind_some]
  refine ⟨_,run,rfl,rfl,DeployCalls.kept same k,GuardPre.stored ..,?_,?_⟩
  case refine_2 =>
    intro i hi j k
    exact (GuardPowerLeaves.outside _ (sp+336) (left x) _ j).trans
      (saved t.mem sp r (left x) low i hi j k)
  change read (write (write (GuardLeafFrame.save t.mem sp r) (sp+584) (left x))
    (sp+336) (left x)) (sp+544) = _
  rw [GuardPre.other _ _ _ _ (by omega),GuardPre.other _ _ _ _ (by omega),
    GuardPowerLeaves.afterSave _ _ _ _ (by omega) (by omega),v]

theorem multiplied (u : CPU) (sp slide : Nat) (x : Fp)
    (pos : u.pc = pc slide 471) (stk : u.sp = sp) (fp : u.reg 29 = (sp+800).toUInt64)
    (low : 512 ≤ sp) (room : sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (h : read u.mem (sp+336) = some (left x)) (v : read u.mem (sp+544) = some x) :
    ∃ w, last slide u = some w ∧ w.pc = pc slide 475 ∧ w.sp = sp ∧ Kept u.reg w.reg ∧
      read w.mem (sp+584) = some (value x) ∧ Stable sp u.mem w.mem := by
  let r := mul u.reg sp slide
  obtain ⟨w,run,k,_⟩ := DeployCalls.multiply ⟨sp,slide+productEntry,r,u.mem⟩
    slide (sp+336) (sp+544) (sp+584) (pc slide 475) _ _ rfl (by show 16 ≤ sp;omega)
    (repr (by omega)) (repr (by omega)) (repr (by omega)) (repr (top valid _ (by decide)))
    (Nat.le_add_right ..) (Nat.le_add_right ..) (Nat.le_add_right ..) h v
  have same : Kept u.reg r := by
    intro i hi ne
    simp only [r,mul,GuardSave.set,ne,show i ≠ 0 by omega,show i ≠ 1 by omega,
      show i ≠ 8 by omega,↓reduceIte]
  rw [last,mulArgs u sp slide stk pos fp,Option.bind_some]
  exact ⟨_,run,rfl,rfl,DeployCalls.kept same k,GuardPre.stored ..,saved u.mem sp r _ low⟩

def run (s : Stack) (sp slide : Nat) (r : Bank) :=
  ((DeployPower.run .strict s sp slide r).bind (next slide)).bind (last slide)

theorem executed (s : Stack) (sp slide : Nat) (r : Bank) (x : Fp)
    (low : 512 ≤ sp) (room : sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (ready : GuardPowerCopy.Ready .strict sp r) (raw : read s (sp+544) = some x) :
    ∃ w, run s sp slide r = some w ∧ w.pc = pc slide 475 ∧ w.sp = sp ∧ Kept r w.reg ∧
      read w.mem (sp+584) = some (value x) ∧ Stable sp s w.mem := by
  obtain ⟨t,call,out⟩ := DeployPower.resumed .strict s sp slide r x low room valid ready raw
  have arg : read t.mem (sp+544) = some x :=
    (DeployCalls.unchanged out _ (by omega)
      (by simp only [GuardPowerCaller.input];omega)
      (by simp only [GuardPowerCaller.output];omega)).trans raw
  have fp : t.reg 29 = (sp+800).toUInt64 := (out.bank 29 (by decide) (by decide)).trans ready.2
  have ret := DeployCalls.source out
  simp only [GuardPowerCaller.output] at ret
  obtain ⟨u,first,pos,stk,k,h,v,m⟩ := squared t sp slide x out.pc out.stack fp
    low room valid ret arg
  obtain ⟨w,second,pos',stk',k',got,m'⟩ := multiplied u sp slide x pos stk
    ((k 29 (by decide) (by decide)).trans fp) low room valid h v
  have keep : Stable sp s t.mem := fun i hi j k => DeployPower.footprint _ _ _ _ _ _ _ out i hi j k
  exact ⟨w,by rw [run,call,Option.bind_some,first,Option.bind_some,second],
    pos',stk',DeployCalls.kept out.bank (DeployCalls.kept k k'),got,keep.trans (m.trans m')⟩

/-- At word 475 the input of the first packing call gives exactly the
comparison in the preimage predicate. -/
theorem comparison (s : Stack) (sp slide : Nat) (r : Bank) (up wp e : Fp)
    (low : 512 ≤ sp) (room : sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (ready : GuardPowerCopy.Ready .strict sp r)
    (raw : read s (sp+544) = some (GuardPowerMember.finalInput up wp e)) :
    ∃ w, run s sp slide r = some w ∧ w.pc = pc slide 475 ∧ w.sp = sp ∧ Kept r w.reg ∧
      (read w.mem (sp+584)).map (fun x => GuardCompare.run x GuardConstants.unit) =
        some (FiatPoint.preimage up wp e) := by
  obtain ⟨w,halt,pos,stk,k,got,_⟩ := executed s sp slide r _ low room valid ready raw
  refine ⟨w,halt,pos,stk,k,?_⟩
  rw [got,← GuardField.final_eq]
  rfl

#print axioms sites
#print axioms squareArgs
#print axioms mulArgs
#print axioms executed
#print axioms comparison
end Fastpq.Security.DeployStrictTail
