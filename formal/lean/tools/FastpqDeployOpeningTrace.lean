import FastpqDeployOpening

/-! A single validator-entry execution for every 32-byte input. Follow
the strict epilogue on all early refusals, including either failed root.
The positive result is the observed pair at 187, before point recovery. -/
namespace Fastpq.Security.DeployOpeningTrace
open StrictField (Fp)
open GuardSave (CPU Bank)
open WideStack (Stack)
open NoritoProof (Bytes)
open DeployWords (strictEntry)
open DeployValidatorFrames (frame enter)
open DeployRootPair (Outer Preserved observe pair Roots)
open DeployOpeningImage (Layout Loaded)
open DeployOpeningReject (Stop Diagnostic)
open DeployValidatorRoots (delta sum)
open DeployOpeningCarry (Live)
set_option maxRecDepth 16384
set_option maxHeartbeats 255000

def resume (slide : Nat) (t : CPU) :=
  if t.pc = slide+strictEntry+4*187 then some t else DeployOpeningReject.run slide t

def route (roots : Nat → CPU → Option CPU) (slide : Nat) (s : CPU) :=
  ((DeployOpening.run slide s).bind (DeployOpening.advance slide 153 roots)).bind (resume slide)

def through (roots : Nat → CPU → Option CPU) (m : Stack) (sp slide : Nat) (r : Bank) :=
  (enter m sp slide r).bind (route roots slide)

def run := through DeployRootSegment.run

def expected (key : Bytes) (x : Fp) : Roots :=
  if DeployOpening.accepted key x then pair (DeployRootSegment.left (delta x)) (sum x)
  else none

structure Recovered (sp slide : Nat) (x : Fp) (z : Fp × Fp) (u : CPU) : Prop where
  stk : u.sp = sp
  pc : u.pc = slide+strictEntry+4*187
  roots : observe slide u = some (some z)
  offset : GuardPre.read u.mem (sp+248) = some (GuardCarry.sub GuardConstants.unit x)
  registers : Live x u
  fp : u.reg 29 = (sp+800).toUInt64
  base : u.reg 20 = (sp+288).toUInt64
  bias : u.reg 21 = GuardCarry.base.toUInt64
  product : GuardPre.read u.mem (sp+464) = some (DeployRootSegment.left (delta x))

def Output (m : Stack) (sp slide : Nat) (r : Bank) (x : Fp) (u : CPU) : Roots → Prop
  | none => Diagnostic m sp slide r u ∧ DeployValidate.suffix slide u = none
  | some z => Recovered sp slide x z u ∧ Outer sp (frame m sp slide r) u

variable {m : Stack} {sp slide : Nat} {r : Bank} {key : Bytes} {s u : CPU} {x : Fp}

theorem retained (l : Live x s) (p : Preserved sp s u) : Live x u := by
  simp only [Live] at l ⊢
  rw [p.reg 19 (by decide) (by decide) (by decide),p.reg 23 (by decide) (by decide) (by decide),
    p.reg 24 (by decide) (by decide) (by decide),p.reg 27 (by decide) (by decide) (by decide),
    p.reg 22 (by decide) (by decide) (by decide),p.reg 28 (by decide) (by decide) (by decide),
    p.reg 25 (by decide) (by decide) (by decide)]
  exact l

theorem refused (l : Layout sp slide) (stk : s.sp = sp) (eq : Outer sp (frame m sp slide r) s)
    (stop : Stop slide s) (x : Fp) :
    ∃ v, resume slide s = some v ∧ Output m sp slide r x v none := by
  obtain ⟨v,h,d,_⟩ := DeployOpeningReject.rejected l.toLayout stk eq stop
  have ne : s.pc ≠ slide+strictEntry+4*187 := by unfold Stop at stop;omega
  exact ⟨v,by simp only [resume,ne,↓reduceIte,h],d,d.noSuccess⟩

theorem stopped (h : observe slide u = some none) : Stop slide u := by
  unfold observe at h
  split at h
  · rename_i hit;exact .inl hit
  split at h
  · cases a : DeployRootSpill.recover u with
    | none => rw [a] at h;cases h
    | some v =>
      rw [a,Option.bind_some] at h
      cases b : GuardPre.read u.mem (u.sp+344) <;> rw [b] at h <;> cases h
  · cases h

theorem completed {z : Roots} (l : Layout sp slide)
    (ready : DeployOpening.Ready sp slide s x) (eq : Outer sp (frame m sp slide r) s)
    (prod : GuardPre.read u.mem (sp+464) = some (DeployRootSegment.left (delta x)))
    (p : Preserved sp s u) (obs : observe slide u = some z) :
    ∃ v, resume slide u = some v ∧ Output m sp slide r x v z := by
  have stack := p.stack.trans ready.1.stk
  have same := eq.trans p.outer
  cases z with
  | none => exact refused l stack same (stopped obs) x
  | some z =>
    have pc := DeployValidatorRoots.reached obs
    have value : GuardPre.read u.mem (sp+248) = GuardPre.read s.mem (sp+248) :=
      DeployRootState.read_eq _ fun i _ _ => p.bytes i (by unfold DeployRootPair.Protected;omega)
    exact ⟨u,by rw [resume,DeployStrictExit.selected pc],
      ⟨stack,pc,obs,value.trans ready.2.1,retained ready.2.2.1 p,
        (p.reg 29 (by decide) (by decide) (by decide)).trans ready.1.fp,
        (p.reg 20 (by decide) (by decide) (by decide)).trans ready.1.base,
        (p.reg 21 (by decide) (by decide) (by decide)).trans ready.2.2.2,prod⟩,same⟩

theorem paths (l : Layout sp slide) (stk : s.sp = sp) (eq : Outer sp (frame m sp slide r) s)
    {b : Bool} (h : DeployOpening.Exit sp slide s x b) :
    ∃ v, (DeployOpening.advance slide 153 DeployRootSegment.run s).bind (resume slide) = some v ∧
      Output m sp slide r x v
        (if b then pair (DeployRootSegment.left (delta x)) (sum x) else none) := by
  cases h with
  | reject stop =>
    have ne : s.pc ≠ slide+strictEntry+4*153 := by unfold Stop at stop;omega
    rw [DeployOpening.advance]
    simp only [ne,↓reduceIte,Option.bind_some,Bool.false_eq_true]
    exact refused l stk eq stop x
  | next ready =>
    obtain ⟨u,h,obs,prod,p⟩ := DeployRootSegment.executed l.toSegment ready.1
    rw [DeployOpening.advance,DeployStrictExit.selected ready.1.pos,h,Option.bind_some]
    exact completed l ready eq prod p obs

theorem executed (l : Layout sp slide) (w : key.length = 32) (h : Loaded key m sp slide r) :
    ∃ u, run m sp slide r = some u ∧
      Output m sp slide r (GuardRead.run key w) u (expected key (GuardRead.run key w)) := by
  have input := h.entered l (DeployValidatorFrames.entered m sp slide r)
  obtain ⟨s,h,stk,eq,exit⟩ := DeployOpening.executed (s := frame m sp slide r) l w input rfl rfl rfl
  obtain ⟨u,ran,out⟩ := paths l stk eq exit
  refine ⟨u,?_,out⟩
  rw [run,through,DeployValidatorFrames.entered,Option.bind_some,route,h,Option.bind_some,ran]

#print axioms retained
#print axioms refused
#print axioms stopped
#print axioms completed
#print axioms paths
#print axioms executed
end Fastpq.Security.DeployOpeningTrace
