import FastpqDeployOpeningField
import FastpqDeployOpeningZero
import FastpqDeployOpeningReject

/-! Strict words 8–152. Follow each conditional branch on the live
program counter. A rejected encoding skips MOVZ because W0 is already
zero. Either zero comparison jumps to MOVZ itself. -/
namespace Fastpq.Security.DeployOpening
open StrictField (Fp)
open GuardSave (CPU)
open GuardPre (read)
open NoritoProof (Bytes)
open DeployWords (strictEntry)
open DeployRootPair (Outer)
open DeployOpeningImage (Layout Loaded)
open DeployValidatorRoots (delta sum)
open DeployOpeningField (gate compute Fields)
open DeployOpeningCarry (Live)
open DeployOpeningReject (Stop)
set_option maxRecDepth 16384
set_option maxHeartbeats 310000

def advance (slide word : Nat) (next : Nat → CPU → Option CPU) (t : CPU) :=
  if t.pc = slide+strictEntry+4*word then next slide t else some t

def last (slide : Nat) (s : CPU) :=
  (DeployOpeningZero.run true slide s).bind (advance slide 120 DeployOpeningCarry.offset)

def tests (slide : Nat) (s : CPU) :=
  (DeployOpeningZero.run false slide s).bind (advance slide 104 last)

def run (slide : Nat) (s : CPU) :=
  (gate slide s).bind (advance slide 11 fun j t => (compute j t).bind (tests j))

def accepted (key : Bytes) (x : Fp) :=
  if GuardCanonical.run key then
    !(GuardCompare.run (delta x) GuardConstants.zero) && !(GuardCompare.run x GuardConstants.zero)
  else false

def Ready (sp slide : Nat) (t : CPU) (x : Fp) :=
  DeployRootSegment.Start sp slide t (delta x) (sum x) ∧
    read t.mem (sp+248) = some (GuardCarry.sub GuardConstants.unit x) ∧ Live x t ∧
    t.reg 21 = GuardCarry.base.toUInt64

inductive Exit (sp slide : Nat) (t : CPU) (x : Fp) : Bool → Prop where
  | next : Ready sp slide t x → Exit sp slide t x true
  | reject : Stop slide t → Exit sp slide t x false

variable {sp slide : Nat} {s t : CPU} {key : Bytes} {x : Fp}

theorem compared (l : Layout sp slide) (f : Fields sp slide s x) (second : Bool)
    (pc : s.pc = slide+strictEntry+4*(if second then 104 else 88)) :
    ∃ t, DeployOpeningZero.run second slide s = some t ∧
      t.pc = slide+strictEntry+4*(if GuardCompare.run (if second then x else delta x)
        GuardConstants.zero then 492 else if second then 120 else 104) ∧
      Fields sp slide t x ∧ Outer sp s t := by
  have stk := f.stk
  subst sp
  obtain ⟨a,h,st,p,k,e⟩ := DeployOpeningZero.compared second slide s
    (if second then x else delta x) pc l.strict.room l.pages l.safe l.sepZero f.fp
    f.img.zero (by cases second;exact f.left;exact f.arg)
  have eq : Outer s.sp s a := fun i hi => e i (by omega)
  refine ⟨a,h,p,⟨⟨st,(k 29 (by decide) (by decide)).trans f.fp,
    (k 20 (by decide) (by decide)).trans f.base,(k 21 (by decide) (by decide)).trans f.bias,
    DeployOpeningField.shift l f.img eq⟩,?_,?_,?_⟩,eq⟩
  · exact (DeployRootState.read_eq _ fun i _ _ => e i (by omega)).trans f.arg
  · exact (DeployRootState.read_eq _ fun i _ _ => e i (by omega)).trans f.left
  · exact (DeployRootState.read_eq _ fun i _ _ => e i (by omega)).trans f.right

theorem offset (l : Layout sp slide) (f : Fields sp slide s x)
    (pc : s.pc = slide+strictEntry+4*120) :
    ∃ t, DeployOpeningCarry.offset slide s = some t ∧ Ready sp slide t x ∧ Outer sp s t := by
  have stk := f.stk
  subst sp
  obtain ⟨a,h,st,p,b,k,fp,e⟩ := DeployOpeningCarry.offsetted slide s x pc
    l.strict.room l.strict.code.1 f.bias f.arg
  have eq : Outer s.sp s a := by
    intro i hi
    rw [e]
    exact GuardPowerLeaves.outside _ _ _ _ (by omega)
  have img := DeployOpeningField.shift l f.img eq
  refine ⟨a,h,⟨⟨⟨st,fp.trans f.fp,b.trans f.base,img.toImage⟩,p,img.difference,?_,?_⟩,
    ?_,DeployOpeningCarry.liveOffset slide s x a pc l.strict.room l.strict.code.1 f.bias f.arg h,k.trans f.bias⟩,eq⟩
  · rw [e,GuardPre.other _ _ _ _ (.inl (by omega)),f.left]
  · rw [e,GuardPre.other _ _ _ _ (.inl (by omega)),f.right]
  · rw [e,GuardPre.stored]

theorem tested (l : Layout sp slide) (f : Fields sp slide s x)
    (pc : s.pc = slide+strictEntry+4*88) :
    ∃ t, tests slide s = some t ∧ t.sp = sp ∧ Outer sp s t ∧
      Exit sp slide t x
        (!(GuardCompare.run (delta x) GuardConstants.zero) && !(GuardCompare.run x GuardConstants.zero)) := by
  obtain ⟨a,ha,pa,fa,ea⟩ := compared l f false pc
  simp only [Bool.false_eq_true,↓reduceIte] at pa
  rw [tests,ha,Option.bind_some,advance]
  cases d : GuardCompare.run (delta x) GuardConstants.zero with
  | true =>
    rw [d] at pa
    have p : a.pc = slide+strictEntry+4*492 := pa
    exact ⟨a,by simp [show a.pc ≠ slide+strictEntry+4*104 by omega],fa.stk,ea,.reject (.inl p)⟩
  | false =>
    rw [d] at pa
    have p : a.pc = slide+strictEntry+4*104 := pa
    obtain ⟨b,hb,pb,fb,eb⟩ := compared l fa true p
    simp only [↓reduceIte] at pb
    rw [DeployStrictExit.selected p,last,hb,Option.bind_some,advance]
    cases y : GuardCompare.run x GuardConstants.zero with
    | true =>
      rw [y] at pb
      have q : b.pc = slide+strictEntry+4*492 := pb
      exact ⟨b,by simp [show b.pc ≠ slide+strictEntry+4*120 by omega],fb.stk,ea.trans eb,.reject (.inl q)⟩
    | false =>
      rw [y] at pb
      have q : b.pc = slide+strictEntry+4*120 := pb
      obtain ⟨u,h,r,e⟩ := offset l fb q
      exact ⟨u,by rw [DeployStrictExit.selected q,h],r.1.stk,ea.trans (eb.trans e),.next r⟩

theorem executed (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key s.mem sp slide s.reg) (pos : s.pc = slide+strictEntry+4*8)
    (stk : s.sp = sp) (fp : s.reg 29 = (sp+800).toUInt64) :
    ∃ t, run slide s = some t ∧ t.sp = sp ∧ Outer sp s t ∧
      Exit sp slide t (GuardRead.run key w) (accepted key (GuardRead.run key w)) := by
  obtain ⟨a,ha,sa,pa,status,fa,fit,arg,img,ea⟩ := DeployOpeningField.checked l w h pos stk
  rw [run,ha,Option.bind_some,advance,accepted]
  cases c : GuardCanonical.run key with
  | false =>
    rw [c] at pa status
    have p : a.pc = slide+strictEntry+4*493 := pa
    exact ⟨a,by simp [show a.pc ≠ slide+strictEntry+4*11 by omega],sa,ea,.reject (.inr ⟨p,status⟩)⟩
  | true =>
    rw [c] at pa
    have p : a.pc = slide+strictEntry+4*11 := pa
    obtain ⟨b,hb,pb,fb,eb⟩ := DeployOpeningField.computed l w p sa (fa.trans fp) img fit arg
    obtain ⟨u,hu,su,eu,out⟩ := tested l fb pb
    refine ⟨u,?_,su,ea.trans (eb.trans eu),?_⟩
    · rw [DeployStrictExit.selected p,hb,Option.bind_some,hu]
    · exact out

#print axioms compared
#print axioms offset
#print axioms tested
#print axioms executed
end Fastpq.Security.DeployOpening
