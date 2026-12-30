import FastpqDeployRootInput

/-! Strict words 61–65 multiply the squared coordinate by Edwards d. ADRP and ADD
form the address of the first operand, a literal in the deployed image.
The second operand is stack-resident. The literal may lie on either side
of the stack and must survive the leaf's register save before it is read. -/
namespace Fastpq.Security.DeployOpeningCurve
open StrictField (Fp)
open GuardSave (CPU set)
open WideStack (Stack get)
open DeployWords (strictEntry productEntry curveEntry)
open DeployPackSites (decode step)
open GuardPowerBytes (repr)
open GuardPowerSteps (Kept)
open GuardPre (read write)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000

def Mapped (slide : Nat) (m : Stack) : Prop :=
  get m (slide+curveEntry) 40 = DeployWords.curve

theorem literal : DeployWords.curve = GuardPre.bytes GuardConstants.curve := rfl

theorem Mapped.read {slide m} (h : Mapped slide m) :
    read m (slide+curveEntry) = some GuardConstants.curve := by
  rw [GuardPre.read,h,literal,GuardPre.roundtrip]

def code := ((DeployWords.strict.drop 61).take 5).mapM decode
def pc (slide i : Nat) := slide+strictEntry+4*i
def args (s : CPU) (slide : Nat) :=
  set (set (set (set s.reg 0 (slide+curveEntry).toUInt64) 8 (s.sp+336).toUInt64)
    1 (s.sp+128).toUInt64) 30 (pc slide 66).toUInt64
def issue (s : CPU) := code.map fun ops => ops.foldl step s
def run (slide : Nat) (s : CPU) := (issue s).bind (DeployCalls.product slide)

theorem site : code = some [.adrp 0 50615,.add 0 0 2440,
    .call (.add 8 336),.call (.add 1 128),.call (.bl (4*0x91c4))] := rfl

theorem pages (slide : Nat) (aligned : slide%4096 = 0) :
    (pc slide 61/4096+50615)*4096+2440 = slide+curveEntry := by
  unfold pc strictEntry curveEntry
  omega

theorem issued (s : CPU) (slide : Nat) (pos : s.pc = pc slide 61)
    (aligned : slide%4096 = 0) :
    issue s = some ⟨s.sp,slide+productEntry,args s slide,s.mem⟩ := by
  rw [issue,site]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,pos,show (1:Nat) ≠ 31 by decide,show (8:Nat) ≠ 31 by decide,↓reduceIte]
  have k (v) : set s.reg 0 v 0 = v := rfl
  have v : ((pc slide 61/4096+50615)*4096).toUInt64 + (2440 : Nat).toUInt64 =
      (slide+curveEntry).toUInt64 := by
    rw [← pages slide aligned]
    exact (UInt64.ofNat_add _ _).symm
  have same (a b) : set (set s.reg 0 a) 0 b = set s.reg 0 b := by
    funext i
    by_cases h : i = 0 <;> simp [GuardSave.set,h]
  rw [k,v,same]
  simp only [args,pc,strictEntry,productEntry,Nat.add_assoc,Nat.reduceMul,Nat.reduceAdd]

open GuardPowerLeaves (outside)
open GuardLeafFrame (save)

theorem multiplied (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*61) (low : 736 ≤ s.sp) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (pages : slide%4096 = 0)
    (safe : slide+curveEntry+40 ≤ 2^64)
    (sep : slide+curveEntry+40 ≤ s.sp-736 ∨ s.sp+816 ≤ slide+curveEntry)
    (img : Mapped slide s.mem) (a : read s.mem (s.sp+128) = some x) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*66 ∧
      Kept s.reg t.reg ∧ read t.mem (s.sp+336) = some (GuardProduct.run GuardConstants.curve x) ∧
      (∀ i, i < s.sp-16 ∨ (s.sp ≤ i ∧ i < s.sp+336) ∨ s.sp+376 ≤ i → t.mem i = s.mem i) := by
  have lhs : (args s slide 0).toNat = slide+curveEntry := repr (by omega)
  have rhs : (args s slide 1).toNat = s.sp+128 := repr (by omega)
  have d : (args s slide 8).toNat = s.sp+336 := repr (by omega)
  have ret : (args s slide 30).toNat = pc slide 66 := by
    unfold productEntry at valid
    exact repr (by unfold pc strictEntry;omega)
  obtain ⟨r,call,k⟩ := DeployRootInput.product s.mem s.sp (DeployPower.targets slide).mulSlide (args s slide)
    GuardConstants.curve x (by omega) (by rw [lhs];omega) (by rw [rhs];omega)
    (by rw [d];omega) (by rw [lhs];exact img.read) (by rw [rhs];exact a)
  rw [d,ret] at call
  rw [run,issued s slide pos pages,Option.bind_some]
  simp only [DeployCalls.product,↓reduceIte]
  refine ⟨_,call,rfl,rfl,?_,GuardPre.stored ..,?_⟩
  · intro i h n
    change r i = _
    rw [k i h]
    simp only [args,GuardSave.set,n,show i ≠ 0 by omega,show i ≠ 1 by omega,
      show i ≠ 8 by omega,↓reduceIte]
  · intro i out
    change write (save s.mem s.sp (args s slide)) (s.sp+336)
      (GuardProduct.run GuardConstants.curve x) i = _
    rw [outside _ _ _ _ (by omega),GuardLeafFrame.outside_byte _ _ _ _ (by omega) (by omega)]

#print axioms literal
#print axioms Mapped.read
#print axioms site
#print axioms pages
#print axioms issued
#print axioms multiplied
end Fastpq.Security.DeployOpeningCurve
