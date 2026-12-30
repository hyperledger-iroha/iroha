import FastpqDeployLiftDecision
import FastpqDeployLiftCopy
import FastpqDeployLiftEarly
import FastpqDeployLiftCalls

/-! Strict 187–253. Save the second root before either call reuses
the output buffer. Word 233 saves the high limb of the first root
before X26 takes a limb of the doubled product. -/
namespace Fastpq.Security.DeployLiftStart
open StrictField (Fp)
open GuardSave (CPU)
open GuardPre (read)
open DeployLiftFrame (At Image)
open DeployOpeningImage (Layout)
open DeployOpeningTrace (Recovered)
open DeployLiftDecision (e u)
open DeployRootPair (Outer)
open GuardCarry (double)
open DeployLiftEarly (State)
open DeployLiftInputs (recover)
open DeployWords (strictEntry)
set_option maxHeartbeats 260000
set_option maxRecDepth 16384

def beginAt (slide : Nat) (s : CPU) :=
  (DeployLiftCopy.run .root slide s).bind (DeployLiftEarly.first slide)

def squareTerm (slide : Nat) (s : CPU) :=
  (DeployLiftCopy.run .offset slide s).bind (DeployLiftCalls.run245 slide)

def run (slide : Nat) (s : CPU) := (beginAt slide s).bind (squareTerm slide)

def term (x : Fp) := GuardProduct.run GuardConstants.coefficient (GuardField.once (e x))

structure Saved (sp slide : Nat) (x : Fp) (z : Fp × Fp) (s : CPU) (index : Nat) : Prop where
  ready : At sp slide s index
  twice : State (double (e x)) (double (u x)) s
  value : read s.mem (sp+248) = some (e x)
  first : recover s = some z.1
  second : read s.mem (sp+288) = some z.2

variable {sp slide : Nat} {s t : CPU} {x : Fp} {z : Fp × Fp}

theorem observed (a : Recovered sp slide x z s) :
    DeployRootSpill.recover s = some z.1 ∧ read s.mem (sp+344) = some z.2 := by
  have h := a.roots
  have n : s.pc ≠ DeployRootPair.stop slide := by
    unfold DeployRootPair.stop
    have := a.pc
    omega
  simp only [DeployRootPair.observe,n,↓reduceIte] at h
  rw [DeployStrictExit.selected a.pc,a.stk] at h
  obtain ⟨b,hb,h⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨c,hc,h⟩ := Option.map_eq_some_iff.mp h
  cases h
  exact ⟨hb,hc⟩

theorem saved (l : Layout sp slide) (img : Image slide s.mem)
    (a : Recovered sp slide x z s) :
    ∃ t, beginAt slide s = some t ∧ Saved sp slide x z t 239 ∧ Outer sp s t := by
  have p : At sp slide s 187 := ⟨a.stk,a.pc,a.base,a.bias,a.fp,img⟩
  obtain ⟨r1,r2⟩ := observed a
  have stk := a.stk
  subst sp
  obtain ⟨b,hb,sb,pb,k,w,eq⟩ := DeployLiftCopy.executed .root slide s z.2 a.pc
    l.strict.room l.strict.code.1 a.base r2
  simp only [DeployLiftCopy.dst] at eq w
  have reg : DeployOpeningCarry.Live x b := by
    unfold GuardPowerSteps.Kept at k
    simp (disch := decide) only [DeployOpeningCarry.Live,k]
    exact a.registers
  have product : read b.mem (b.sp+464) = some (u x) := by
    rw [sb]
    exact (DeployRootState.read_eq _ fun i _ _ => eq i (by omega)).trans a.product
  obtain ⟨c,hc,sc,pc,j,m,f,lives,last,bc⟩ := DeployLiftEarly.initial slide b x (u x) pb
    (by rw [sb];exact l.strict.room) l.strict.code.1 reg product
  have old := DeployRootSpill.recovered s b sb (k 26 (by decide) (by decide)) fun i _ _ =>
    eq i (by omega)
  have first := DeployLiftInputs.saved b c sc (fun i _ _ => bc i (by omega)) last
  have outer : Outer s.sp s b := fun i hi => eq i (by omega)
  have next : Outer s.sp b c := fun i hi => bc i (by omega)
  have ready : At s.sp slide b 192 := p.advance l sb pb k outer
  refine ⟨c,by rw [beginAt,hb,Option.bind_some,hc],
    ⟨ready.next l sc pc j m f next,lives,?_,first.trans (old.trans r1),?_⟩,outer.trans next⟩
  · exact (DeployRootState.read_eq _ fun i _ _ => (bc i (by omega)).trans (eq i (by omega))).trans a.offset
  · exact (DeployRootState.read_eq _ fun i _ _ => bc i (by omega)).trans w

theorem formed (l : Layout sp slide) (a : Saved sp slide x z s 239) :
    ∃ t, squareTerm slide s = some t ∧ Saved sp slide x z t 254 ∧
      read t.mem (sp+336) = some (term x) ∧ Outer sp s t := by
  have stk := a.ready.stk
  subst sp
  obtain ⟨b,hb,sb,pb,kb,w,eq⟩ := DeployLiftCopy.executed .offset slide s (e x)
    a.ready.pc l.strict.room l.strict.code.1 a.ready.base a.value
  simp only [DeployLiftCopy.dst] at eq w
  have outer : Outer s.sp s b := fun i hi => eq i (by omega)
  have p : At s.sp slide b 245 := a.ready.advance l sb pb kb outer
  obtain ⟨safe,_,apart,_⟩ := DeployLiftFrame.bounds l
  obtain ⟨c,hc,sc,pc,kc,v,_,bc⟩ := DeployLiftCalls.at245 slide b (e x) p.pc
    (by rw [sb];exact l.low) (by rw [sb];exact l.strict.room) l.strict.code.1
    (by rw [sb];exact p.fp) l.pages safe (by rw [sb];exact apart) p.img.coeff (by rw [sb];exact w)
  rw [sb] at v bc
  have next : Outer s.sp b c := fun i hi => bc i (by omega)
  have fixed (i : Nat) (lo : s.sp ≤ i) (hi : i < s.sp+336) : c.mem i = s.mem i :=
    (bc i (by omega)).trans (eq i (by omega))
  have kept : GuardPowerSteps.Kept s.reg c.reg := fun i lo ne =>
    (kc i lo ne).trans (kb i lo ne)
  refine ⟨c,by rw [squareTerm,hb,Option.bind_some,hc],⟨p.advance l sc pc kc next,
    a.twice.shift (sc.trans sb) kept (fun i _ _ => fixed i (by omega) (by omega)),?_,?_,?_⟩,
    v,outer.trans next⟩
  · exact (DeployRootState.read_eq _ fun i _ _ => fixed i (by omega) (by omega)).trans a.value
  · exact (DeployLiftInputs.recovered _ _ (sc.trans sb) fun i _ _ =>
      fixed i (by omega) (by omega)).trans a.first
  · exact (DeployRootState.read_eq _ fun i _ _ => fixed i (by omega) (by omega)).trans a.second

theorem executed (l : Layout sp slide) (img : Image slide s.mem)
    (a : Recovered sp slide x z s) :
    ∃ t, run slide s = some t ∧ Saved sp slide x z t 254 ∧
      read t.mem (sp+336) = some (term x) ∧ Outer sp s t := by
  obtain ⟨b,hb,v,eb⟩ := saved l img a
  obtain ⟨c,hc,p,term,ec⟩ := formed l v
  exact ⟨c,by rw [run,hb,Option.bind_some,hc],p,term,eb.trans ec⟩

#print axioms observed
#print axioms saved
#print axioms formed
#print axioms executed
end Fastpq.Security.DeployLiftStart
