import FastpqDeployPackSites
import FastpqDeployCalls

/-! The alternate root at words 97–101. The multiplication consumes the
literal addressed by ADRP and ADD, including when it lies below the stack. -/
namespace Fastpq.Security.DeployRootCorrect
open StrictField (Fp)
open GuardSave (Bank CPU set)
open WideStack (Stack get)
open DeployWords (rootEntry productEntry correctionEntry)
open DeployPackSites (decode step)
open GuardPowerBytes (repr)
open GuardPowerSteps (Kept)
open GuardPre (read write)
set_option maxRecDepth 16384
set_option maxHeartbeats 210000

structure Layout (sp slide : Nat) : Prop where
  low : 512 ≤ sp
  room : sp+224 < 2^64
  aligned : slide%4096 = 0
  safe : slide+correctionEntry+40 ≤ 2^64
  sep : slide+correctionEntry+40 ≤ sp-512 ∨ sp+224 ≤ slide+correctionEntry

theorem Layout.code {sp slide} (h : Layout sp slide) : slide+productEntry+520 < 2^64 := by
  have v := h.safe
  unfold correctionEntry at v
  unfold productEntry
  omega

def Mapped (slide : Nat) (m : Stack) : Prop :=
  get m (slide+correctionEntry) 40 = DeployWords.correction

theorem literal : DeployWords.correction = GuardPre.bytes GuardConstants.correction := rfl

theorem Mapped.read {slide m} (h : Mapped slide m) :
    read m (slide+correctionEntry) = some GuardConstants.correction := by
  rw [GuardPre.read,h,literal,GuardPre.roundtrip]

theorem Mapped.preserved {slide sp s t} (h : Mapped slide s) (l : Layout sp slide)
    (eq : ∀ i, i < sp-512 ∨ sp+224 ≤ i → t i = s i) : Mapped slide t := by
  refine Eq.trans ?_ h
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  have := l.sep
  exact eq _ (by omega)

def code := ((DeployWords.root.drop 97).take 5).mapM decode

theorem site : code = some [.adrp 1 50614,.add 1 1 2560,.add 8 19 8,
    .call (.add 0 0),.call (.bl 146808)] := rfl

def pc (slide i : Nat) := slide+rootEntry+4*i

theorem pages (slide : Nat) (aligned : slide%4096 = 0) :
    (pc slide 97/4096+50614)*4096+2560 = slide+correctionEntry := by
  unfold pc rootEntry correctionEntry
  omega

def args (s : CPU) (slide : Nat) :=
  set (set (set (set s.reg 1 (slide+correctionEntry).toUInt64) 8
    (s.reg 19+8)) 0 s.sp.toUInt64) 30 (pc slide 102).toUInt64

def issue (s : CPU) := code.map fun ops => ops.foldl step s
def run (slide : Nat) (s : CPU) := (issue s).bind (DeployCalls.product slide)

theorem issued (s : CPU) (slide : Nat) (pos : s.pc = pc slide 97) (aligned : slide%4096 = 0) :
    issue s = some ⟨s.sp,slide+productEntry,args s slide,s.mem⟩ := by
  rw [issue,site]
  simp only [Option.map_some,List.foldl_cons,List.foldl_nil,step,GuardPowerCaller.step,
    GuardSave.step,pos,show (0:Nat) ≠ 31 by decide,↓reduceIte]
  have k (v) : set s.reg 1 v 1 = v := rfl
  have v : ((pc slide 97/4096+50614)*4096).toUInt64 + (2560 : Nat).toUInt64 =
      (slide+correctionEntry).toUInt64 := by
    rw [← pages slide aligned]
    exact (UInt64.ofNat_add _ _).symm
  have same (a b) : set (set s.reg 1 a) 1 b = set s.reg 1 b := by
    funext i
    by_cases h : i = 1 <;> simp [GuardSave.set,h]
  rw [k,v,same]
  simp only [args,pc,rootEntry,productEntry,Nat.add_assoc,Nat.reduceMul,Nat.reduceAdd]
  rfl

open GuardPowerLeaves (Preserved restored multiply afterSave outside)
open GuardLeafFrame (save reload)
open GuardLeafLink (productLast)

/-- The saved registers occupy only the 16 bytes immediately below SP. -/
theorem product (s : Stack) (sp slide : Nat) (r : Bank) (x y : Fp)
    (room : 16 ≤ sp) (a : sp ≤ (r 0).toNat)
    (b : (r 1).toNat+40 ≤ sp-16 ∨ sp ≤ (r 1).toNat) (d : sp ≤ (r 8).toNat)
    (left : read s (r 0).toNat = some x) (right : read s (r 1).toNat = some y) :
    let out := write (save s sp r) (r 8).toNat (GuardProduct.run x y)
    ∃ last, multiply s sp slide r = some ⟨sp,(r 30).toNat,last,out⟩ ∧ Preserved r last := by
  let m := write (save s sp r) (r 8).toNat (GuardProduct.run x y)
  have intact : ∀ i, sp-16 ≤ i → i < sp → m i = save s sp r i :=
    fun i _ hi => outside _ _ _ _ (.inl (Nat.lt_of_lt_of_le hi d))
  have rhs : read (save s sp r) (r 1).toNat = some y := by
    rw [GuardPre.read,GuardLeafFrame.outside _ _ _ _ _ room b]
    exact right
  have done := GuardLeafLink.product_resumed s m sp slide r x y room intact
  refine ⟨reload (productLast r x y) r,?_,restored (GuardLeafLink.product_preserved r x y)⟩
  simp only [multiply,GuardLeafFrame.entered,bind,Option.bind_some,afterSave s sp r _ room a,
    rhs,left,GuardLeafLink.product_result]
  exact done.1

theorem stored (slide : Nat) (s : CPU) (x y : Fp) (pos : s.pc = pc slide 97)
    (l : Layout s.sp slide) (img : read s.mem (slide+correctionEntry) = some y)
    (lo : s.sp+224 ≤ (s.reg 19).toNat) (hi : (s.reg 19).toNat+48 ≤ 2^64)
    (value : read s.mem s.sp = some x) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = pc slide 102 ∧ Kept s.reg t.reg ∧
      t.mem = write (save s.mem s.sp (args s slide)) ((s.reg 19).toNat+8)
        (GuardProduct.run x y) := by
  have v := l.code
  have safe := l.safe
  have sep := l.sep
  have low := l.low
  have room := l.room
  have a : (args s slide 0).toNat = s.sp := repr (by omega)
  have b : (args s slide 1).toNat = slide+correctionEntry := repr (by omega)
  have d : (args s slide 8).toNat = (s.reg 19).toNat+8 := by
    change (s.reg 19+8).toNat = _
    rw [UInt64.toNat_add,show (8 : UInt64).toNat = 8 from rfl,Nat.mod_eq_of_lt (by omega)]
  have ret : (args s slide 30).toNat = pc slide 102 := by
    unfold productEntry at v
    exact repr (by unfold pc rootEntry;omega)
  obtain ⟨r,call,k⟩ := product s.mem s.sp (DeployPower.targets slide).mulSlide (args s slide)
    x y (by omega) (by rw [a];exact Nat.le_refl _) (by rw [b];omega) (by rw [d];omega)
    (by rw [a];exact value) (by rw [b];exact img)
  rw [d,ret] at call
  rw [run,issued s slide pos l.aligned,Option.bind_some]
  have ok : DeployCalls.product slide ⟨s.sp,slide+productEntry,args s slide,s.mem⟩ = _ :=
    show _ = multiply s.mem s.sp (DeployPower.targets slide).mulSlide (args s slide) by
      simp only [DeployCalls.product,↓reduceIte]
  rw [ok]
  refine ⟨_,call,rfl,rfl,?_,rfl⟩
  intro i h n
  change r i = _
  rw [k i h]
  simp only [args,GuardSave.set,n,show i ≠ 0 by omega,show i ≠ 1 by omega,show i ≠ 8 by omega,↓reduceIte]

theorem corrected (slide : Nat) (s : CPU) (x : Fp) (pos : s.pc = pc slide 97)
    (l : Layout s.sp slide) (img : Mapped slide s.mem)
    (lo : s.sp+224 ≤ (s.reg 19).toNat) (hi : (s.reg 19).toNat+48 ≤ 2^64)
    (value : read s.mem s.sp = some x) :
    ∃ t, run slide s = some t ∧ t.sp = s.sp ∧ t.pc = pc slide 102 ∧ Kept s.reg t.reg ∧
      t.mem = write (save s.mem s.sp (args s slide)) ((s.reg 19).toNat+8)
        (GuardProduct.run x GuardConstants.correction) := by
  exact stored slide s x _ pos l img.read lo hi value

#print axioms stored
#print axioms literal
#print axioms site
#print axioms issued
#print axioms product
#print axioms corrected
end Fastpq.Security.DeployRootCorrect
