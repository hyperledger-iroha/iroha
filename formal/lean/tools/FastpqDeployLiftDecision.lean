import FastpqDeployLiftFrame

/-! Relate the observed roots to the source decision, including no-root
and pre-root exits. Keep the diagnostic PC and the all-ones success
return distinct from an interpreter stop. -/
namespace Fastpq.Security.DeployLiftDecision
open GuardSave (CPU Bank)
open WideStack (Stack)
open StrictField (Fp)
open NoritoProof (Bytes)
open DeployRootPair (Roots pair product)
open DeployValidatorFrames (Layout Cut frame bank)
open DeployValidatorReturn (Success)
open DeployOpeningReject (Diagnostic)
open DeployWords (validateEntry)
open DeployValidatorRoots (delta sum lift)
open DeployRootSegment (left)
open DeployStrictClose (test)
open DeployStrictPrepare (operand Before)
set_option maxRecDepth 16384
set_option maxHeartbeats 245000

def e (x : Fp) := GuardCarry.sub GuardConstants.unit x
def u (x : Fp) := left (delta x)
def factors (x : Fp) (z : Fp × Fp) := lift (u x) (e x) z
def picked (x y : Fp) (z : Fp × Fp) : Fp := DeployValidatorFactors.combine (lift x y z)

def eval (x : Fp) (z : Roots) := (z.map (picked (u x) (e x))).any DeployStrictOperand.test

theorem picked_eq (x y i : Fp) (b : Option Fp) :
    ((b.map fun j => (i,j)).map (picked x y)) = DeployStrictOperand.select x y (some i) b := by
  cases b with
  | none => rfl
  | some j => exact congrArg some (DeployValidatorFactors.recombine
      (GuardPowerMember.liftX x y j) (GuardCarry.double i) y)

theorem pairTest (x y : Fp) (a b : Option Fp) :
    ((a.bind fun i => b.map fun j => (i,j)).map (picked x y)).any DeployStrictOperand.test =
      GuardField.continueAt x y a (fun _ => b) := by
  cases a with
  | none => rfl
  | some i =>
    exact (congrArg (fun z : Option Fp => z.any DeployStrictOperand.test)
      (picked_eq x y i b)).trans (DeployStrictOperand.selected x y i b)

theorem both (x : Fp) :
    eval x (pair (u x) (sum x)) =
      GuardField.continueAt (u x) (e x) (GuardField.probe (u x))
        (fun _ => GuardField.probe (product (sum x))) :=
  pairTest _ _ _ _

theorem routes (a b c : Bool) (x : Fp) (r : Roots) :
    eval x (if (if a then !b && !c else false) then r else none) =
    (a && (if b then false else if c then false else eval x r)) := by
  cases a <;> cases b <;> cases c <;> rfl

theorem decideKey (k : Bytes) (w : k.length = 32) :
    eval (GuardRead.run k w) (DeployOpeningTrace.expected k (GuardRead.run k w)) =
      GuardDecision.strict k := by
  have core (v : Fp) :
      eval v (DeployOpeningTrace.expected k v) = (GuardCanonical.run k && GuardField.member v) := by
    have h := routes (GuardCanonical.run k) (GuardCompare.run (delta v) GuardConstants.zero)
      (GuardCompare.run v GuardConstants.zero) v (pair (u v) (sum v))
    rw [both] at h
    exact h
  simp only [core,GuardDecision.strict,w,↓reduceDIte]

def leave (slide : Nat) (t : CPU) :=
  if t.pc = slide+validateEntry+4*9 then some t
  else (DeployValidate.suffix slide t).bind (DeployValidate.leave slide)

def returnTo (slide : Nat) (s : CPU) :=
  ((DeployValidatorReturn.strict slide s).bind (DeployOpeningReject.dispatch slide)).bind (leave slide)

def finish (slide : Nat) (s : CPU) :=
  (DeployStrictPrepare.run slide s).bind (returnTo slide)

inductive Result (m : Stack) (sp slide : Nat) (r : Bank) (v : CPU) : Bool → Prop where
  | passed : Success m sp r v → Result m sp slide r v true
  | refused : Diagnostic m sp slide r v → Result m sp slide r v false

variable {sp slide : Nat} {m : Stack} {r : Bank} {s t : CPU}

theorem returned (l : Layout sp slide) (lit : DeployPackSites.Mapped slide m)
    {x : Fp} (c : Cut (frame m sp slide r) s sp slide x) :
    ∃ v, returnTo slide s = some v ∧ Result m sp slide r v (test x) := by
  obtain ⟨a,h,d,p,intact⟩ := DeployValidatorReturn.resumed m sp slide r x s l lit c
  rw [returnTo,h,Option.bind_some,DeployOpeningReject.dispatch,DeployStrictExit.selected p]
  cases b : test x with
  | true =>
    have bit : (a.reg 0).toNat%2 = 1 := by rw [d.bit,b];rfl
    obtain ⟨v,g,out⟩ := DeployValidatorReturn.success m sp slide r x s l lit c b
    rw [DeployValidatorReturn.finish,h,Option.bind_some,DeployValidate.finish,DeployValidate.route,
      DeployStrictExit.selected p,DeployValidate.accepted a bit,Option.bind_some] at g
    have ne : a.pc+4 ≠ slide+validateEntry+4*9 := by rw [p];unfold DeployValidate.resume;omega
    refine ⟨v,?_,.passed out⟩
    rw [DeployValidate.accepted a bit,Option.bind_some,leave]
    simp only [ne,↓reduceIte]
    exact g
  | false =>
    have tag : a.reg 0 = 0 := by rw [d.bit,b];rfl
    have bit : (a.reg 0).toNat%2 = 0 := by rw [tag];rfl
    rw [DeployValidate.diagnostic slide a p bit,Option.bind_some,leave,DeployStrictExit.selected rfl]
    rw [d.sp_eq] at intact
    refine ⟨_,rfl,.refused ⟨d.sp_eq,rfl,tag,d.restored,intact,?_⟩⟩
    intro i hi
    exact (d.outside i (by omega) (by omega) (by omega) (by omega)).trans
      ((c.kept i (by omega)).trans (DeployValidatorFrames.untouched m sp slide r i (by omega)))

theorem finished (l : Layout sp slide) (lit : DeployPackSites.Mapped slide m)
    {x : Fp} {z : Fp × Fp} (eq : DeployRootPair.Outer sp (frame m sp slide r) s)
    (h : Before s t sp slide (factors x z).1 (factors x z).2) :
    ∃ v, finish slide t = some v ∧ Result m sp slide r v (eval x (some z)) := by
  obtain ⟨b,g,c⟩ := DeployStrictPrepare.executed _ _ _ _ _ _ l (DeployValidatorRoots.retained eq h)
  rw [finish,g,Option.bind_some]
  rw [eval,Option.map_some,Option.any_some]
  exact returned l lit c

#print axioms both
#print axioms decideKey
#print axioms returned
#print axioms finished
end Fastpq.Security.DeployLiftDecision
