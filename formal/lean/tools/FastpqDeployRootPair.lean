import FastpqDeployRootState
import FastpqDeployRootSpill
import FastpqDeployRootLiteral
import FastpqDeployRootProduct

/-! Strict words 158–186. On first success the caller saves four limbs
on the stack and the fifth in X26. The second call reuses the result
slot. At word 187 the observer recovers both roots. -/
namespace Fastpq.Security.DeployRootPair
open StrictField (Fp)
open GuardSave (CPU)
open GuardPre (read)
open DeployWords (strictEntry)
open DeployRootState (Layout Entry Valid After read_eq after)
open DeployRootSpill (recover recovered)
set_option maxRecDepth 16384
set_option maxHeartbeats 205000

def product (y : Fp) := GuardProduct.run GuardConstants.negative y

def middle (slide : Nat) (s : CPU) :=
  (((DeployRootSpill.run slide s).bind (DeployRootLiteral.run slide)).bind
    (DeployRootProduct.run slide)).bind (DeployRootRun.branch .second slide)

def stop (slide : Nat) := slide+strictEntry+4*492

def continueAt (slide : Nat) (t : CPU) :=
  if t.pc = stop slide then some t else middle slide t

def run (slide : Nat) (s : CPU) :=
  (DeployRootRun.branch .first slide s).bind (continueAt slide)

abbrev Roots := Option (Fp × Fp)

def observe (slide : Nat) (t : CPU) : Option Roots :=
  if t.pc = stop slide then some none
  else if t.pc = slide+strictEntry+4*187 then
    (recover t).bind fun a => (read t.mem (t.sp+344)).map (fun b => some (a,b))
  else none

def pair (x y : Fp) : Roots :=
  (GuardField.probe x).bind fun a => (GuardField.probe (product y)).map (fun b => (a,b))

variable {sp slide : Nat} {s t : CPU} {x y : Fp}

/-- The saved frames, caller key and image survive both results. -/
def Outer (sp : Nat) (a b : CPU) := ∀ i, i < sp-736 ∨ sp+720 ≤ i → b.mem i = a.mem i

theorem Outer.trans {u : CPU} (a : Outer sp s t) (b : Outer sp t u) : Outer sp s u :=
  fun i hi => (b i hi).trans (a i hi)

/-- Exact spill and field slots that the segment may change. In
particular, SP+248 through SP+287 and X19,X22–X25,X27,X28 survive. -/
def Protected (sp i : Nat) :=
  i < sp-736 ∨ (sp ≤ i ∧ i < sp+56) ∨ (sp+88 ≤ i ∧ i < sp+336) ∨
  (sp+384 ≤ i ∧ i < sp+464) ∨ (sp+504 ≤ i ∧ i < sp+584) ∨ sp+664 ≤ i

structure Preserved (sp : Nat) (a b : CPU) : Prop where
  stack : b.sp = a.sp
  reg : ∀ i, 19 ≤ i → i ≤ 29 → i ≠ 26 → b.reg i = a.reg i
  bytes : ∀ i, Protected sp i → b.mem i = a.mem i

theorem Preserved.trans {u : CPU} (a : Preserved sp s t) (b : Preserved sp t u) :
    Preserved sp s u :=
  ⟨b.stack.trans a.stack,fun i l h n => (b.reg i l h n).trans (a.reg i l h n),
    fun i hi => (b.bytes i hi).trans (a.bytes i hi)⟩

theorem Preserved.outer (h : Preserved sp s t) : Outer sp s t :=
  fun i hi => h.bytes i (by unfold Protected;omega)

/-- The product at SP+464 is written before the pair starts. Strict
words 215–217 reload it after the second root has returned. -/
structure Across (sp : Nat) (a b : CPU) : Prop extends Preserved sp a b where
  input : ∀ i, sp+464 ≤ i → i < sp+504 → b.mem i = a.mem i

theorem Across.trans {u : CPU} (a : Across sp s t) (b : Across sp t u) : Across sp s u :=
  ⟨a.toPreserved.trans b.toPreserved,
    fun i lo hi => (b.input i lo hi).trans (a.input i lo hi)⟩

theorem outer {k val} (a : After sp slide k s t val) (v : Valid sp slide s) :
    Across sp s t :=
  ⟨⟨a.stk.trans v.stk.symm,fun i lo hi _ => a.reg i lo hi,
    fun i hi => a.unchanged i (by unfold Protected at hi;omega)⟩,
    fun i _ _ => a.unchanged i (by omega)⟩

theorem spilled (l : Layout sp slide) (v : Entry sp slide s x y)
    (a : After sp slide .first s t (GuardField.probe x))
    (z : Fp) (yes : GuardField.probe x = some z) :
    ∃ u, DeployRootSpill.run slide t = some u ∧ Valid sp slide u ∧
      u.pc = slide+strictEntry+4*168 ∧ recover u = some z ∧ read u.mem (sp+208) = some y ∧ Across sp s u := by
  have pos := a.pos
  rw [yes] at pos
  obtain ⟨u,call,stk,p,k,eq,h⟩ := DeployRootSpill.spilled slide t z pos
    (by rw [a.stk];exact l.room) (by rw [a.stk];exact a.value z yes)
  rw [a.stk] at eq
  refine ⟨u,call,a.toValid.next l stk (k 29 (by decide) (by decide) (by decide))
    (k 20 (by decide) (by decide) (by decide))
    (fun i hi => eq i (by unfold DeployRootState.Far at hi;omega)),p,h,?_,
    (outer a v.toValid).trans ⟨⟨stk,k,fun i hi => eq i (by unfold Protected at hi;omega)⟩,
      fun i _ _ => eq i (by omega)⟩⟩
  exact (read_eq (sp+208) (fun i lo hi =>
    (eq i (by omega)).trans (a.unchanged i (by omega)))).trans v.right

theorem loaded (l : Layout sp slide) (v : Valid sp slide s)
    (p : s.pc = slide+strictEntry+4*168) (a : read s.mem (sp+208) = some y) :
    ∃ u, DeployRootLiteral.run slide s = some u ∧ Valid sp slide u ∧
      u.pc = slide+strictEntry+4*178 ∧ recover u = recover s ∧
      read u.mem (sp+624) = some GuardConstants.negative ∧ read u.mem (sp+208) = some y ∧ Across sp s u := by
  obtain ⟨u,call,stk,pos,k,mem⟩ := DeployRootLiteral.loaded slide s p
    (by rw [v.stk];exact l.room) l.pages l.safeNegative
    (by rw [v.stk];exact v.base) (by rw [v.stk];exact v.fp) v.img.negative
  rw [v.stk] at mem
  have eq (i : Nat) (h : i < sp+624 ∨ sp+664 ≤ i) : u.mem i = s.mem i := by
    rw [mem];exact GuardPowerLeaves.outside _ _ _ _ h
  refine ⟨u,call,v.next l stk (k 29 (by decide) (by decide)) (k 20 (by decide) (by decide))
    (fun i hi => eq i (by unfold DeployRootState.Far at hi;omega)),pos,
    recovered s u stk (k 26 (by decide) (by decide)) ?_,?_,?_,
    ⟨⟨stk,fun i lo hi _ => k i lo (by omega),fun i hi => eq i (by unfold Protected at hi;omega)⟩,
      fun i _ _ => eq i (by omega)⟩⟩
  · intro i _ hi
    rw [v.stk] at hi
    exact eq i (by omega)
  · rw [mem];exact GuardPre.stored ..
  · exact (read_eq _ (fun i _ hi => eq i (by omega))).trans a

theorem multiplied (l : Layout sp slide) (v : Valid sp slide s)
    (p : s.pc = slide+strictEntry+4*178)
    (a : read s.mem (sp+624) = some GuardConstants.negative) (b : read s.mem (sp+208) = some y) :
    ∃ u, DeployRootProduct.run slide s = some u ∧ Valid sp slide u ∧
      u.pc = DeployRootSites.pc .second slide ∧ recover u = recover s ∧
      read u.mem (sp+584) = some (product y) ∧ Across sp s u := by
  obtain ⟨u,call,stk,pos,k,val,eq⟩ := DeployRootProduct.multiplied slide s GuardConstants.negative y p
    (by rw [v.stk];exact l.low) (by rw [v.stk];exact l.room) l.inner.code
    (by rw [v.stk];exact v.fp) (by rw [v.stk];exact a) (by rw [v.stk];exact b)
  rw [v.stk] at eq val
  refine ⟨u,call,v.next l stk (k 29 (by decide) (by decide)) (k 20 (by decide) (by decide))
    (fun i hi => eq i (by unfold DeployRootState.Far at hi;omega)),pos,
    recovered s u stk (k 26 (by decide) (by decide)) ?_,val,
    ⟨⟨stk,fun i lo hi _ => k i lo (by omega),fun i hi => eq i (by unfold Protected at hi;omega)⟩,
      fun i _ _ => eq i (by omega)⟩⟩
  intro i lo hi
  rw [v.stk] at lo hi
  exact eq i (by omega)

theorem observed (a : After sp slide .second s t (GuardField.probe (product y)))
    (v : Valid sp slide s) (z : Fp) (val : recover s = some z) :
    observe slide t = some ((GuardField.probe (product y)).map (fun b => (z,b))) := by
  have eq := recovered s t (a.stk.trans v.stk.symm) (a.reg 26 (by decide) (by decide)) (by
    intro i lo hi
    rw [v.stk] at lo hi
    exact a.unchanged i (by omega))
  have p := a.pos
  cases h : GuardField.probe (product y) with
  | none =>
    rw [h] at p
    have halt : t.pc = stop slide := p
    simp only [observe,halt,↓reduceIte,Option.map_none]
  | some w =>
    rw [h] at p
    have atEnd : t.pc = slide+strictEntry+4*187 := p
    have good : slide+strictEntry+4*187 ≠ stop slide := by unfold stop;omega
    simp only [observe,good,↓reduceIte,atEnd,eq,val,Option.bind_some,a.stk,a.value w h,Option.map_some]

theorem completed (l : Layout sp slide) (v : Entry sp slide s x y)
    (a : After sp slide .first s t (GuardField.probe x))
    (z : Fp) (yes : GuardField.probe x = some z) :
    ∃ u, middle slide t = some u ∧ observe slide u = some (pair x y) ∧ Across sp s u := by
  obtain ⟨b,hb,vb,pb,zb,yb,eb⟩ := spilled l v a z yes
  obtain ⟨c,hc,vc,pc,zc,nc,yc,ec⟩ := loaded l vb pb yb
  obtain ⟨d,hd,vd,pd,zd,yd,ed⟩ := multiplied l vc pc nc yc
  obtain ⟨u,hu,o⟩ := after l vd .second (product y) pd yd
  refine ⟨u,?_,?_,eb.trans (ec.trans (ed.trans (outer o vd)))⟩
  · rw [middle,hb,Option.bind_some,hc,Option.bind_some,hd,Option.bind_some,hu]
  · rw [pair,yes,Option.bind_some]
    exact observed o vd z (zd.trans (zc.trans zb))

theorem executed (l : Layout sp slide) (v : Entry sp slide s x y) :
    ∃ u, run slide s = some u ∧ observe slide u = some (pair x y) ∧ Across sp s u := by
  obtain ⟨t,h,a⟩ := after l v.toValid .first x v.pos v.left
  rw [run,h,Option.bind_some,continueAt]
  have p := a.pos
  cases first : GuardField.probe x with
  | none =>
    rw [first] at p
    have exit : t.pc = stop slide := p
    refine ⟨t,by simp only [exit,↓reduceIte],?_,outer a v.toValid⟩
    simp only [observe,exit,↓reduceIte,pair,first,Option.bind_none]
  | some z =>
    rw [first] at p
    have next : t.pc = slide+strictEntry+4*163 := p
    have ok : t.pc ≠ stop slide := by rw [next];unfold stop;omega
    simp only [ok,↓reduceIte]
    exact completed l v a z first

#print axioms Across.trans
#print axioms Preserved.trans
#print axioms Preserved.outer
#print axioms spilled
#print axioms loaded
#print axioms multiplied
#print axioms observed
#print axioms completed
#print axioms executed
end Fastpq.Security.DeployRootPair
