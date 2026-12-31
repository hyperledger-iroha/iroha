import FastpqDeployDalekRelation

/-! Two executions use the same addresses when their bases carry
constant labels. An aligned scalar reload may recover its exact value.
Other loads use the marked bytes, including any shared literal. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekMachine (State size load bytes)
open DeployDalekAbstract (field)
open DeployDalekDecode (reg)
set_option maxRecDepth 22000
set_option maxHeartbeats 900000

variable {a : T} {s t : State}

theorem rangeOfSame (a : T) (p n : Nat) (ok : sameBytes a p n = true) :
    2560 ≤ p ∨ field a.bits p n = 2^n-1 := by
  unfold sameBytes at ok
  split at ok
  · exact Or.inl (by assumption)
  · exact Or.inr (beq_iff_eq.mp ok)

theorem Rel.sameLoad (m : Rel a s t) (p n : Nat) (ok : sameBytes a p n = true) :
    load s.mem p n = load t.mem p n :=
  m.mem.load p n (rangeOfSame _ _ _ ok)

theorem Rel.sameSlice (m : Rel a s t) (p n : Nat) (ok : sameBytes a p n = true) :
    bytes s.mem p n = bytes t.mem p n :=
  m.mem.bytes p n (rangeOfSame _ _ _ ok)

theorem Rel.readAccess (m : Rel a s t) (p n i : Nat) :
    Sim (access a true p n i) (DeployDalekMachine.access s true p n i)
      (DeployDalekMachine.access t true p n i) := by
  have c := m.checked (load s.mem p n).2 (load t.mem p n).2
  have eq (ok : sameBytes a p n = true) : (load s.mem p n).1 = (load t.mem p n).1 :=
    congrArg Prod.fst (m.sameLoad p n ok)
  simp only [DeployDalekFlow.access,DeployDalekMachine.access,↓reduceIte]
  split
  · exact (c.vec i _ eq).sim
  · split
    · rename_i h
      obtain ⟨_,width,aligned,nz⟩ := h
      obtain ⟨v,lt,pos,l,r⟩ := m.cells.loaded p aligned nz
      subst n
      rw [pos]
      refine Rel.sim (c.put i ?_)
      rw [l,r]
      exact (Agree.constant v lt).norm
    · exact (c.data i _ eq).sim

theorem Rel.writeAccess (m : Rel a s t) (p n i : Nat) (hi : i < 32) (fit : p+n ≤ 2560) :
    Rel {a with cells := spilled a p n i, bits := mark a.bits p n (if n = 16 then a.v i else a.r i)}
      (DeployDalekMachine.access s false p n i)
      (DeployDalekMachine.access t false p n i) := by
  have left : p+n ≤ s.mem.size := m.mem.1.symm ▸ fit
  have right : p+n ≤ t.mem.size := m.mem.2.1.symm ▸ fit
  refine ⟨m.sg,m.tg,m.sq,m.tq,m.regs,m.vecs,m.flags,?_,
    Pointers.store (a := a) (s := s) (t := t) m.cells p n i left right (m.scalar i hi).known⟩
  refine m.mem.store p n (if n = 16 then s.v i else s.x i)
    (if n = 16 then t.v i else t.x i) (if n = 16 then a.v i else a.r i) ?_
  split
  · exact m.vecs i hi
  · exact m.clean i hi

theorem Rel.access (m : Rel a s t) (ld : Bool) (p n i : Nat) (hi : i < 32) :
    Sim (access a ld p n i) (DeployDalekMachine.access s ld p n i)
      (DeployDalekMachine.access t ld p n i) := by
  cases ld with
  | true => exact m.readAccess _ _ _
  | false =>
    simp only [DeployDalekFlow.access,Bool.false_eq_true,↓reduceIte]
    split
    · exact (m.writeAccess p n i hi (by assumption)).sim
    · exact Sim.empty _ _

private theorem regLt (w shift : Nat) : reg w shift < 32 := Nat.mod_lt _ (by decide)

theorem Rel.single (m : Rel a s t) (w width : Nat) (unscaled : Bool) :
    Sim (single a w width unscaled) (DeployDalekMachine.single s w width unscaled)
      (DeployDalekMachine.single t w width unscaled) := by
  simp only [DeployDalekFlow.single,DeployDalekMachine.single]
  split
  · rename_i h
    obtain ⟨l,r,_⟩ := (m.regs _ (regLt w 5)).known h
    rw [l,r]
    exact m.access _ _ _ _ (regLt ..)
  · exact Sim.empty _ _

theorem Rel.double (m : Rel a s t) (w width : Nat) :
    Sim (double a w width) (DeployDalekMachine.double s w width)
      (DeployDalekMachine.double t w width) := by
  by_cases valid : 2 ≤ a.raw (reg w 5)
  · obtain ⟨l,r,_⟩ := (m.regs _ (regLt w 5)).known valid
    simp only [DeployDalekFlow.double,DeployDalekMachine.double,guard,valid,↓reduceIte,pure_bind,l,r]
    refine Sim.bind (m.access _ _ _ _ (regLt w 0)) ?_
    intro b mb
    refine Sim.bind (mb.access _ _ _ _ (regLt w 10)) ?_
    intro c mc
    split
    · exact mc.sim
    · refine Rel.sim (mc.base _ ?_)
      exact (Agree.constant _ (Nat.mod_lt _ (by decide))).norm
  · simp only [DeployDalekFlow.double,guard,valid,↓reduceIte]
    exact Sim.empty _ _

#print axioms rangeOfSame
#print axioms Rel.sameLoad
#print axioms Rel.sameSlice
#print axioms Rel.readAccess
#print axioms Rel.writeAccess
#print axioms Rel.access
#print axioms regLt
#print axioms Rel.single
#print axioms Rel.double
end Fastpq.Security.DeployDalekFlow
