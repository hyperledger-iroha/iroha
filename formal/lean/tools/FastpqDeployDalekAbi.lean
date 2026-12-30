import FastpqDeployDalekAbiPaths
import FastpqDeployDalekCompletion

/-! Decompression and small-order inspection from arbitrary normalized
entry states. Only the ABI argument locations, machine word widths and
validity of the supplied input range are fixed. The stack may already
contain data and X30 need not be a particular link address. -/
namespace Fastpq.Security.DeployDalekAbi
open DeployDalekAbstract (A mask)
open DeployDalekMachine (State Mem size)
open DeployDalekMemory (Ready)
open DeployDalekSimulation (Models Sim Ext Env Den Init Saved assigned Complete found)
open DeployDalekCalls (top)
set_option maxRecDepth 22000
set_option maxHeartbeats 600000

structure Running (s : State) : Prop where
  width : s.g.size = 32
  regs : ∀ i, i < 32 → s.raw i < size
  ok : s.ok = true
  capacity : s.mem.size = 2560

structure Entry (s : State) : Prop where
  width : s.g.size = 32
  regs : ∀ i, i < 32 → s.raw i < size
  ok : s.ok = true
  capacity : s.mem.size = 2560
  sp : s.sp = top

structure Key (s : State) : Prop extends Entry s where
  ptr : s.x 0 = top+336
  out : s.x 8 = top+168
  ready : Ready s.mem (top+336) 32

structure Point (s : State) : Prop extends Entry s where
  ptr : s.x 0 = top
  ready : Ready s.mem top 160

structure Decompressed (s t u : State) : Prop where
  started : Running t
  ended : Entry u
  complete : Complete s u

structure Inspection (s t u : State) : Prop where
  compared : Running t
  position : t.sp = 1440
  ended : Entry u
  preserved : DeployDalekCalls.preserved s u = true
  bit : u.x 0 ≤ 1
  result : DeployDalekCalls.inspect s t = some (u.x 0).toUInt32

def environment (s : State) : Env := fun j => s.raw (j-size)

private theorem memory {m : Mem} {p n : Nat} (r : Ready m p n) : Init (mask p n) m := by
  intro i hi
  rw [DeployDalekAbstract.marked,decide_eq_true_eq] at hi
  have d := r (i-p) (by omega)
  rw [Nat.add_sub_of_le hi.1] at d
  exact d

private theorem blank (s : State) (m : Mem) : Saved (environment s) (size+32) 0 m := by
  intro i h
  exact False.elim (h (by simp only [DeployDalekAbstract.slot,Nat.zero_div,Nat.zero_mod]))

variable {s t u : State} {a b : A} {σ τ : Env}

theorem registers (h : Entry s) (p n : Nat) (r : Ready s.mem p n) :
    Models (incoming p n) (environment s) s := by
  refine ⟨show size ≤ size+32 by omega,show size+32 < DeployDalekAbstract.unit by decide,
    h.ok,h.width,h.capacity,?_,memory r,blank _ _⟩
  intro i hi
  change Den _ (size+32) (DeployDalekAbstract.slot names i) _
  rw [named i hi]
  refine ⟨by omega,h.regs _ hi,?_⟩
  simp only [DeployDalekSimulation.val,show ¬size+i < size by omega,↓reduceIte,
    environment,Nat.add_sub_cancel_left]

private theorem fixed (m : Models a σ s) (d v : Nat) (hd : d < 32) (eq : s.raw d = v) :
    Models (a.set d v) σ s := by
  have small : v < size := eq ▸ (m.regs d hd).2.1
  have f := DeployDalekSimulation.fixed a d v
  refine m.rebind f.1 f.2.1 f.2.2 rfl rfl rfl ?_
  intro i hi
  rw [assigned _ _ _ _ (Nat.lt_trans small (show size < DeployDalekAbstract.unit by decide))]
  split
  · subst i
    rw [eq]
    have den := m.const v
    rw [Nat.mod_eq_of_lt small] at den
    exact den
  · exact m.regs i hi

theorem initialized (h : Entry s) (p n : Nat) (r : Ready s.mem p n)
    (ptr : s.x 0 = p) : Models (frame p n) (environment s) s :=
  fixed (fixed (registers h p n r) 31 top (by decide) h.sp) 0 p (by decide) ptr

theorem key (h : Key s) : Models keyFrame (environment s) s :=
  fixed (initialized h.toEntry _ _ h.ready h.ptr) 8 _ (by decide) h.out

theorem point (h : Point s) : Models pointFrame (environment s) s :=
  initialized h.toEntry _ _ h.ready h.ptr

private theorem run (m : Models a σ t) : Running t :=
  ⟨m.width,fun i hi => (m.regs i hi).2.1,m.ok,m.capacity⟩

private theorem restored (h : Entry s) (m : Models a σ t)
    (pr : DeployDalekCalls.preserved s t = true) : Entry t := by
  have sp : s.sp = t.sp := beq_iff_eq.mp (Bool.and_eq_true_iff.mp
    (Bool.and_eq_true_iff.mp pr).1).1
  exact ⟨m.width,fun i hi => (m.regs i hi).2.1,m.ok,m.capacity,sp.symm.trans h.sp⟩

theorem started (h : Key s) :
    Sim keyFrame (environment s) start (DeployDalekCalls.start s) :=
  DeployDalekSimulation.Calls.curve.block (key h) _ _

theorem comparing (h : Point s) :
    Sim pointFrame (environment s) compareXY (DeployDalekCalls.compareXY s) :=
  DeployDalekSimulation.Calls.fields.block (point h) _ _

private theorem ended (m : Models a σ t) (frame : Models keyFrame τ s)
    (e : Ext τ keyFrame.clock σ a.clock) (ok : Bool) (out : outcome ok a = true) :
    Complete s t := by
  obtain ⟨x,payload⟩ := Bool.and_eq_true_iff.mp out
  obtain ⟨pr,tag⟩ := Bool.and_eq_true_iff.mp x
  have kept := frame.preserved m e pr
  cases ok with
  | false =>
    have opt := m.tag 0 (by decide) (beq_iff_eq.mp tag)
    exact ⟨m.capacity,m.ok,kept,opt.1,Or.inl opt.2⟩
  | true =>
    have opt := m.tag 1 (by decide) (beq_iff_eq.mp tag)
    exact ⟨m.capacity,m.ok,kept,opt.1,Or.inr ⟨opt.2,m.readReady _ _ payload⟩⟩

theorem decompress (h : Key s) :
    Decompressed s (DeployDalekCalls.start s)
      (DeployDalekCalls.finish (DeployDalekCalls.start s)) := by
  obtain ⟨a,ha,exits⟩ := found (Bool.and_eq_true_iff.mp universal).1
  obtain ⟨σ,e,m⟩ := started h ha
  let ok := DeployDalekSimulation.taken (DeployDalekCalls.start s)
  have mem : ok ∈ [false,true] := by cases ok <;> simp
  obtain ⟨b,hb,out⟩ := found (List.all_eq_true.mp exits ok mem)
  obtain ⟨τ,e',m'⟩ := m.finish hb
  have done := ended m' (key h) (e.trans e') ok out
  exact ⟨run m,restored h.toEntry m' done.preserved,done⟩

theorem complete (h : Key s) :
    Complete s (DeployDalekCalls.finish (DeployDalekCalls.start s)) :=
  (decompress h).complete

private theorem inspected (h : Entry s) (m : Models a σ t)
    (frame : Models pointFrame τ s)
    (e : Ext τ pointFrame.clock σ a.clock) (check : compared a = true) :
    Inspection s t (DeployDalekCalls.conclude t) := by
  obtain ⟨sp,exit⟩ := Bool.and_eq_true_iff.mp check
  obtain ⟨b,hb,pr⟩ := found exit
  obtain ⟨ρ,e',mt⟩ := m.conclude hb
  have kept := frame.preserved mt (e.trans e') pr
  have eq : a.sp = 1440 := beq_iff_eq.mp sp
  have stack := m.sp.known (by rw [eq];decide)
  have pos := stack.symm.trans eq
  have bit := DeployDalekSimulation.selection t
  refine ⟨run m,pos,restored h mt kept,kept,bit,?_⟩
  simp only [DeployDalekCalls.inspect,m.width,m.capacity,pos,mt.ok,kept,bit,and_self,↓reduceIte]

theorem small (h : Point s) :
    Inspection s (DeployDalekCalls.compareXY s)
      (DeployDalekCalls.conclude (DeployDalekCalls.compareXY s)) := by
  obtain ⟨a,ha,exit⟩ := found (Bool.and_eq_true_iff.mp universal).2
  obtain ⟨σ,e,m⟩ := comparing h ha
  exact inspected h.toEntry m (point h) e exit

theorem inspect (h : Point s) :
    ∃ b, DeployDalekCalls.inspect s (DeployDalekCalls.compareXY s) = some b :=
  ⟨_,(small h).result⟩

#print axioms registers
#print axioms initialized
#print axioms key
#print axioms point
#print axioms started
#print axioms comparing
#print axioms decompress
#print axioms complete
#print axioms small
#print axioms inspect
end Fastpq.Security.DeployDalekAbi
