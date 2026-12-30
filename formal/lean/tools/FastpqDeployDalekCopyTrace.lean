import FastpqDeployDalekCopyCode

/-! Track each Q register from its last LDUR to the STP that consumes it.
The vector file is arbitrary before the first load. All fifteen operations
preserve the general register file, flags and input bytes. -/
namespace Fastpq.Security.DeployDalekCopy
open DeployDalekMachine (State Mem load store write access size)
open DeployDalekMemory (Ready ready storeSize loadEq)
open DeployDalekCalls (top payload)
open DeployDalekReturn (changed other)
set_option maxHeartbeats 120000
set_option maxRecDepth 14000

structure Source (s : State) : Prop where
  ok : s.ok = true
  g : s.g.size = 32
  q : s.q.size = 32
  sp : s.sp = top
  m : s.mem.size = 2560
  init : Ready s.mem (top+176) 160

structure Trace (s t : State) (b : Book) : Prop where
  ok : t.ok = true
  g : t.g = (prepared s).g
  q : t.q.size = 32
  sp : t.sp = top
  x8 : t.raw 8 = top+168
  c : t.c = s.c
  z : t.z = s.z
  image : Image s.mem (top+176) top 160 t.mem b.done
  vec : ∀ r j, b.src r = some j → t.v r = (load s.mem (top+176+j) 16).1

variable {s t : State} {b : Book}

theorem Source.begin (h : Source s) : Trace s (prepared s) {} := by
  refine ⟨h.ok,rfl,h.q,?_,?_,rfl,rfl,Image.start ..,?_⟩
  · exact (other s 8 31 (s.sp+168) (by decide)).trans h.sp
  · rw [prepared,changed _ _ _ (by rw [h.g];decide),h.sp]
    rfl
  · intro i j eq;cases eq

theorem Trace.read (h : Trace s t b) (j : Nat) :
    load t.mem (top+176+j) 16 = load s.mem (top+176+j) 16 :=
  loadEq _ _ _ _ fun i _ => h.image.other _ (by omega)

theorem loadQ (t : State) (p r x : Nat) (eq : load t.mem p 16 = (x,true)) :
    access t true p 16 r = t.vec r x := by
  simp [access,eq,State.check]

theorem Trace.fetch (h : Trace s t b) (src : Source s) (r j : Nat)
    (reg : r < 32) (off : j+16 ≤ 160) :
    Trace s (perform t (.fetch r j)) (b.next (.fetch r j)) := by
  have addr : (t.raw 8+(j+8))%size = top+176+j := by
    rw [h.x8]
    unfold top size;omega
  have read : load t.mem (top+176+j) 16 = ((load s.mem (top+176+j) 16).1,true) := by
    rw [h.read]
    exact Prod.ext rfl ((ready ..).mpr (src.init.slice j 16 off))
  rw [perform,addr,loadQ _ _ _ _ read]
  refine ⟨h.ok,h.g,by simp only [State.vec,Array.size_setIfInBounds,h.q],h.sp,h.x8,h.c,h.z,h.image,?_⟩
  intro i k hk
  simp only [Book.next] at hk
  by_cases hit : i = r
  · subst i
    simp only [↓reduceIte,Option.some.injEq] at hk
    subst k
    have room : r < t.q.size := by rw [h.q];exact reg
    simp only [State.vec,State.v,Array.getElem?_setIfInBounds_self,room,↓reduceIte,
      Option.getD_some,Nat.mod_eq_of_lt (word s.mem (top+176+j)).2]
  · simp only [hit,↓reduceIte] at hk
    simp only [State.vec,State.v,Array.getElem?_setIfInBounds_ne (Ne.symm hit)]
    exact h.vec i k hk

theorem storePair (s : State) (p a b : Nat) (fit : p+32 ≤ s.mem.size) :
    access (access s false p 16 a) false (p+16) 16 b =
      {s with mem := store (store s.mem p 16 (s.v a)) (p+16) 16 (s.v b)} := by
  simp only [access,Bool.false_eq_true,↓reduceIte,State.v,storeSize,
    show p+16 ≤ s.mem.size by omega,show p+16+16 ≤ s.mem.size by omega,
    decide_true,Bool.and_true]

theorem Trace.overwrite (h : Trace s t b) (a c j : Nat) (m : Mem)
    (img : Image s.mem (top+176) top 160 m ((j+16)::j::b.done)) :
    Trace s {t with mem := m} (b.next (.pair a c j)) :=
  ⟨h.ok,h.g,h.q,h.sp,h.x8,h.c,h.z,img,h.vec⟩

theorem Trace.pair (h : Trace s t b) (src : Source s) (a c j : Nat)
    (off : j+32 ≤ 160) (left : b.src a = some j) (right : b.src c = some (j+16)) :
    Trace s (perform t (.pair a c j)) (b.next (.pair a c j)) := by
  have addr : (t.sp+j)%size = top+j := by rw [h.sp]; unfold top size;omega
  have room : top+160 ≤ s.mem.size := by rw [src.m];decide
  have fit : top+j+32 ≤ t.mem.size := by rw [h.image.size];omega
  rw [perform,addr,storePair _ _ _ _ fit,h.vec _ _ left,h.vec _ _ right,
    Nat.add_assoc top j 16]
  apply h.overwrite
  exact (h.image.add src.init room j (by omega)).add src.init room (j+16) (by omega)

theorem Trace.execute (h : Trace s t b) (src : Source s) (rs : List Row)
    (good : secure b rs = true) :
    Trace s (rs.foldl applyRow t) (rs.foldl record b) := by
  induction rs generalizing b t with
  | nil => exact h
  | cons r rs ih =>
    simp only [secure,Bool.and_eq_true] at good
    apply ih _ good.2
    have a := good.1
    unfold applyRow
    cases eq : r.move with
    | fetch i j =>
      simp only [eq,allowed,Bool.and_eq_true,decide_eq_true_eq] at a
      exact h.fetch src _ _ a.1 a.2
    | pair i k j =>
      simp only [eq,allowed,Bool.and_eq_true,decide_eq_true_eq,beq_iff_eq] at a
      exact h.pair src _ _ _ a.1.1 a.1.2 a.2

theorem Trace.material (h : Trace s t (rows.foldl record {})) (src : Source s) :
    t.mem = write s.mem top (payload s) := by
  apply h.image.finish src.init (by rw [src.m];decide)
  intro i hi
  rw [schedule.2.2]
  simp only [List.mem_cons,List.not_mem_nil,or_false]
  simp only [exists_or,or_and_right,exists_eq_left]
  omega

#print axioms Trace.fetch
#print axioms Trace.pair
#print axioms Trace.execute
#print axioms Trace.material
end Fastpq.Security.DeployDalekCopy
