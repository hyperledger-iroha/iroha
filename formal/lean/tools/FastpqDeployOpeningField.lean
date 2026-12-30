import FastpqDeployCanonical
import FastpqDeployOpeningGate
import FastpqDeployOpeningImage
import FastpqDeployOpeningRead
import FastpqDeployOpeningCarry
import FastpqDeployOpeningCurve
import FastpqDeployValidatorRoots

/-! Strict words 8–87. The canonical-encoding call spills its own
copy. The field loader reads the original bytes through X19. -/
namespace Fastpq.Security.DeployOpeningField
open StrictField (Fp)
open GuardSave (CPU)
open NoritoProof (Bytes)
open DeployWords (strictEntry)
open GuardPre (read)
open DeployRootPair (Outer)
open DeployOpeningImage (Layout Image Loaded)
open DeployValidatorRoots (delta sum)
set_option maxRecDepth 16384
set_option maxHeartbeats 310000

def gate := DeployOpeningGate.run DeployCanonical.run

def compute (slide : Nat) (s : CPU) :=
  (((DeployOpeningRead.run slide s).bind (DeployOpeningCarry.delta slide)).bind
    (DeployOpeningCurve.run slide)).bind (DeployOpeningCarry.denom slide)

structure Ready (sp slide : Nat) (s : CPU) : Prop where
  stk : s.sp = sp
  fp : s.reg 29 = (sp+800).toUInt64
  base : s.reg 20 = (sp+288).toUInt64
  bias : s.reg 21 = GuardCarry.base.toUInt64
  img : Image slide s.mem

structure Fields (sp slide : Nat) (s : CPU) (x : Fp) : Prop extends Ready sp slide s where
  arg : read s.mem (sp+88) = some x
  left : read s.mem (sp+168) = some (delta x)
  right : read s.mem (sp+208) = some (sum x)

variable {sp slide : Nat} {s t : CPU} {key : Bytes}

theorem checked (l : Layout sp slide) (w : key.length = 32)
    (h : Loaded key s.mem sp slide s.reg) (pos : s.pc = slide+strictEntry+4*8) (stk : s.sp = sp) :
    ∃ t, gate slide s = some t ∧ t.sp = sp ∧
      t.pc = slide+strictEntry+4*(if GuardCanonical.run key then 11 else 493) ∧
      t.reg 0 = (if GuardCanonical.run key then 1 else 0) ∧ t.reg 29 = s.reg 29 ∧
      (t.reg 19).toNat+32 ≤ 2^64 ∧ WideStack.get t.mem (t.reg 19).toNat 32 = key ∧
      Image slide t.mem ∧ Outer sp s t := by
  have call : DeployOpeningGate.Contract DeployCanonical.run slide s key := by
    intro a sp' pc _ arg mem
    exact DeployCanonical.executed slide a key w pc (by have := l.low;omega)
      (by rw [arg];exact h.keyAt.fits) l.pages (by have := l.sepOne;omega)
      (by rw [mem];exact h.img.one) (by rw [mem,arg];exact h.keyAt.keyAt)
  obtain ⟨u,run,stack,pc,status,k,fp,eq⟩ :=
    DeployOpeningGate.executed _ slide s key pos l.strict.code.1 call
  have same : ∀ i, i < sp-736 ∨ sp+1216 ≤ i → u.mem i = s.mem i :=
    fun i hi => eq i (by omega)
  refine ⟨u,run,stack.trans stk,pc,status,fp,?_,?_,h.img.shift l same,fun i hi => eq i (by omega)⟩
  · rw [k];exact h.keyAt.fits
  · rw [k];exact DeployValidatorKey.kept h.keyAt same

theorem shift (l : Layout sp slide) (img : Image slide s.mem) (eq : Outer sp s t) :
    Image slide t.mem := img.shift l fun i hi => eq i (by omega)

theorem start (l : Layout sp slide) (w : key.length = 32) (pos : s.pc = slide+strictEntry+4*11)
    (stk : s.sp = sp) (fp : s.reg 29 = (sp+800).toUInt64) (img : Image slide s.mem)
    (fit : (s.reg 19).toNat+32 ≤ 2^64) (arg : WideStack.get s.mem (s.reg 19).toNat 32 = key) :
    ∃ a, DeployOpeningRead.run slide s = some a ∧ Ready sp slide a ∧
      a.pc = slide+strictEntry+4*28 ∧ read a.mem (sp+88) = some (GuardRead.run key w) ∧
      read a.mem (sp+128) = some (GuardField.once (GuardRead.run key w)) ∧ Outer sp s a := by
  subst sp
  obtain ⟨u,run,stack,pc,b,k,f,v,q,eq⟩ :=
    DeployOpeningRead.executed slide s key w pos l.low l.room l.strict.code.1 fit arg
  exact ⟨u,run,⟨stack,f.trans fp,b,k,shift (t := u) (s := s) l img eq⟩,pc,v,q,eq⟩

theorem difference (l : Layout sp slide) (x : Fp) (r : Ready sp slide s)
    (pc : s.pc = slide+strictEntry+4*28) (v : read s.mem (sp+88) = some x)
    (q : read s.mem (sp+128) = some (GuardField.once x)) :
    ∃ a, DeployOpeningCarry.delta slide s = some a ∧ Ready sp slide a ∧
      a.pc = slide+strictEntry+4*61 ∧ a.reg 19 = 19 ∧ read a.mem (sp+88) = some x ∧
      read a.mem (sp+128) = some (GuardField.once x) ∧ read a.mem (sp+168) = some (delta x) ∧
      Outer sp s a := by
  have stk := r.stk
  subst sp
  obtain ⟨a,h,t,p,b,k,f,j,e⟩ := DeployOpeningCarry.subtracted slide s _ pc
    l.strict.room l.strict.code.1 r.bias q
  have eq : Outer s.sp s a := by
    intro i hi
    rw [e]
    exact GuardPowerLeaves.outside _ _ _ _ (by omega)
  refine ⟨a,h,⟨t,f.trans r.fp,b.trans r.base,k.trans r.bias,shift l r.img eq⟩,p,j,?_,?_,?_,eq⟩
  · rw [e,GuardPre.other _ _ _ _ (.inl (by omega)),v]
  · rw [e,GuardPre.other _ _ _ _ (.inl (by omega)),q]
  · rw [e,GuardPre.stored];rfl

theorem multiplied (l : Layout sp slide) (x : Fp) (r : Ready sp slide s)
    (pc : s.pc = slide+strictEntry+4*61) (j : s.reg 19 = 19)
    (v : read s.mem (sp+88) = some x) (q : read s.mem (sp+128) = some (GuardField.once x))
    (d : read s.mem (sp+168) = some (delta x)) :
    ∃ a, DeployOpeningCurve.run slide s = some a ∧ Ready sp slide a ∧
      a.pc = slide+strictEntry+4*66 ∧ a.reg 19 = 19 ∧ read a.mem (sp+88) = some x ∧
      read a.mem (sp+168) = some (delta x) ∧
      read a.mem (sp+336) = some (GuardProduct.run GuardConstants.curve (GuardField.once x)) ∧
      Outer sp s a := by
  have stk := r.stk
  subst sp
  obtain ⟨a,h,t,p,k,m,e⟩ := DeployOpeningCurve.multiplied slide s _ pc l.low l.strict.room
    l.strict.code.1 l.pages l.safeCurve (by have := l.sepCurve;omega) r.img.curve q
  have eq : Outer s.sp s a := fun i hi => e i (by omega)
  refine ⟨a,h,⟨t,(k 29 (by decide) (by decide)).trans r.fp,
    (k 20 (by decide) (by decide)).trans r.base,(k 21 (by decide) (by decide)).trans r.bias,
    shift l r.img eq⟩,p,(k 19 (by decide) (by decide)).trans j,?_,?_,m,eq⟩
  · exact (DeployRootState.read_eq _ fun i _ _ => e i (by omega)).trans v
  · exact (DeployRootState.read_eq _ fun i _ _ => e i (by omega)).trans d

theorem computed (l : Layout sp slide) (w : key.length = 32) (pos : s.pc = slide+strictEntry+4*11)
    (stk : s.sp = sp) (fp : s.reg 29 = (sp+800).toUInt64) (img : Image slide s.mem)
    (fit : (s.reg 19).toNat+32 ≤ 2^64) (arg : WideStack.get s.mem (s.reg 19).toNat 32 = key) :
    ∃ t, compute slide s = some t ∧ t.pc = slide+strictEntry+4*88 ∧
      Fields sp slide t (GuardRead.run key w) ∧ Outer sp s t := by
  obtain ⟨a,ra,ia,pa,va,qa,ea⟩ := start l w pos stk fp img fit arg
  obtain ⟨b,rb,ib,pb,jb,vb,qb,db,eb⟩ := difference l _ ia pa va qa
  obtain ⟨c,rc,ic,pc,jc,vc,dc,mc,ec⟩ := multiplied l _ ib pb jb vb qb db
  have stack := ic.stk
  clear stk
  subst sp
  obtain ⟨u,h,t,p,z,k,f,e⟩ := DeployOpeningCarry.added slide c _ pc
    l.strict.room l.strict.code.1 jc mc
  have eq : Outer c.sp c u := by
    intro i hi
    rw [e]
    exact GuardPowerLeaves.outside _ _ _ _ (by omega)
  refine ⟨u,?_,p,⟨⟨t,f.trans ic.fp,z.trans ic.base,k.trans ic.bias,
    shift l ic.img eq⟩,?_,?_,?_⟩,ea.trans (eb.trans (ec.trans eq))⟩
  · rw [compute,ra,Option.bind_some,rb,Option.bind_some,rc,Option.bind_some,h]
  · rw [e,GuardPre.other _ _ _ _ (.inl (by omega)),vc]
  · rw [e,GuardPre.other _ _ _ _ (.inl (by omega)),dc]
  · rw [e,GuardPre.stored];rfl

#print axioms checked
#print axioms computed
end Fastpq.Security.DeployOpeningField
