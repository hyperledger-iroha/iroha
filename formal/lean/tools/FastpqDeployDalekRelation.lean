import FastpqDeployDalekSpills
import FastpqDeployDalekReturn

/-! A label gives a relation between values at the two executions.
The relation ignores the status field. Separate single-execution
proofs establish all status checks on the admissible inputs. -/
namespace Fastpq.Security.DeployDalekFlow
open DeployDalekDecode (Op decode reg)
open DeployDalekMachine (State size half page sext)
open DeployDalekAbstract (mask field patch unit)
open DeployDalekWords
open DeployDalekCalls (top)
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
set_option maxRecDepth 35000
set_option maxHeartbeats 3000000

variable {a b : T} {s t u v : State} {x y z i : Nat}

open DeployDalekReturn (other sized changed)

structure Agree (code x y : Nat) : Prop where
  bound : code < unit
  eq : code ≠ 0 → x = y
  known : 2 ≤ code → x = code-2 ∧ y = code-2 ∧ code-2 < size

theorem Agree.free (x y : Nat) : Agree 0 x y :=
  ⟨by decide,by simp,by simp⟩

theorem Agree.constant (x : Nat) (h : x < size) : Agree (x+2) x x := by
  have := (show size + 2 < unit by decide)
  exact ⟨by omega,fun _ => rfl,fun _ => by omega⟩

theorem Agree.labelled (c : Bool) (h : c = true → x = y) : Agree (label c) x y := by
  cases c
  · exact free x y
  · exact ⟨by decide,fun _ => h rfl,fun h => by contradiction⟩

theorem Agree.norm (r : Agree z x y) : Agree z (x%size) (y%size) := by
  refine ⟨r.bound,fun nz => congrArg (·%size) (r.eq nz),?_⟩
  intro k
  obtain ⟨l,e,lt⟩ := r.known k
  rw [l,e,Nat.mod_eq_of_lt lt]
  exact ⟨rfl,rfl,lt⟩

structure Rel (a : T) (s t : State) : Prop where
  sg : s.g.size = 32
  tg : t.g.size = 32
  sq : s.q.size = 32
  tq : t.q.size = 32
  regs : ∀ i, i < 32 → Agree (a.raw i) (s.raw i) (t.raw i)
  vecs : ∀ i, i < 32 → a.v i = true → s.v i = t.v i
  flags : a.flags = true → s.c = t.c ∧ s.z = t.z
  mem : Equal a.bits s.mem t.mem
  cells : Pointers a.cells s.mem t.mem

def Sim (r : Option T) (s t : State) := ∀ b, r = some b → Rel b s t

theorem Sim.bind {r : Option T} {f : T → Option T} (m : Sim r s t)
    (n : ∀ b, Rel b s t → Sim (f b) u v) : Sim (r.bind f) u v := by
  intro c hc
  obtain ⟨d,hd,he⟩ := Option.bind_eq_some_iff.mp hc
  exact n d (m d hd) c he

theorem Sim.empty (s t : State) : Sim none s t := fun _ h => by cases h
theorem Rel.sim (m : Rel a s t) : Sim (some a) s t := by
  intro b e
  cases e
  exact m

theorem Rel.checked (m : Rel a s t) (p q : Bool) : Rel a (s.check p) (t.check q) :=
  ⟨m.sg,m.tg,m.sq,m.tq,m.regs,m.vecs,m.flags,m.mem,m.cells⟩

theorem Rel.scalar (m : Rel a s t) (i : Nat) (hi : i < 32) :
    Agree (a.x i) (s.x i) (t.x i) := by
  by_cases h : i = 31
  · subst i;exact Agree.constant 0 (by decide)
  · simp only [T.x,State.x,h,↓reduceIte];exact m.regs i hi

theorem Rel.clean (m : Rel a s t) (i : Nat) (hi : i < 32) (ok : a.r i = true) :
    s.x i = t.x i := (m.scalar i hi).eq (by simpa only [T.r,bne_iff_ne] using ok)

theorem assigned (a : T) (d x i : Nat) (h : x < unit) :
    (a.set d x).raw i = if d = i then x else a.raw i :=
  DeployDalekAbstract.slot_set _ _ _ _ h

theorem Rel.gather (m : Rel a s t) (d x y k : Nat)
    (r : ∀ i, i < 32 → Agree (DeployDalekAbstract.slot k i) ((s.base d x).raw i) ((t.base d y).raw i)) :
    Rel {a with g := k} (s.base d x) (t.base d y) :=
  ⟨(sized ..).trans m.sg,(sized ..).trans m.tg,m.sq,m.tq,r,m.vecs,m.flags,m.mem,m.cells⟩

theorem Rel.base (m : Rel a s t) (d : Nat) (eq : Agree z (x%size) (y%size)) :
    Rel (a.set d z) (s.base d x) (t.base d y) := by
  refine m.gather d x y (patch a.g d 1 z) ?_
  intro i hi
  rw [DeployDalekAbstract.slot_set _ _ _ _ eq.bound]
  split
  · subst d
    rw [changed s i _ (by rw [m.sg];exact hi),changed t i _ (by rw [m.tg];exact hi)]
    exact eq
  · rename_i ne
    rw [other _ _ _ _ ne,other _ _ _ _ ne]
    exact m.regs i hi

theorem Rel.put (m : Rel a s t) (d : Nat) (eq : Agree z (x%size) (y%size)) :
    Rel (a.put d z) (s.put d x) (t.put d y) := by
  unfold T.put State.put
  split
  · exact m
  · exact m.base _ eq

theorem Rel.data (m : Rel a s t) (d : Nat) (c : Bool) (eq : c = true → x = y) :
    Rel (a.data d c) (s.put d x) (t.put d y) :=
  m.put d (Agree.labelled c eq).norm

theorem Rel.constPut (m : Rel a s t) (d val : Nat) :
    Rel (a.put d (val%size+2)) (s.put d val) (t.put d val) :=
  m.put d (Agree.constant _ (Nat.mod_lt _ (by decide)))

theorem Rel.shift (m : Rel a s t) (d n : Nat) (lt : n < 32) (f : Nat → Nat) :
    Rel (a.shift d n f) (s.base d (f (s.raw n))) (t.base d (f (t.raw n))) := by
  apply m.base
  have rep := m.regs n lt
  split
  · rename_i h
    obtain ⟨l,r,_⟩ := rep.known h
    rw [l,r];exact Agree.constant _ (Nat.mod_lt _ (by decide))
  · rename_i h
    refine ⟨rep.bound,fun ne => ?_,fun k => False.elim (h k)⟩
    rw [rep.eq ne]

theorem Rel.vectorBank (m : Rel a s t) (d x y k : Nat)
    (r : ∀ i, i < 32 → (DeployDalekAbstract.slot k i != 0) = true →
      (s.vec d x).v i = (t.vec d y).v i) :
    Rel {a with q := k} (s.vec d x) (t.vec d y) :=
  ⟨m.sg,m.tg,by simp [State.vec,m.sq],by simp [State.vec,m.tq],
    m.regs,r,m.flags,m.mem,m.cells⟩

theorem Rel.vec (m : Rel a s t) (d : Nat) (c : Bool) (eq : c = true → x = y) :
    Rel (a.vec d c) (s.vec d x) (t.vec d y) := by
  refine m.vectorBank d x y (patch a.q d 1 (label c)) ?_
  intro i hi maskValid
  have bound : label c < unit := by cases c <;> decide
  simp only [DeployDalekAbstract.slot_set _ _ _ _ bound] at maskValid
  by_cases h : d = i
  · subst d
    have good : c = true := by
      cases c
      · simp [label] at maskValid
      · rfl
    simp only [State.v,State.vec,eq good,Array.getElem?_setIfInBounds_self,m.sq,m.tq]
  · simp only [h,↓reduceIte] at maskValid
    simp only [State.v,State.vec,Array.getElem?_setIfInBounds_ne h]
    exact m.vecs _ hi maskValid

theorem Rel.conditions (m : Rel a s t) (d : Bool) (p q r w : Bool)
    (h : d = true → p = r ∧ q = w) :
    Rel {a with flags := d} {s with c := p,z := q} {t with c := r,z := w} :=
  ⟨m.sg,m.tg,m.sq,m.tq,m.regs,m.vecs,h,m.mem,m.cells⟩

#print axioms Sim.bind
#print axioms Rel.base
#print axioms Rel.shift
#print axioms Rel.vec
end Fastpq.Security.DeployDalekFlow
