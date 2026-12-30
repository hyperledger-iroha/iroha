import FastpqDeployRootSites

/-! The strict caller multiplies the inputs at SP+624 and SP+208.
X8 designates the 40-byte result immediately below the first input.
The next root call consumes this result from SP+584. -/
namespace Fastpq.Security.DeployRootProduct
open GuardSave (CPU Bank set)
open GuardPowerCaller (decode step)
open GuardPowerSteps (Kept)
open StrictField (Fp)
open GuardPre (read write)
open GuardPowerBytes (repr)
open DeployWords (strictEntry productEntry)
set_option maxRecDepth 16384
set_option maxHeartbeats 140000

def words := (DeployWords.strict.drop 178).take 4
def issue (s : CPU) := (words.mapM decode).map fun ops => ops.foldl step s
def run (slide : Nat) (s : CPU) := (issue s).bind (DeployCalls.product slide)
def link (slide : Nat) := slide+strictEntry+4*182
def args (r : Bank) (sp slide : Nat) :=
  set (set (set (set r 8 (sp+584).toUInt64) 0 (sp+624).toUInt64)
    1 (sp+208).toUInt64) 30 (link slide).toUInt64

theorem site :
    words.mapM decode = some [.sub 8 216,.sub 0 176,.add 1 208,.bl (4*0x9150)] := rfl

theorem sub176 (sp : Nat) : (sp+800).toUInt64 - (176 : Nat).toUInt64 = (sp+624).toUInt64 := by
  change UInt64.ofNat ((sp+624)+176) - UInt64.ofNat 176 = _
  rw [UInt64.ofNat_add,UInt64.add_sub_cancel]

theorem issued (slide : Nat) (s : CPU)
    (pos : s.pc = slide+strictEntry+4*178) (fp : s.reg 29 = (s.sp+800).toUInt64) :
    issue s = some ⟨s.sp,slide+productEntry,args s.reg s.sp slide,s.mem⟩ := by
  have old (v) : set s.reg 8 v 29 = (s.sp+800).toUInt64 := fp
  rw [issue,site]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardSave.step,
    GuardPowerFrame.subStep,show (1:Nat) ≠ 31 by decide,↓reduceIte,pos,old,fp,sub176,
    DeployRootSites.sub216,args,link,strictEntry,productEntry,Nat.add_assoc]

theorem multiplied (slide : Nat) (s : CPU) (x y : Fp)
    (pos : s.pc = slide+strictEntry+4*178) (low : 736 ≤ s.sp)
    (room : s.sp+816 < 2^64) (valid : slide+productEntry+520 < 2^64)
    (fp : s.reg 29 = (s.sp+800).toUInt64)
    (a : read s.mem (s.sp+624) = some x) (b : read s.mem (s.sp+208) = some y) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*182 ∧
      Kept s.reg t.reg ∧ read t.mem (s.sp+584) = some (GuardProduct.run x y) ∧
      (∀ i, i < s.sp-16 ∨ (s.sp ≤ i ∧ i < s.sp+584) ∨ s.sp+624 ≤ i → t.mem i = s.mem i) := by
  have ret : link slide < 2^64 := by
    unfold link strictEntry
    unfold productEntry at valid
    omega
  let r := args s.reg s.sp slide
  have same : Kept s.reg r := by
    intro i hi ne
    simp only [r,args,GuardSave.set,ne,show i ≠ 0 by omega,show i ≠ 1 by omega,
      show i ≠ 8 by omega,↓reduceIte]
  obtain ⟨last,halt,keep,_⟩ := DeployCalls.multiply
    ⟨s.sp,slide+productEntry,r,s.mem⟩ slide (s.sp+624) (s.sp+208) (s.sp+584) (link slide)
      x y rfl (by show 16 ≤ s.sp;omega) (repr (by omega)) (repr (by omega))
      (repr (by omega)) (repr ret) (Nat.le_add_right ..) (Nat.le_add_right ..)
      (Nat.le_add_right ..) a b
  rw [run,issued slide s pos fp,Option.bind_some]
  refine ⟨_,halt,rfl,rfl,DeployCalls.kept same keep,GuardPre.stored ..,?_⟩
  intro i out
  change write (GuardLeafFrame.save s.mem s.sp r) (s.sp+584) (GuardProduct.run x y) i = _
  rw [GuardPowerLeaves.outside _ _ _ _ (by omega),
    GuardLeafFrame.outside_byte _ _ _ _ (by omega) (by omega)]

#print axioms site
#print axioms sub176
#print axioms issued
#print axioms multiplied
end Fastpq.Security.DeployRootProduct
