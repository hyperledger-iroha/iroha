import FastpqDeployRootPair
import FastpqDeployRootInput
import FastpqDeployValidatorFrames

/-! Strict words 153–186 start with two field values at SP+168 and
SP+208. Each product passes its output directly to the next root call. -/
namespace Fastpq.Security.DeployRootSegment
open StrictField (Fp)
open WideStack (Stack put)
open GuardSave (CPU Bank set)
open GuardPre (read write)
open DeployWords (strictEntry differenceEntry negativeEntry correctionEntry)
open DeployRootPair (observe pair)
set_option maxRecDepth 16384
set_option maxHeartbeats 180000

structure Layout (sp slide : Nat) : Prop extends DeployValidatorFrames.Layout sp slide where
  safe : slide+correctionEntry+40 ≤ 2^64
  apart : slide+correctionEntry+40 ≤ sp-736 ∨ sp+1216 ≤ slide+negativeEntry

structure Image (slide : Nat) (m : Stack) : Prop extends DeployRootState.Image slide m where
  difference : DeployRootInput.Mapped slide m

structure Start (sp slide : Nat) (s : CPU) (x y : Fp) : Prop extends DeployRootState.Valid sp slide s where
  pos : s.pc = slide+strictEntry+4*153
  literal : DeployRootInput.Mapped slide s.mem
  left : read s.mem (sp+168) = some x
  right : read s.mem (sp+208) = some y

def install (s : Stack) (slide : Nat) :=
  put (put (put s (slide+negativeEntry) DeployWords.negative)
    (slide+differenceEntry) DeployWords.difference) (slide+correctionEntry) DeployWords.correction

theorem installed (s : Stack) (slide : Nat) : Image slide (install s slide) := by
  have c : DeployWords.correction.length = 40 := rfl
  have d : DeployWords.difference.length = 40 := rfl
  have a : negativeEntry+32 ≤ differenceEntry := by decide
  have b : differenceEntry+40 ≤ correctionEntry := by decide
  refine ⟨⟨AffineFrame.read _ _ _ _ c,?_⟩,?_⟩
  · unfold install
    rw [AffineFrame.apart _ _ _ _ _ (.inl (by omega)),AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
    exact AffineFrame.read _ _ _ _ rfl
  · unfold DeployRootInput.Mapped install
    rw [AffineFrame.apart _ _ _ _ _ (.inl (by omega))]
    exact AffineFrame.read _ _ _ _ d

def place (s : Stack) (r : Bank) (sp slide : Nat) (x y : Fp) : CPU :=
  ⟨sp,slide+strictEntry+4*153,set (set r 29 (sp+800).toUInt64) 20 (sp+288).toUInt64,
    write (write s (sp+168) x) (sp+208) y⟩

def run (slide : Nat) (s : CPU) :=
  (DeployRootInput.run slide s).bind (DeployRootPair.run slide)

def probe (slide : Nat) (s : CPU) := (run slide s).bind (observe slide)

variable {sp slide : Nat}

theorem Layout.bounds (l : Layout sp slide) :
    slide+differenceEntry+40 ≤ 2^64 ∧
    (slide+differenceEntry+40 ≤ sp-736 ∨ sp+816 ≤ slide+differenceEntry) ∧
    DeployRootState.Layout sp slide := by
  have a : negativeEntry+32 ≤ differenceEntry := by decide
  have b : differenceEntry+40 ≤ correctionEntry := by decide
  have := l.apart
  have := l.safe
  exact ⟨by omega,by omega,⟨⟨l.low,l.strict.room,l.pages,l.safe,by omega⟩,by omega⟩⟩

theorem Image.preserved {m n} (img : Image slide m) (l : Layout sp slide)
    (eq : ∀ i, DeployRootState.Far sp i → n i = m i) : Image slide n := by
  refine ⟨img.toImage.preserved l.bounds.2.2 eq,Eq.trans ?_ img.difference⟩
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  have := l.bounds.2.1
  exact eq _ (by unfold DeployRootState.Far;omega)

theorem placed {m} (l : Layout sp slide) (img : Image slide m) (r : Bank) (x y : Fp) :
    Start sp slide (place m r sp slide x y) x y := by
  have lit : Image slide (place m r sp slide x y).mem := by
    apply img.preserved l
    intro i hi
    unfold DeployRootState.Far at hi
    exact (GuardPowerLeaves.outside (write m (sp+168) x) (sp+208) y i (by omega)).trans
      (GuardPowerLeaves.outside m (sp+168) x i (by omega))
  exact ⟨⟨rfl,rfl,rfl,lit.toImage⟩,rfl,lit.difference,
    (GuardPre.other _ (sp+168) (sp+208) y (.inl (by omega))).trans (GuardPre.stored ..),
    GuardPre.stored ..⟩

def left (x : Fp) := GuardProduct.run GuardConstants.difference x

theorem first {s x y} (l : Layout sp slide) (a : Start sp slide s x y) :
    ∃ t, DeployRootInput.run slide s = some t ∧ DeployRootState.Entry sp slide t (left x) y ∧
      DeployRootPair.Preserved sp s t := by
  obtain ⟨safe,apart,layout⟩ := l.bounds
  obtain ⟨t,h,stk,p,k,val,eq⟩ := DeployRootInput.multiplied slide s x a.pos
    (by rw [a.stk];exact l.low) (by rw [a.stk];exact l.strict.room) l.strict.code.1 l.pages safe
    (by rw [a.stk];exact apart) a.literal (by rw [a.stk];exact a.left)
  rw [a.stk] at eq val
  refine ⟨t,h,⟨a.toValid.next layout stk (k 29 (by decide) (by decide)) (k 20 (by decide) (by decide))
    (fun i hi => eq i (by unfold DeployRootState.Far at hi;omega)),p,val,?_⟩,
    ⟨stk,fun i lo hi _ => k i lo (by omega),fun i hi => eq i (by unfold DeployRootPair.Protected at hi;omega)⟩⟩
  exact (DeployRootState.read_eq _ (fun i lo hi => eq i (by omega))).trans a.right

theorem executed {s x y} (l : Layout sp slide) (a : Start sp slide s x y) :
    ∃ t, run slide s = some t ∧ observe slide t = some (pair (left x) y) ∧
      read t.mem (sp+464) = some (left x) ∧ DeployRootPair.Preserved sp s t := by
  obtain ⟨t,h,v,eq⟩ := first l a
  rw [run,h,Option.bind_some]
  obtain ⟨u,b,c,d⟩ := DeployRootPair.executed l.bounds.2.2 v
  exact ⟨u,b,c,(DeployRootState.read_eq _ d.input).trans v.left,eq.trans d.toPreserved⟩

theorem result {s x y} (l : Layout sp slide) (a : Start sp slide s x y) :
    probe slide s = some (pair (left x) y) := by
  obtain ⟨t,h,v,_,_⟩ := executed l a
  rw [probe,h,Option.bind_some,v]

#print axioms installed
#print axioms placed
#print axioms first
#print axioms executed
#print axioms result
end Fastpq.Security.DeployRootSegment
