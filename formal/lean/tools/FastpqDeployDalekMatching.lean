import FastpqDeployDalekExtension
import FastpqDeployDalekCalls

/-! Extending initialization in the machine's private memory leaves
the register files, flags and success bit unchanged. The relation is
directed because initializing more bytes can make a failed load succeed. -/
namespace Fastpq.Security.DeployDalekExtension
open DeployDalekMachine (State)
open DeployDalekCalls (preserved)

structure Match (s t : State) : Prop where
  g : s.g = t.g
  q : s.q = t.q
  c : s.c = t.c
  z : s.z = t.z
  ok : s.ok = t.ok
  mem : Ext s.mem t.mem

variable {s t u : State}

theorem Match.refl (s : State) : Match s s := ⟨rfl,rfl,rfl,rfl,rfl,Ext.refl _⟩

theorem Match.trans (a : Match s t) (b : Match t u) : Match s u :=
  ⟨a.g.trans b.g,a.q.trans b.q,a.c.trans b.c,a.z.trans b.z,a.ok.trans b.ok,a.mem.trans b.mem⟩

theorem Match.raw (h : Match s t) (i : Nat) : s.raw i = t.raw i := by
  simp only [State.raw,h.g]

theorem Match.x (h : Match s t) (i : Nat) : s.x i = t.x i := by
  simp only [State.x,h.raw]

theorem Match.sp (h : Match s t) : s.sp = t.sp := h.raw 31

theorem Match.v (h : Match s t) (i : Nat) : s.v i = t.v i := by
  simp only [State.v,h.q]

theorem Match.base (h : Match s t) (i x : Nat) : Match (s.base i x) (t.base i x) :=
  ⟨by simp only [State.base,h.g],h.q,h.c,h.z,h.ok,h.mem⟩

theorem Match.put (h : Match s t) (i x : Nat) : Match (s.put i x) (t.put i x) := by
  unfold State.put
  split
  · exact h
  · exact h.base _ _

theorem Match.vec (h : Match s t) (i x : Nat) : Match (s.vec i x) (t.vec i x) :=
  ⟨h.g,by simp only [State.vec,h.q],h.c,h.z,h.ok,h.mem⟩

theorem Match.flags (h : Match s t) (c z : Bool) :
    Match {s with c,z} {t with c,z} := ⟨h.g,h.q,rfl,rfl,h.ok,h.mem⟩

theorem Match.check (h : Match s t) (b : Bool) : Match (s.check b) (t.check b) :=
  ⟨h.g,h.q,h.c,h.z,by simp only [State.check,h.ok],h.mem⟩

theorem Match.preserved {v : State} (a : Match s t) (b : Match u v) :
    preserved s u = preserved t v := by
  simp only [DeployDalekCalls.preserved,a.sp,b.sp,a.x,b.x]

#print axioms Match.put
#print axioms Match.check
#print axioms Match.preserved
end Fastpq.Security.DeployDalekExtension
