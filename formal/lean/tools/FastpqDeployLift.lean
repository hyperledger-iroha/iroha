import FastpqDeployLiftMiddle
import FastpqDeployLiftLate

/-! Strict 187–447. The two values consumed at 448 come from the
same memory that held the roots. The square at 373 writes to both
of its argument slots. Neither write changes the saved numerator. -/
namespace Fastpq.Security.DeployLift
open StrictField (Fp)
open GuardSave (CPU)
open GuardPre (read)
open DeployLiftFrame (At Image)
open DeployOpeningImage (Layout)
open DeployOpeningTrace (Recovered)
open DeployLiftDecision (e u factors)
open DeployRootPair (Outer)
open GuardCarry (add sub double)
open DeployLiftMiddle (Held sum product)
open DeployStrictPrepare (Before)
set_option maxHeartbeats 270000
set_option maxRecDepth 16384

def up (x : Fp) (z : Fp × Fp) := sub (sum x) (product x z.2)
def v (x : Fp) (z : Fp × Fp) := add (up x z) (GuardField.once (double (e x)))

def form (slide : Nat) (s : CPU) :=
  ((DeployLiftLate.first slide s).bind (DeployLiftCalls.run370 slide)).bind (DeployLiftLate.second slide)

def line (slide : Nat) (s : CPU) :=
  (DeployLiftCalls.run400 slide s).bind (DeployLiftLate.last slide)

def run (slide : Nat) (s : CPU) :=
  ((DeployLiftMiddle.run slide s).bind (form slide)).bind (line slide)

structure Values (sp slide : Nat) (x : Fp) (z : Fp × Fp) (s : CPU) : Prop where
  at400 : At sp slide s 400
  top : s.reg 23 = GuardCarry.top.toUInt64
  factor : s.reg 28 = 19
  first : read s.mem (sp+384) = some (up x z)
  second : read s.mem (sp+424) = some (double z.1)
  arg : read s.mem (sp+248) = some (e x)
  value : read s.mem (sp+624) = some (v x z)

variable {sp slide : Nat} {s : CPU} {x : Fp} {z : Fp × Fp}

theorem formed (l : Layout sp slide) (a : Held sp slide x z s) :
    ∃ t, form slide s = some t ∧ Values sp slide x z t ∧ Outer sp s t := by
  have stk := a.ready.stk
  subst sp
  have valid := l.strict.code.1
  obtain ⟨b,hb,data⟩ := DeployLiftLate.stored slide s _ _ _ _ a.ready.pc l.strict.room valid
    a.ready.fp a.ready.bias a.pending a.value a.first a.twice
  have eb : Outer s.sp s b := fun i hi => data.outside i (by omega)
  have rb := a.ready.next l data.stk data.pc data.r20 data.r21 data.fp eb
  obtain ⟨c,hc,sc,pc,kc,_,val,eq⟩ := DeployLiftCalls.at370 slide b (double (e x)) rb.pc
    (by rw [data.stk];exact l.low) (by rw [data.stk];exact l.strict.room) valid
    (by rw [data.stk];exact rb.fp) (by rw [data.stk];exact data.three)
  rw [data.stk] at eq val
  have ec : Outer s.sp b c := fun i hi => eq i (by omega)
  have rc := rb.advance l sc pc kc ec
  have factor := (kc 28 (by decide) (by decide)).trans data.factor
  obtain ⟨d,hd,sd,pd,kd,mem⟩ := DeployLiftLate.summed slide c (up x z) (GuardField.once (double (e x)))
    rc.pc (by rw [rc.stk];exact l.strict.room) valid (by rw [rc.stk];exact rc.fp)
    factor (data.up.shift kc) (by rw [rc.stk];exact val)
  rw [rc.stk] at mem
  have outside (i : Nat) (h : i < s.sp+624 ∨ s.sp+664 ≤ i) : d.mem i = c.mem i := by
    rw [mem]
    exact GuardPowerLeaves.outside _ _ _ _ h
  have ed : Outer s.sp c d := fun i hi => outside i (by omega)
  have keep (i : Nat) (lo : s.sp+384 ≤ i) (hi : i < s.sp+464) : d.mem i = b.mem i :=
    (outside i (by omega)).trans (eq i (by omega))
  refine ⟨d,?_,⟨rc.advance l sd pd kd ed,(kd 23 (by decide) (by decide)).trans
    ((kc 23 (by decide) (by decide)).trans data.top),
    (kd 28 (by decide) (by decide)).trans factor,?_,?_,?_,?_⟩,eb.trans (ec.trans ed)⟩
  · rw [form,hb,Option.bind_some,hc,Option.bind_some,hd]
  · exact (DeployRootState.read_eq _ fun i _ _ => keep i (by omega) (by omega)).trans data.one
  · exact (DeployRootState.read_eq _ fun i _ _ => keep i (by omega) (by omega)).trans data.two
  · exact (DeployRootState.read_eq _ fun i _ _ => (outside i (by omega)).trans
      ((eq i (by omega)).trans (data.outside i (by omega)))).trans a.arg
  · rw [mem,GuardPre.stored];rfl

theorem subtracted (l : Layout sp slide) (a : Values sp slide x z s) :
    ∃ t, line slide s = some t ∧ Before s t sp slide (factors x z).1 (factors x z).2 := by
  have stk := a.at400.stk
  subst sp
  obtain ⟨_,safe,_,sep⟩ := DeployLiftFrame.bounds l
  have valid := l.strict.code.1
  obtain ⟨b,hb,sb,pb,kb,lhs,_,rhs,eq⟩ :=
    DeployLiftCalls.at400 slide s _ _ _ _ a.at400.pc l.low l.strict.room valid
      a.at400.fp l.pages safe sep a.at400.img.slope a.first a.second a.arg a.value
  have eb : Outer s.sp s b := fun i hi => eq i (by omega)
  have rb := a.at400.advance l sb pb kb eb
  obtain ⟨c,hc,sc,pc,kc,mem⟩ := DeployLiftLate.subtracted slide b
    (GuardProduct.run (up x z) (double z.1))
    (GuardProduct.run (GuardProduct.run GuardConstants.slope (e x)) (v x z))
    pb (by rw [sb];exact l.strict.room) valid (by rw [sb];exact rb.fp) rb.bias
    ((kb 23 (by decide) (by decide)).trans a.top) ((kb 28 (by decide) (by decide)).trans a.factor)
    (by rw [sb];exact lhs) (by rw [sb];exact rhs)
  rw [sb] at mem
  have fixed (i : Nat) (h : i < s.sp+504 ∨ s.sp+544 ≤ i) : c.mem i = b.mem i := by
    rw [mem]
    exact GuardPowerLeaves.outside _ _ _ _ h
  have ec : Outer s.sp b c := fun i hi => fixed i (by omega)
  have rc := rb.advance l sc pc kc ec
  refine ⟨c,by rw [line,hb,Option.bind_some,hc],
    ⟨rc.pc,rc.stk,rc.base,rc.fp⟩,?_,?_,eb.trans ec⟩
  · rw [mem,GuardPre.stored];rfl
  · have same : read c.mem (s.sp+624) = read s.mem (s.sp+624) :=
      DeployRootState.read_eq _ fun i _ _ => (fixed i (by omega)).trans (eq i (by omega))
    exact same.trans a.value

theorem executed (l : Layout sp slide) (img : Image slide s.mem) (a : Recovered sp slide x z s) :
    ∃ t, run slide s = some t ∧ Before s t sp slide (factors x z).1 (factors x z).2 := by
  obtain ⟨b,hb,p,eb⟩ := DeployLiftMiddle.executed l img a
  obtain ⟨c,hc,q,ec⟩ := formed l p
  obtain ⟨d,hd,before⟩ := subtracted l q
  exact ⟨d,by rw [run,hb,Option.bind_some,hc,Option.bind_some,hd],
    DeployValidatorRoots.retained (eb.trans ec) before⟩

#print axioms formed
#print axioms subtracted
#print axioms executed
end Fastpq.Security.DeployLift
