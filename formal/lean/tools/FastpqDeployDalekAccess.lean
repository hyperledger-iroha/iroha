import FastpqDeployDalekSimulation

/-! Memory simulation for the deployed Dalek checker. A successful
abstract read either recovers a named aligned spill, forgets the
new data value, or reads a vector without changing the scalar bank.
Partial and unaligned stores drop the names of all intersected cells. -/
namespace Fastpq.Security.DeployDalekSimulation
open DeployDalekAbstract (A unit span token written)
open DeployDalekMachine (State load size store)
open DeployDalekDecode (reg)
set_option maxRecDepth 20000
set_option maxHeartbeats 450000

variable {a : A} {σ : Env} {s : State}

theorem Models.readReady (m : Models a σ s) (p n : Nat)
    (ok : DeployDalekAbstract.ready a p n = true) : (load s.mem p n).2 = true := by
  apply (DeployDalekMemory.ready ..).mpr
  intro i hi
  unfold DeployDalekAbstract.ready at ok
  split at ok
  · rename_i high
    have miss : ¬p+i < s.mem.size := by rw [m.capacity];omega
    simp only [DeployDalekMachine.read,miss,↓reduceIte]
    exact List.all_eq_true.mp ok i (List.mem_range.mpr hi)
  · exact m.init _ (DeployDalekAbstract.covered _ _ _ (beq_iff_eq.mp ok) i hi)

theorem Models.readAccess (m : Models a σ s) (p n i : Nat)
    (ok : DeployDalekAbstract.ready a p n = true) :
    Sim a σ (DeployDalekAbstract.fetch a p n i) (DeployDalekMachine.access s true p n i) := by
  have c := m.checked (m.readReady p n ok)
  simp only [DeployDalekAbstract.fetch,DeployDalekMachine.access,↓reduceIte]
  intro u eq
  split at eq
  · split
    · cases eq
      exact ⟨σ,Ext.id _ _,c.reuse rfl rfl rfl⟩
    · contradiction
  · rename_i h16
    simp only [h16,↓reduceIte]
    split at eq
    · rename_i h
      obtain ⟨_,hn,hp,hj⟩ := h
      have pos : p/8*8 = p := by omega
      have d := (m.slots _ hj).1
      rw [pos] at d
      subst n
      refine Models.sim ?_ ?_ eq
      · exact c.put _ _ _ (by rw [Nat.mod_eq_of_lt d.2.1];exact d)
      · unfold A.put;split
        · rfl
        · exact (fixed a i _).1
    · exact c.arbitrary i (load s.mem p n).1 eq

theorem Models.tokenBound (m : Models a σ s) (p n i : Nat) (hi : i < 32) :
    token a p n i < unit^(span p n) := by
  unfold token
  split
  · rename_i h
    have eq : span p n = 1 := by unfold span;omega
    rw [eq,Nat.pow_one]
    have d := (m.x i hi).1
    have := m.upper
    omega
  · exact Nat.pow_pos (by decide)

/-- Separation is tested against the full eight-byte cell, in bytes.
All covered cells lose their old names. The only nonzero replacement
is the token of a single aligned eight-byte scalar store. -/
theorem Models.cell (m : Models a σ s) (p n i j : Nat) (hi : i < 32) :
    DeployDalekAbstract.slot (written a p n i).cells j =
      if j*8+8 ≤ p ∨ p+n ≤ j*8 then DeployDalekAbstract.slot a.cells j else token a p n i := by
  have eq : (j < p/8 ∨ p/8+span p n ≤ j) ↔ (j*8+8 ≤ p ∨ p+n ≤ j*8) := by
    unfold span;omega
  simp only [written,DeployDalekAbstract.slot_patch _ _ _ _ _ (m.tokenBound p n i hi),eq]
  split
  · rfl
  · rename_i hit
    by_cases full : n = 8 ∧ p%8 = 0
    · have z : j-p/8 = 0 := by omega
      rw [z,DeployDalekAbstract.slot,Nat.pow_zero,Nat.div_one]
      have b := m.tokenBound p n i hi
      rw [show span p n = 1 by unfold span;omega,Nat.pow_one] at b
      exact Nat.mod_eq_of_lt b
    · simp only [token,full,↓reduceIte,DeployDalekAbstract.slot,Nat.zero_div,Nat.zero_mod]

theorem Models.record (m : Models a σ s) (p n i : Nat) (hi : i < 32)
    (fit : p+n ≤ s.mem.size) :
    let v := if n = 16 then s.v i else s.x i
    ∀ j, DeployDalekAbstract.slot (written a p n i).cells j ≠ 0 →
      Den σ a.clock (DeployDalekAbstract.slot (written a p n i).cells j-1)
        (load (store s.mem p n v) (j*8) 8).1 ∧
      (load (store s.mem p n v) (j*8) 8).2 = true := by
  intro v j h
  rw [m.cell _ _ _ _ hi] at h ⊢
  by_cases old : j*8+8 ≤ p ∨ p+n ≤ j*8
  · simp only [old,↓reduceIte,DeployDalekMemory.outside _ _ _ _ _ _ old] at h ⊢
    exact m.slots j h
  · simp only [old,↓reduceIte,token] at h ⊢
    split at h
    · rename_i full
      have pos : j*8 = p := by omega
      have eq : v = s.x i := by simp only [v,full.1,show ¬(8:Nat) = 16 by decide,↓reduceIte]
      have d := m.x i hi
      have room : p+8 ≤ s.mem.size := by omega
      simp only [full,pos,eq]
      rw [DeployDalekMemory.loaded _ _ _ room d.2.1]
      exact ⟨d,(DeployDalekMemory.ready ..).mpr (DeployDalekMemory.stored _ _ _ _ room)⟩
    · contradiction

theorem Models.writeAccess (m : Models a σ s) (p n i : Nat) (hi : i < 32)
    (fit : p+n ≤ s.mem.size) :
    Models (written a p n i) σ (DeployDalekMachine.access s false p n i) := by
  let x := if n = 16 then s.v i else s.x i
  refine ⟨m.lower,m.upper,?_,m.width,?_,m.regs,?_,m.record p n i hi fit⟩
  · simp only [DeployDalekMachine.access,Bool.false_eq_true,m.ok,fit,decide_true,Bool.and_self,↓reduceIte]
  · exact (DeployDalekMemory.storeSize s.mem p n x).trans m.capacity
  · intro k h
    simp only [written,DeployDalekAbstract.mark,Bool.or_eq_true,decide_eq_true_eq] at h
    change (DeployDalekMachine.read (store s.mem p n x) k).isSome = true
    by_cases hit : p ≤ k ∧ k < p+n
    · have ok := DeployDalekMemory.stored _ _ _ x fit (k-p) (by omega)
      rw [Nat.add_sub_of_le hit.1] at ok
      exact ok
    · rw [DeployDalekMemory.kept _ _ _ _ _ (by omega)]
      exact m.init k (h.resolve_right hit)

theorem Models.access (m : Models a σ s) (ld : Bool) (p n i : Nat) (hi : i < 32) :
    Sim a σ (DeployDalekAbstract.access a ld p n i) (DeployDalekMachine.access s ld p n i) := by
  cases ld with
  | false =>
    simp only [DeployDalekAbstract.access,Bool.false_eq_true,↓reduceIte]
    split
    · rename_i h
      exact (m.writeAccess p n i hi (by rw [m.capacity];exact h.1)).sim rfl
    · exact Sim.empty _ _ _
  | true =>
    simp only [DeployDalekAbstract.access,↓reduceIte]
    split
    · exact m.readAccess _ _ _ (by assumption)
    · exact Sim.empty _ _ _

private theorem regLt (w shift : Nat) : reg w shift < 32 := Nat.mod_lt _ (by decide)

theorem Models.single (m : Models a σ s) (w width : Nat) (unscaled : Bool) :
    Sim a σ (DeployDalekAbstract.single a w width unscaled)
      (DeployDalekMachine.single s w width unscaled) := by
  simp only [DeployDalekAbstract.single,DeployDalekMachine.single]
  split
  · rename_i h
    rw [(m.regs _ (regLt w 5)).known h]
    exact m.access _ _ _ _ (regLt ..)
  · exact Sim.empty _ _ _

theorem Models.double (m : Models a σ s) (w width : Nat) :
    Sim a σ (DeployDalekAbstract.double a w width) (DeployDalekMachine.double s w width) := by
  by_cases valid : a.raw (reg w 5) < size
  · have same := (m.regs _ (regLt w 5)).known valid
    simp only [DeployDalekAbstract.double,DeployDalekMachine.double,guard,valid,↓reduceIte,
      pure_bind]
    rw [same]
    apply Sim.bind (m.access _ _ _ _ (regLt w 0))
    intro b τ _ n
    apply Sim.bind (n.access _ _ _ _ (regLt w 10))
    intro c ρ _ l
    split
    · exact l.same
    · refine Models.sim (l.base _ _ _ ?_) (fixed ..).1
      rw [Nat.mod_mod]
      exact l.const _
  · simp only [DeployDalekAbstract.double,guard,valid,↓reduceIte]
    exact Sim.empty _ _ _

#print axioms Models.readReady
#print axioms Models.readAccess
#print axioms Models.tokenBound
#print axioms Models.cell
#print axioms Models.record
#print axioms Models.writeAccess
#print axioms Models.access
#print axioms regLt
#print axioms Models.single
#print axioms Models.double
end Fastpq.Security.DeployDalekSimulation
