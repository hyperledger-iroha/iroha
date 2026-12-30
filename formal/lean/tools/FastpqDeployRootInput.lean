import FastpqDeployRootSites
import FastpqDeployRootCorrect

/-! Strict words 153–157 prepare the first root argument. ADRP and ADD
form the address of the first operand, a literal in the deployed image.
The second operand is stack-resident. The literal may lie on either side
of the stack and must survive the leaf's register save before it is read. -/
namespace Fastpq.Security.DeployRootInput
open StrictField (Fp)
open GuardSave (CPU Bank set)
open WideStack (Stack get)
open DeployWords (strictEntry productEntry differenceEntry)
open DeployPackSites (decode step)
open GuardPowerBytes (repr)
open GuardPowerSteps (Kept)
open GuardPre (read write)
set_option maxRecDepth 16384
set_option maxHeartbeats 160000

def Mapped (slide : Nat) (m : Stack) : Prop :=
  get m (slide+differenceEntry) 40 = DeployWords.difference

theorem literal : DeployWords.difference = GuardPre.bytes GuardConstants.difference := rfl

theorem Mapped.read {slide m} (h : Mapped slide m) :
    read m (slide+differenceEntry) = some GuardConstants.difference := by
  rw [GuardPre.read,h,literal,GuardPre.roundtrip]

def code := ((DeployWords.strict.drop 153).take 5).mapM decode
def pc (slide i : Nat) := slide+strictEntry+4*i
def args (s : CPU) (slide : Nat) :=
  set (set (set (set s.reg 0 (slide+differenceEntry).toUInt64) 8 (s.sp+464).toUInt64)
    1 (s.sp+168).toUInt64) 30 (pc slide 158).toUInt64
def issue (s : CPU) := code.map fun ops => ops.foldl step s
def run (slide : Nat) (s : CPU) := (issue s).bind (DeployCalls.product slide)

theorem site : code = some [.adrp 0 50615,.add 0 0 2480,
    .call (.add 8 464),.call (.add 1 168),.call (.bl (4*0x9168))] := rfl

theorem pages (slide : Nat) (aligned : slide%4096 = 0) :
    (pc slide 153/4096+50615)*4096+2480 = slide+differenceEntry := by
  unfold pc strictEntry differenceEntry
  omega

theorem issued (s : CPU) (slide : Nat) (pos : s.pc = pc slide 153)
    (aligned : slide%4096 = 0) :
    issue s = some ⟨s.sp,slide+productEntry,args s slide,s.mem⟩ := by
  rw [issue,site]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,pos,show (1:Nat) ≠ 31 by decide,show (8:Nat) ≠ 31 by decide,↓reduceIte]
  have k (v) : set s.reg 0 v 0 = v := rfl
  have v : ((pc slide 153/4096+50615)*4096).toUInt64 + (2480 : Nat).toUInt64 =
      (slide+differenceEntry).toUInt64 := by
    rw [← pages slide aligned]
    exact (UInt64.ofNat_add _ _).symm
  have same (a b) : set (set s.reg 0 a) 0 b = set s.reg 0 b := by
    funext i
    by_cases h : i = 0 <;> simp [GuardSave.set,h]
  rw [k,v,same]
  simp only [args,pc,strictEntry,productEntry,Nat.add_assoc,Nat.reduceMul,Nat.reduceAdd]

open GuardPowerLeaves (Preserved restored multiply afterSave outside)
open GuardLeafFrame (save reload)
open GuardLeafLink (productLast)

/-- Only the first operand may be below SP. The two loads follow
the 16-byte spill, which must miss both inputs. -/
theorem product (s : Stack) (sp slide : Nat) (r : Bank) (x y : Fp)
    (room : 16 ≤ sp) (a : (r 0).toNat+40 ≤ sp-16 ∨ sp ≤ (r 0).toNat)
    (b : sp ≤ (r 1).toNat) (d : sp ≤ (r 8).toNat)
    (left : read s (r 0).toNat = some x) (right : read s (r 1).toNat = some y) :
    let out := write (save s sp r) (r 8).toNat (GuardProduct.run x y)
    ∃ last, multiply s sp slide r = some ⟨sp,(r 30).toNat,last,out⟩ ∧ Preserved r last := by
  let m := write (save s sp r) (r 8).toNat (GuardProduct.run x y)
  have intact : ∀ i, sp-16 ≤ i → i < sp → m i = save s sp r i :=
    fun i _ hi => outside _ _ _ _ (.inl (Nat.lt_of_lt_of_le hi d))
  have lhs : read (save s sp r) (r 0).toNat = some x := by
    rw [GuardPre.read,GuardLeafFrame.outside _ _ _ _ _ room a]
    exact left
  have done := GuardLeafLink.product_resumed s m sp slide r x y room intact
  refine ⟨reload (productLast r x y) r,?_,restored (GuardLeafLink.product_preserved r x y)⟩
  simp only [multiply,GuardLeafFrame.entered,bind,Option.bind_some,afterSave s sp r _ room b,
    lhs,right,GuardLeafLink.product_result]
  exact done.1

theorem multiplied (slide : Nat) (s : CPU) (x : Fp)
    (pos : s.pc = slide+strictEntry+4*153) (low : 736 ≤ s.sp) (room : s.sp+816 < 2^64)
    (valid : slide+productEntry+520 < 2^64) (pages : slide%4096 = 0)
    (safe : slide+differenceEntry+40 ≤ 2^64)
    (sep : slide+differenceEntry+40 ≤ s.sp-736 ∨ s.sp+816 ≤ slide+differenceEntry)
    (img : Mapped slide s.mem) (a : read s.mem (s.sp+168) = some x) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = slide+strictEntry+4*158 ∧
      Kept s.reg t.reg ∧ read t.mem (s.sp+464) = some (GuardProduct.run GuardConstants.difference x) ∧
      (∀ i, i < s.sp-16 ∨ (s.sp ≤ i ∧ i < s.sp+464) ∨ s.sp+504 ≤ i → t.mem i = s.mem i) := by
  have lhs : (args s slide 0).toNat = slide+differenceEntry := repr (by omega)
  have rhs : (args s slide 1).toNat = s.sp+168 := repr (by omega)
  have d : (args s slide 8).toNat = s.sp+464 := repr (by omega)
  have ret : (args s slide 30).toNat = pc slide 158 := by
    unfold productEntry at valid
    exact repr (by unfold pc strictEntry;omega)
  obtain ⟨r,call,k⟩ := product s.mem s.sp (DeployPower.targets slide).mulSlide (args s slide)
    GuardConstants.difference x (by omega) (by rw [lhs];omega) (by rw [rhs];omega)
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
    change write (save s.mem s.sp (args s slide)) (s.sp+464)
      (GuardProduct.run GuardConstants.difference x) i = _
    rw [outside _ _ _ _ (by omega),GuardLeafFrame.outside_byte _ _ _ _ (by omega) (by omega)]

#print axioms literal
#print axioms Mapped.read
#print axioms site
#print axioms pages
#print axioms issued
#print axioms product
#print axioms multiplied
end Fastpq.Security.DeployRootInput
