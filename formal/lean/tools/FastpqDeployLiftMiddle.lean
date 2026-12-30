import FastpqDeployLiftStart

/-! Arithmetic at 254–301 leaves the sum in five registers. X19
still contains its carry. The last call leaves the other operand
at SP+624, while both earlier stack saves remain available. -/
namespace Fastpq.Security.DeployLiftMiddle
open StrictField (Fp)
open GuardSave (CPU)
open GuardPre (read)
open DeployLiftFrame (At Image)
open DeployOpeningImage (Layout)
open DeployOpeningTrace (Recovered)
open DeployLiftDecision (e u)
open DeployRootPair (Outer)
open GuardCarry (add double)
open DeployLiftInputs (Pending Twice recover)
open DeployLiftStart (Saved term)
set_option maxHeartbeats 220000
set_option maxRecDepth 16384

def run (slide : Nat) (s : CPU) :=
  ((DeployLiftStart.run slide s).bind (DeployLiftEarly.second slide)).bind (DeployLiftCalls.run298 slide)

def sum (x : Fp) := add (double (u x)) (term x)
def product (x b : Fp) := GuardProduct.run (double (double (e x))) b

structure Held (sp slide : Nat) (x : Fp) (z : Fp × Fp) (s : CPU) : Prop where
  ready : At sp slide s 302
  first : recover s = some z.1
  arg : read s.mem (sp+248) = some (e x)
  pending : Pending s.reg (sum x)
  value : read s.mem (sp+624) = some (product x z.2)
  twice : Twice s (double (e x))

variable {sp slide : Nat} {s : CPU} {x : Fp} {z : Fp × Fp}

theorem combined (l : Layout sp slide) (a : Saved sp slide x z s 254)
    (k : read s.mem (sp+336) = some (term x)) :
    ∃ t, (DeployLiftEarly.second slide s).bind (DeployLiftCalls.run298 slide) = some t ∧
      Held sp slide x z t ∧ Outer sp s t := by
  have stk := a.ready.stk
  subst sp
  obtain ⟨b,hb,sb,pb,b20,b21,b29,pend,twice,write⟩ := DeployLiftEarly.combined slide s _ _ _
    a.ready.pc l.strict.room l.strict.code.1 a.twice k
  have outside (i : Nat) (h : i < s.sp+336 ∨ s.sp+376 ≤ i) : b.mem i = s.mem i := by
    rw [write]
    exact GuardPowerLeaves.outside _ _ _ _ h
  have eb : Outer s.sp s b := fun i hi => outside i (by omega)
  have p := a.ready.next l sb pb b20 b21 b29 eb
  have first : read b.mem (b.sp+336) = some (double (double (e x))) := by
    rw [sb,write,GuardPre.stored]
  have other : read b.mem (b.sp+288) = some z.2 := by
    rw [sb,write,GuardPre.other _ _ _ _ (.inl (by omega)),a.second]
  obtain ⟨c,hc,sc,pc,keep,val,eq⟩ := DeployLiftCalls.at298 slide b _ _ pb
    (by rw [sb];exact l.low) (by rw [sb];exact l.strict.room) l.strict.code.1
    (by rw [sb];exact p.fp) first other
  rw [sb] at eq val
  have ec : Outer s.sp b c := fun i hi => eq i (by omega)
  have fixed (i : Nat) (lo : s.sp ≤ i) (hi : i < s.sp+336) : c.mem i = s.mem i :=
    (eq i (by omega)).trans (outside i (by omega))
  refine ⟨c,by rw [hb,Option.bind_some,hc],⟨p.advance l sc pc keep ec,?_,?_,
    pend.shift keep,val,twice.shift sc (keep 27 (by decide) (by decide)) ?_⟩,eb.trans ec⟩
  · exact (DeployLiftInputs.recovered _ _ (sc.trans sb) fun i _ _ =>
      fixed i (by omega) (by omega)).trans a.first
  · exact (DeployRootState.read_eq _ fun i _ _ => fixed i (by omega) (by omega)).trans a.value
  · intro i lo hi
    exact eq i (by omega)

theorem executed (l : Layout sp slide) (img : Image slide s.mem)
    (a : Recovered sp slide x z s) :
    ∃ t, run slide s = some t ∧ Held sp slide x z t ∧ Outer sp s t := by
  obtain ⟨b,hb,v,k,eb⟩ := DeployLiftStart.executed l img a
  obtain ⟨c,hc,p,ec⟩ := combined l v k
  exact ⟨c,by rw [run,hb,Option.bind_some,hc],p,eb.trans ec⟩

#print axioms combined
#print axioms executed
end Fastpq.Security.DeployLiftMiddle
