import FastpqDeployDalekCopyTrace

/-! Validate words 34–51. A nonzero tag has already selected this
path. The branch-and-link statement covers the callee entry state.
The canonicality routine itself runs after this boundary. -/
namespace Fastpq.Security.DeployDalekCopy
open DeployDalekMachine (State size load write)
open DeployDalekMemory (ready)
open DeployDalekCalls (top payload)
open DeployDalekReturn (sized other changed)
open DeployWords (validate validateEntry canonicalEntry)
set_option maxHeartbeats 400000
set_option maxRecDepth 16000

def Bounded (s : State) := ∀ i, i < 32 → s.raw i < size

theorem Bounded.base {s : State} (h : Bounded s) (j k : Nat) : Bounded (s.base j k) := by
  intro i hi
  by_cases eq : j = i
  · subst i
    by_cases fit : j < s.g.size
    · rw [changed _ _ _ fit];exact Nat.mod_lt _ (by decide)
    · simp only [State.raw,State.base,Array.getElem?_setIfInBounds_self,fit,↓reduceIte]
      decide
  · rw [other _ _ _ _ eq]
    exact h i hi

theorem Bounded.put {s : State} (h : Bounded s) (j k : Nat) : Bounded (s.put j k) := by
  unfold State.put
  split
  · exact h
  · exact h.base j k

structure Info (s t : State) : Prop where
  ok : t.ok = true
  sp : t.sp = top
  g : t.g.size = 32
  q : t.q.size = 32
  mem : t.mem = write s.mem top (payload s)
  x0 : t.x 0 = s.x 19%size
  x8 : t.x 8 = top+168
  same : ∀ i, i ≠ 0 → i ≠ 8 → t.raw i = s.raw i
  c : t.c = s.c
  z : t.z = s.z
  bounded : Bounded s → Bounded t

structure Entry (s t : State) : Prop where
  ok : t.ok = true
  sp : t.sp = top
  g : t.g.size = 32
  q : t.q.size = 32
  mem : t.mem = write s.mem top (payload s)
  x0 : t.x 0 = s.x 19%size
  x8 : t.x 8 = top+168
  lr : t.x 30 = validateEntry+4*52
  same : ∀ i, i ≠ 0 → i ≠ 8 → i ≠ 30 → t.raw i = s.raw i
  c : t.c = s.c
  z : t.z = s.z
  bounded : Bounded s → Bounded t

def entered (s : State) := (run s).put 30 (validateEntry+4*52)

theorem callWord : DeployDalekDecode.decode validate[51]! = .bl ∧
    validate[51]! >>> 26 = 37 ∧
    GuardControl.target (validateEntry+4*51) validate[51]! = canonicalEntry := ⟨rfl,rfl,rfl⟩

theorem issue (s : State) :
    let pc := validateEntry+4*51
    (if validate[51]! >>> 26 == 37 then (run s).put 30 (pc+4) else run s) = entered s := by
  simp only [callWord.2.1,beq_self_eq_true,↓reduceIte,entered]

theorem full {s t : State} (a : Source s) (h : Trace s t (rows.foldl record {})) :
    Info s (argument t) := by
  have count : t.g.size = 32 := by rw [h.g,prepared,sized,a.g]
  have same (i : Nat) (hi : i ≠ 8) : t.raw i = s.raw i := by
    have eq : t.raw i = (prepared s).raw i := by rw [State.raw,h.g];rfl
    exact eq.trans (other _ _ _ _ (Ne.symm hi))
  refine ⟨h.ok,(other t 0 31 (t.x 19) (by decide)).trans h.sp,
    (sized t 0 (t.x 19)).trans count,h.q,h.material a,?_,?_,?_,h.c,h.z,?_⟩
  · exact (changed t 0 (t.x 19) (by omega)).trans
      (congrArg (· % size) (same 19 (by decide)))
  · exact (other t 0 8 (t.x 19) (by decide)).trans h.x8
  · exact fun i h₀ h₈ => (other t 0 i (t.x 19) (Ne.symm h₀)).trans (same i h₈)
  · intro h₀
    have ht : Bounded t := by
      have hp : Bounded (prepared s) := h₀.base _ _
      intro i hi
      rw [State.raw,h.g]
      exact hp i hi
    exact ht.put _ _

theorem copied (s : State) (ok : s.ok = true) (g : s.g.size = 32) (q : s.q.size = 32)
    (sp : s.sp = top) (m : s.mem.size = 2560)
    (loaded : (load s.mem (top+176) 160).2 = true) : Info s (run s) := by
  have src : Source s := ⟨ok,g,q,sp,m,(ready ..).mp loaded⟩
  rw [flow]
  exact full src (src.begin.execute src rows schedule.2.1)

theorem Info.link {s t : State} (h : Info s t) : Entry s (t.put 30 (validateEntry+4*52)) := by
  let k := validateEntry+4*52
  refine ⟨h.ok,(other t 30 31 k (by decide)).trans h.sp,(sized t 30 k).trans h.g,
    h.q,h.mem,(other t 30 0 k (by decide)).trans h.x0,(other t 30 8 k (by decide)).trans h.x8,
    ?_,?_,h.c,h.z,fun b => (h.bounded b).put 30 k⟩
  · exact (changed t 30 k (by rw [h.g];decide)).trans (Nat.mod_eq_of_lt (by decide))
  · exact fun i h₀ h₈ h₃₀ => (other _ _ _ _ (Ne.symm h₃₀)).trans (h.same i h₀ h₈)

theorem called (s : State) (ok : s.ok = true) (g : s.g.size = 32) (q : s.q.size = 32)
    (sp : s.sp = top) (m : s.mem.size = 2560)
    (loaded : (load s.mem (top+176) 160).2 = true) : Entry s (entered s) :=
  (copied s ok g q sp m loaded).link

#print axioms issue
#print axioms copied
#print axioms called
end Fastpq.Security.DeployDalekCopy
