import FastpqDeployDalekReturn
import FastpqDeployDalekMemory
import FastpqDeployDalekSlots

/-! Relate a checked register and memory description to the instruction
interpreter. An environment interprets data names by the actual values
written at execution time. Fresh names cannot change any previous value. -/
namespace Fastpq.Security.DeployDalekSimulation
open DeployDalekMachine (State Mem size load)
open DeployDalekAbstract (A slot unit)
set_option maxRecDepth 20000
set_option maxHeartbeats 550000

abbrev Env := Nat → Nat
def val (σ : Env) (u : Nat) := if u < size then u else σ u
def Den (σ : Env) (k u v : Nat) := u < k ∧ v < size ∧ val σ u = v

structure Ext (σ : Env) (k : Nat) (τ : Env) (j : Nat) : Prop where
  mono : k ≤ j
  same : ∀ u, u < k → τ u = σ u

def Init (bits : Nat) (mem : Mem) :=
  ∀ i, bits.testBit i = true → (DeployDalekMachine.read mem i).isSome = true

def Saved (σ : Env) (k cells : Nat) (mem : Mem) :=
  ∀ j, DeployDalekAbstract.slot cells j ≠ 0 →
    Den σ k (DeployDalekAbstract.slot cells j-1) (load mem (j*8) 8).1 ∧
    (load mem (j*8) 8).2 = true

structure Models (a : A) (σ : Env) (s : State) : Prop where
  lower : size ≤ a.clock
  upper : a.clock < unit
  ok : s.ok = true
  width : s.g.size = 32
  capacity : s.mem.size = 2560
  regs : ∀ i, i < 32 → Den σ a.clock (a.raw i) (s.raw i)
  init : Init a.bits s.mem
  slots : Saved σ a.clock a.cells s.mem

def Sim (a : A) (σ : Env) (b : Option A) (t : State) :=
  ∀ {u}, b = some u → ∃ τ, Ext σ a.clock τ u.clock ∧ Models u τ t

variable {σ τ ρ : Env} {k j l u v i : Nat} {a b c : A} {s t : State}

theorem Ext.id (σ : Env) (k : Nat) : Ext σ k σ k := ⟨Nat.le_refl _,fun _ _ => rfl⟩
theorem Ext.trans (x : Ext σ k τ j) (y : Ext τ j ρ l) : Ext σ k ρ l :=
  ⟨Nat.le_trans x.mono y.mono,fun n h => (y.same _ (Nat.lt_of_lt_of_le h x.mono)).trans
    (x.same n h)⟩

theorem Den.ext (d : Den σ k u v) (e : Ext σ k τ j) : Den τ j u v := by
  refine ⟨Nat.lt_of_lt_of_le d.1 e.mono,d.2.1,?_⟩
  rw [val,e.same _ d.1]
  exact d.2.2

theorem Den.known (d : Den σ k u v) (h : u < size) : u = v := by
  simpa only [val,h,↓reduceIte] using d.2.2

theorem Sim.bind {r : Option A} {f : A → Option A} (x : Sim a σ r s)
    (y : ∀ {b τ}, Ext σ a.clock τ b.clock → Models b τ s → Sim b τ (f b) t) :
    Sim a σ (r.bind f) t := by
  intro c h
  obtain ⟨b,hb,hc⟩ := Option.bind_eq_some_iff.mp h
  obtain ⟨τ,e,m⟩ := x hb
  obtain ⟨ρ,e',m'⟩ := y e m hc
  exact ⟨ρ,e.trans e',m'⟩

theorem Sim.empty (a : A) (σ : Env) (t : State) : Sim a σ none t :=
  fun h => by cases h

theorem Models.sim (m : Models b σ t) (clk : b.clock = a.clock) : Sim a σ (some b) t := by
  intro u h
  cases h
  exact ⟨σ,clk.symm ▸ Ext.id _ _,m⟩

theorem Models.same (m : Models a σ s) : Sim a σ (some a) s := m.sim rfl

theorem Models.reuse (m : Models a σ s) (g : t.g = s.g)
    (mem : t.mem = s.mem) (ok : t.ok = s.ok) : Models a σ t := by
  refine ⟨m.lower,m.upper,ok.trans m.ok,by rw [g,m.width],by rw [mem,m.capacity],?_,?_,?_⟩
  · intro i h
    rw [State.raw,g]
    exact m.regs i h
  · rw [mem];exact m.init
  · rw [mem];exact m.slots

theorem Models.checked (m : Models a σ s) {b : Bool} (ok : b = true) :
    Models a σ (s.check b) :=
  m.reuse rfl rfl (by simp [State.check,ok])

theorem Models.const (m : Models a σ s) (v : Nat) :
    Den σ a.clock (v%size) (v%size) := by
  have lt := Nat.mod_lt v (show 0 < size by decide)
  exact ⟨Nat.lt_of_lt_of_le lt m.lower,lt,by simp only [val,lt,↓reduceIte]⟩

theorem Models.x (m : Models a σ s) (i : Nat) (h : i < 32) :
    Den σ a.clock (a.x i) (s.x i) := by
  by_cases e : i = 31
  · subst i;exact m.const 0
  · simp only [A.x,State.x,e,↓reduceIte];exact m.regs i h

theorem Models.sp (m : Models a σ s) : Den σ a.clock a.sp s.sp :=
  m.regs 31 (by decide)

theorem assigned (a : A) (d x i : Nat) (h : x < unit) :
    (a.set d x).raw i = if d = i then x else a.raw i := by
  unfold A.set A.raw
  exact DeployDalekAbstract.slot_set a.regs d x i h

theorem Models.assignedDen (m : Models a σ s) (d x v : Nat)
    (rep : Den σ a.clock x (v%size)) (i : Nat) (h : i < 32) :
    Den σ a.clock ((a.set d x).raw i) ((s.base d v).raw i) := by
  rw [assigned _ _ _ _ (Nat.lt_trans rep.1 m.upper)]
  split
  · subst d
    rw [DeployDalekReturn.changed s i v (by rw [m.width];exact h)]
    exact rep
  · rename_i ne
    rw [DeployDalekReturn.other s d i v ne]
    exact m.regs _ h

theorem Models.rebind (m : Models a σ s) (clk : b.clock = a.clock)
    (bits : b.bits = a.bits) (cells : b.cells = a.cells)
    (ok : t.ok = s.ok) (width : t.g.size = s.g.size) (mem : t.mem = s.mem)
    (regs : ∀ i, i < 32 → Den σ a.clock (b.raw i) (t.raw i)) : Models b σ t := by
  constructor
  · rw [clk];exact m.lower
  · rw [clk];exact m.upper
  · exact ok.trans m.ok
  · exact width.trans m.width
  · rw [mem];exact m.capacity
  · rw [clk];exact regs
  · rw [bits,mem];exact m.init
  · rw [clk,cells,mem];exact m.slots

theorem setSame (a : A) (r : Nat) : ({ a with regs := r } : A).clock = a.clock ∧
    ({ a with regs := r } : A).bits = a.bits ∧
    ({ a with regs := r } : A).cells = a.cells := ⟨rfl,rfl,rfl⟩

theorem fixed (a : A) (d x : Nat) : (a.set d x).clock = a.clock ∧
    (a.set d x).bits = a.bits ∧ (a.set d x).cells = a.cells :=
  setSame a (DeployDalekAbstract.patch a.regs d 1 x)

theorem Models.base (m : Models a σ s) (d x v : Nat)
    (rep : Den σ a.clock x (v%size)) :
    Models (a.set d x) σ (s.base d v) := by
  have f := fixed a d x
  exact m.rebind f.1 f.2.1 f.2.2 rfl (DeployDalekReturn.sized s d v) rfl (m.assignedDen d x v rep)
theorem Models.put (m : Models a σ s) (d x v : Nat)
    (rep : Den σ a.clock x (v%size)) :
    Models (a.put d x) σ (s.put d v) := by
  unfold A.put State.put
  split
  · exact m
  · exact m.base _ _ _ rep

theorem Models.constPut (m : Models a σ s) (d v : Nat) :
    Models (a.put d (v%size)) σ (s.put d v) := m.put _ _ _ (m.const v)

theorem Models.extend (m : Models a σ s) (e : Ext σ a.clock τ k) (hi : k < unit) :
    Models {a with clock := k} τ s := by
  refine ⟨Nat.le_trans m.lower e.mono,hi,m.ok,m.width,m.capacity,
      fun i h => (m.regs i h).ext e,m.init,?_⟩
  intro j h
  exact ⟨(m.slots j h).1.ext e,(m.slots j h).2⟩

theorem Models.fresh (m : Models a σ s) (i v : Nat) :
    Sim a σ (a.fresh i) (s.base i v) := by
  unfold A.fresh
  split
  · rename_i hi
    intro b hb
    cases hb
    let τ : Env := fun j => if j = a.clock then v%size else σ j
    have ext : Ext σ a.clock τ (a.clock+1) :=
      ⟨by omega,fun _ h => by simp only [τ,Nat.ne_of_lt h,↓reduceIte]⟩
    have rep : Den τ (a.clock+1) a.clock (v%size) := by
      have lo := m.lower
      exact ⟨by omega,Nat.mod_lt _ (by decide),by
        simp only [val,show ¬a.clock < size by omega,τ,↓reduceIte]⟩
    exact ⟨τ,ext,(m.extend ext hi).base _ _ _ rep⟩
  · exact Sim.empty _ _ _

theorem Models.arbitrary (m : Models a σ s) (i v : Nat) :
    Sim a σ (a.arbitrary i) (s.put i v) := by
  unfold A.arbitrary State.put
  split
  · exact m.same
  · exact m.fresh _ _

#print axioms Sim.bind
#print axioms Models.base
#print axioms Models.arbitrary
end Fastpq.Security.DeployDalekSimulation
