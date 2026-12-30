import FastpqDeployDalekSimulation

/-! Simulation of register operations. A change to a condition flag or
vector register has no effect on the checked addresses. The concrete
interpreter retains all flags and vector values. -/
namespace Fastpq.Security.DeployDalekSimulation
open DeployDalekDecode (Op reg)
open DeployDalekAbstract (A)
open DeployDalekMachine (State size page)
set_option maxRecDepth 18000
set_option maxHeartbeats 1200000

variable {a b : A} {σ τ : Env} {s t : State} {r : Option A}

theorem Sim.reuse (sim : Sim a σ r s) (g : t.g = s.g)
    (mem : t.mem = s.mem) (ok : t.ok = s.ok) : Sim a σ r t := by
  intro b hb
  obtain ⟨τ,e,m⟩ := sim hb
  exact ⟨τ,e,m.reuse g mem ok⟩

theorem putClock (a : A) (d x : Nat) : (a.put d x).clock = a.clock := by
  unfold A.put
  split
  · rfl
  · exact (fixed _ _ _).1

theorem Models.shifted (m : Models a σ s) (d n : Nat) (hn : n < 32) (f : Nat → Nat) :
    Sim a σ (if a.raw n < size then some (a.set d (f (a.raw n)%size)) else a.fresh d)
      (s.base d (f (s.raw n))) := by
  split
  · rename_i h
    rw [(m.regs n hn).known h]
    exact (m.base d _ _ (m.const _)).sim (fixed _ _ _).1
  · exact m.fresh _ _

theorem Models.orX (m : Models a σ s) (d n j : Nat) (hj : j < 32) :
    Sim a σ (if n = 31 then some (a.put d (a.x j)) else a.arbitrary d)
      (s.put d (s.x n ||| s.x j)) := by
  split
  · subst n
    have x := m.x j hj
    have eq : s.x 31 ||| s.x j = s.x j := Nat.zero_or _
    rw [eq]
    intro b
    exact (m.put d (a.x j) (s.x j) (by rw [Nat.mod_eq_of_lt x.2.1];exact x)).sim (putClock ..)
  · exact m.arbitrary _ _

theorem Models.address (m : Models a σ s) (pc w d : Nat) :
    Sim a σ (some (a.put d (page pc w))) (s.put d (page pc w)) := by
  have h : page pc w < size := Nat.mod_lt _ (by decide)
  have rep := m.const (page pc w)
  rw [Nat.mod_eq_of_lt h] at rep
  intro b
  exact (m.put d _ (page pc w) (by rw [Nat.mod_eq_of_lt h];exact rep)).sim (putClock ..)

theorem Models.preserved (m : Models a σ s) (mt : Models b τ t)
    (e : Ext σ a.clock τ b.clock) (h : DeployDalekAbstract.preserved a b = true) :
    DeployDalekCalls.preserved s t = true := by
  simp only [DeployDalekAbstract.preserved,Bool.and_eq_true,beq_iff_eq,
    decide_eq_true_eq,List.all_eq_true] at h
  obtain ⟨⟨⟨sp,lo⟩,align⟩,regs⟩ := h
  have left := m.sp.known lo
  have right := mt.sp.known (sp ▸ lo)
  simp only [DeployDalekCalls.preserved,Bool.and_eq_true,beq_iff_eq,List.all_eq_true]
  refine ⟨⟨left.symm.trans (sp.trans right),left ▸ align⟩,?_⟩
  intro i hi
  have ir := List.mem_range.mp hi
  have bound : 18 + i < 32 := by omega
  exact ((m.x _ bound).ext e).2.2.symm.trans
    ((congrArg (val τ) (regs i hi)).trans (mt.x _ bound).2.2)

def Calls (abs : DeployDalekAbstract.Calls) (real : DeployDalekCalls.Calls) :=
  ∀ {a σ s} pc, Models a σ s → Sim a σ (abs pc a) (real pc s)

theorem Calls.noneLeft : Calls DeployDalekAbstract.noneLeft DeployDalekCalls.noneLeft :=
  fun _ _ => Sim.empty _ _ _

variable {abs : DeployDalekAbstract.Calls} {real : DeployDalekCalls.Calls}

theorem Calls.returned (calls : Calls abs real) (m : Models a σ s) (pc : Nat) :
    Sim a σ (do
      let t ← abs pc a
      guard (DeployDalekAbstract.preserved a t)
      return t)
    ((real pc s).check (DeployDalekCalls.preserved s (real pc s))) := by
  intro b h
  cases hb : abs pc a with
  | none => simp [hb] at h
  | some c =>
    obtain ⟨τ,e,mt⟩ := calls pc m hb
    by_cases p : DeployDalekAbstract.preserved a c = true
    · simp [hb,p,guard] at h
      subst b
      exact ⟨τ,e,mt.checked (m.preserved mt e p)⟩
    · simp [hb,p,guard] at h
      cases h

theorem Calls.invoke (calls : Calls abs real) (m : Models a σ s) (pc w : Nat) :
    Sim a σ (DeployDalekAbstract.invoke abs pc w a) (DeployDalekCalls.invoke real pc w s) := by
  unfold DeployDalekAbstract.invoke DeployDalekCalls.invoke
  by_cases h : w >>> 26 == 37
  · simp only [h,↓reduceIte]
    intro hb
    obtain ⟨τ,e,mt⟩ := calls.returned (m.constPut 30 (pc+4)) (GuardControl.target pc w) hb
    rw [putClock] at e
    exact ⟨τ,e,mt⟩
  · simp only [h]
    exact calls.returned m _

#print axioms Models.shifted
#print axioms Models.preserved
#print axioms Calls.invoke
end Fastpq.Security.DeployDalekSimulation
