import FastpqDeployRootPrefix

/-! Both strict-to-root calls in the deployed arm64 image. The strict
SP is the caller's frame base. The root routine reserves 224 bytes
below it and establishes its own frame pointer before the nested calls. -/
namespace Fastpq.Security.DeployRootSites
open GuardSave (CPU Bank set)
open GuardPowerCaller (Op decode step)
open GuardPowerCopy (rootRegs)
open GuardPowerSteps (Kept)
open GuardRootFrame (candidate square)
open DeployWords (strictEntry rootEntry productEntry)
open StrictField (Fp)
open GuardPre (read)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000

inductive Site where
  | first | second
  deriving DecidableEq, Repr

def index : Site → Nat | .first => 158 | .second => 182
def input : Site → Nat | .first => 464 | .second => 584
def pc (k : Site) (slide : Nat) := slide+strictEntry+4*index k
def link (k : Site) (slide : Nat) := pc k slide+12

def ops : Site → List Op
  | .first => [.add 0 336,.add 1 464,.bl 0x688]
  | .second => [.add 0 336,.sub 1 216,.bl 0x628]

def words (k : Site) := (DeployWords.strict.drop (index k)).take 3

theorem sites (k : Site) : (words k).mapM decode = some (ops k) := by cases k <;> rfl

def args (k : Site) (r : Bank) (sp slide : Nat) : Bank :=
  set (set (set r 0 (sp+336).toUInt64) 1 (sp+input k).toUInt64) 30 (link k slide).toUInt64

def issue (k : Site) (s : CPU) := ((words k).mapM decode).map fun l => l.foldl step s

theorem sub216 (sp : Nat) : (sp+800).toUInt64 - (216 : Nat).toUInt64 = (sp+584).toUInt64 := by
  change UInt64.ofNat ((sp+584)+216) - UInt64.ofNat 216 = _
  rw [UInt64.ofNat_add,UInt64.add_sub_cancel]

theorem issued (k : Site) (s : CPU) (sp slide : Nat) (pos : s.pc = pc k slide)
    (stk : s.sp = sp) (fp : s.reg 29 = (sp+800).toUInt64) :
    issue k s = some ⟨sp,slide+rootEntry,args k s.reg sp slide,s.mem⟩ := by
  rw [issue,sites]
  have old (w) : set s.reg 0 w 29 = (sp+800).toUInt64 := fp
  cases k <;>
    simp only [ops,Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardSave.step,
      GuardPowerFrame.subStep,stk,pos,show (0:Nat) ≠ 31 by decide,show (1:Nat) ≠ 31 by decide,
      ↓reduceIte,old,sub216,args,input,link,pc,index,strictEntry,rootEntry,Nat.add_assoc,
      Nat.reduceMul,Nat.reduceAdd]

theorem pointers (k : Site) (r : Bank) (sp slide : Nat)
    (fp : r 29 = (sp+800).toUInt64) (room : sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) :
    let t := args k r sp slide
    (t 0).toNat = sp+336 ∧ (t 1).toNat = sp+input k ∧
    (t 30).toNat = link k slide ∧ (t 29).toNat = sp+800 ∧ Kept r t := by
  have bound : input k ≤ 584 := by cases k <;> decide
  have high : link k slide < 2^64 := by
    unfold productEntry at valid
    cases k <;> simp only [link,pc,index,strictEntry] <;> omega
  refine ⟨GuardPowerBytes.repr (by omega),GuardPowerBytes.repr (by omega),GuardPowerBytes.repr high,?_,?_⟩
  · change (r 29).toNat = _
    rw [fp,GuardPowerBytes.repr (by omega)]
  · intro i hi ne
    simp only [args,GuardSave.set,ne,show i ≠ 0 by omega,show i ≠ 1 by omega,↓reduceIte]

def enter (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = slide+rootEntry ∧ 224 ≤ t.sp then
    DeployRootPrefix.run t.mem (t.sp-224) slide t.reg
  else none

def run (k : Site) (slide : Nat) (s : CPU) := (issue k s).bind (enter slide)

theorem executed (k : Site) (s : CPU) (sp slide : Nat) (x : Fp)
    (pos : s.pc = pc k slide) (stk : s.sp = sp) (fp : s.reg 29 = (sp+800).toUInt64)
    (low : 736 ≤ sp) (room : sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (h : read s.mem (sp+input k) = some x) :
    ∃ t, run k slide s = some t ∧ t.sp = sp-224 ∧ t.pc = slide+rootEntry+4*25 ∧
      Kept (rootRegs (args k s.reg sp slide) (sp-224)) t.reg ∧
      (t.reg 19).toNat = sp+336 ∧ (t.reg 20).toNat = sp+input k ∧
      (t.reg 29).toNat = sp-16 ∧
      read t.mem (sp-224) = some (candidate x) ∧
      read t.mem (sp-224+40) = some (square x) ∧
      read t.mem (sp-224+80) = some (square x) := by
  obtain ⟨dst,src,_,_,_⟩ := pointers k s.reg sp slide fp room valid
  have bound : input k ≤ 584 := by cases k <;> decide
  let r := args k s.reg sp slide
  obtain ⟨t,halt,stack,address,kept,x19,x20,values⟩ :=
    DeployRootPrefix.executed s.mem (sp-224) slide r x (by omega) (by omega) valid
      (by rw [src]; omega) (by rw [src];omega) (by rw [src];exact h)
  refine ⟨t,?_,stack,address,kept,(congrArg UInt64.toNat x19).trans dst,
    (congrArg UInt64.toNat x20).trans src,?_,values⟩
  · rw [run,issued k s sp slide pos stk fp,Option.bind_some]
    simp only [enter,show 224 ≤ sp by omega,and_self,↓reduceIte]
    exact halt
  · rw [kept 29 (by decide) (by decide)]
    change (sp-224+208).toUInt64.toNat = _
    rw [GuardPowerBytes.repr (by omega)]
    omega

#print axioms sites
#print axioms sub216
#print axioms issued
#print axioms pointers
#print axioms executed
end Fastpq.Security.DeployRootSites
