import FastpqDeployRootRun

/-! Invariants shared by the two root sites. The first call must leave
the second operand, the two literals and both frame pointers intact. -/
namespace Fastpq.Security.DeployRootState
open StrictField (Fp)
open WideStack (Stack get)
open GuardSave (CPU Bank)
open GuardPre (read write)
open DeployWords (negativeEntry strictEntry correctionEntry)
open DeployRootSites (Site input)
open DeployRootReturn (output)
set_option maxRecDepth 16384
set_option maxHeartbeats 175000

structure Layout (sp slide : Nat) : Prop extends DeployRootRun.Layout sp slide where
  negative : slide+negativeEntry+32 ≤ sp-736 ∨ sp+816 ≤ slide+negativeEntry

structure Image (slide : Nat) (s : Stack) : Prop where
  correction : DeployRootCorrect.Mapped slide s
  negative : get s (slide+negativeEntry) 32 = DeployWords.negative

structure Valid (sp slide : Nat) (s : CPU) : Prop where
  stk : s.sp = sp
  fp : s.reg 29 = (sp+800).toUInt64
  base : s.reg 20 = (sp+288).toUInt64
  img : Image slide s.mem

structure Entry (sp slide : Nat) (s : CPU) (x y : Fp) : Prop extends Valid sp slide s where
  pos : s.pc = DeployRootSites.pc .first slide
  left : read s.mem (sp+464) = some x
  right : read s.mem (sp+208) = some y

def Far (sp i : Nat) := i < sp-736 ∨ sp+816 ≤ i

variable {sp slide : Nat} {m n : Stack} {s t : CPU} {x y : Fp}

theorem Layout.safeNegative (l : Layout sp slide) : slide+negativeEntry+32 ≤ 2^64 := by
  have a := l.safe
  unfold correctionEntry at a
  unfold negativeEntry
  omega

theorem Image.preserved (img : Image slide m) (l : Layout sp slide)
    (eq : ∀ i, Far sp i → n i = m i) : Image slide n := by
  constructor
  · refine Eq.trans ?_ img.correction
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    have := l.sep
    exact eq _ (by unfold Far;omega)
  · refine Eq.trans ?_ img.negative
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    have := l.negative
    exact eq _ (by unfold Far;omega)

theorem Valid.next (v : Valid sp slide s) (l : Layout sp slide)
    (stk : t.sp = s.sp) (fp : t.reg 29 = s.reg 29) (base : t.reg 20 = s.reg 20)
    (eq : ∀ i, Far sp i → t.mem i = s.mem i) : Valid sp slide t :=
  ⟨stk.trans v.stk,fp.trans v.fp,base.trans v.base,v.img.preserved l eq⟩

theorem read_eq (p : Nat) (eq : ∀ i, p ≤ i → i < p+40 → n i = m i) :
    read n p = read m p := by
  have same : get n p 40 = get m p 40 := by
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    exact eq _ (by omega) (by omega)
  rw [GuardPre.read,same]
  rfl

def place (m : Stack) (r : Bank) (sp slide : Nat) (x y : Fp) : CPU :=
  ⟨sp,DeployRootSites.pc .first slide,
    GuardSave.set (GuardSave.set r 29 (sp+800).toUInt64) 20 (sp+288).toUInt64,
    write (write m (sp+464) x) (sp+208) y⟩

theorem placed (l : Layout sp slide) (img : Image slide m) (r : Bank) (x y : Fp) :
    Entry sp slide (place m r sp slide x y) x y := by
  refine ⟨⟨rfl,rfl,rfl,img.preserved l ?_⟩,rfl,?_,GuardPre.stored ..⟩
  · intro i hi
    unfold Far at hi
    exact (GuardPowerLeaves.outside (write m (sp+464) x) (sp+208) y i (by omega)).trans
      (GuardPowerLeaves.outside m (sp+464) x i (by omega))
  · exact (GuardPre.other _ (sp+464) (sp+208) y (by omega)).trans (GuardPre.stored ..)

theorem output_outside (m : Stack) (p i : Nat) (v : Option Fp) (h : i < p ∨ p+48 ≤ i) :
    output m p v i = m i := by
  rw [DeployRootReturn.output.eq_def,WideStack.outside _ _ _ _ (by unfold DeployRootReturn.tag;rw [CompactFields.width];omega)]
  cases v with
  | none => rfl
  | some y => exact GuardPowerLeaves.outside m _ y i (by omega)

structure After (sp slide : Nat) (k : Site) (s t : CPU) (v : Option Fp) : Prop extends Valid sp slide t where
  pos : t.pc = DeployRootRun.next k slide v.isSome
  reg : ∀ i, 19 ≤ i → i ≤ 29 → t.reg i = s.reg i
  unchanged : ∀ i, i < sp-736 ∨ (sp ≤ i ∧ i < sp+336) ∨ sp+384 ≤ i → t.mem i = s.mem i
  value : ∀ z, v = some z → read t.mem (sp+344) = some z

theorem after (l : Layout sp slide) (v : Valid sp slide s) (k : Site) (x : Fp)
    (pos : s.pc = DeployRootSites.pc k slide) (arg : read s.mem (sp+input k) = some x) :
    ∃ t, DeployRootRun.branch k slide s = some t ∧ After sp slide k s t (GuardField.probe x) := by
  obtain ⟨u,halt,stk,p,regs,mem⟩ := DeployRootRun.resumed k s x l.toLayout pos v.stk v.fp
    v.img.correction arg
  have same (i : Nat) (h : i < sp-736 ∨ (sp ≤ i ∧ i < sp+336) ∨ sp+384 ≤ i) :
      u.mem i = s.mem i :=
    (mem i (by omega)).trans (output_outside _ _ i _ (by omega))
  refine ⟨u,halt,v.next l (stk.trans v.stk.symm) (regs 29 (by decide) (by decide))
    (regs 20 (by decide) (by decide)) (fun i hi => same i (by unfold Far at hi;omega)),
    p,regs,same,?_⟩
  intro z hz
  rw [hz] at mem
  exact (read_eq (sp+344) (fun i a _ => mem i (.inr (by omega)))).trans
    (DeployRootReturn.payload s.mem (sp+336) z)

#print axioms placed
#print axioms Image.preserved
#print axioms after
end Fastpq.Security.DeployRootState
