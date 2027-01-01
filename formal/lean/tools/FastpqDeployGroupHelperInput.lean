import FastpqDeployGroupHelperRun

/-! Project the two inputs of the last addition to their eight fields.
No initial contents are required of the six scratch slots. The proof
recovers their arbitrary prior values from the mapped process. -/
namespace Fastpq.Security.DeployGroup.Helper
open IteratorMapping (Process)
open GroupScan (Field)
open GroupPointBase (Extended)
open GroupSchedule (Memory write frame)
open GroupOps (Address)
open PlatformProcess (allow allow_iff)
set_option maxRecDepth 26000
set_option maxHeartbeats 1200000

def fields (b : Nat) (p : Extended) : List (Address × Field) :=
  [(⟨b,0⟩,p.x),(⟨b,32⟩,p.y),(⟨b,64⟩,p.z),(⟨b,96⟩,p.w)]

def project (h : Nat) (m : Process) (p q : Extended) : Option Process :=
  (fields 22 p ++ fields 24 q).foldlM (fun t v => putField t (addr h v.1) v.2) m

private def record (mem : Memory) (v : Address × Field) :=
  write true false mem v.1 v.2

private def good (v : Address × Field) :=
  slot v.1.base v.1.offset ∧ (v.1.base = 22 ∨ v.1.base = 24) ∧ GroupWords.Fits v.2

private theorem goodFields {p : Extended} (fit : PointFits p) {b : Nat}
    (base : b = 22 ∨ b = 24) : ∀ v ∈ fields b p, good v := by
  intro v hv
  simp only [fields,List.mem_cons,List.not_mem_nil,or_false] at hv
  obtain ⟨hx,hy,hz,hw⟩ := fit
  rcases hv with rfl|rfl|rfl|rfl <;> dsimp only [good] <;>
    exact ⟨by unfold slot; omega,base,by assumption⟩

variable {h : Nat} {m : Process} {mem : Memory}

private theorem place (access : Allowed h m) (reads : Represents h m mem)
    (vs : List (Address × Field)) (ok : ∀ v ∈ vs, good v) :
    ∃ u, vs.foldlM (fun t v => putField t (addr h v.1) v.2) m = some u ∧
      Writes h m u ∧ Represents h u (vs.foldl record mem) := by
  induction vs generalizing m mem with
  | nil => exact ⟨m,rfl,.refl _,reads⟩
  | cons v vs ih =>
    obtain ⟨valid,dst,fit⟩ := ok v (by simp)
    obtain ⟨u,done,w,r⟩ := put access reads valid (by omega) fit
    obtain ⟨t,rest,k,final⟩ := ih (w.allowed access) r (fun i hi => ok i (List.mem_cons_of_mem v hi))
    refine ⟨t,?_,w.trans k,final⟩
    rw [List.foldlM_cons,done]
    exact rest

private def prior (h : Nat) (m : Process) : Memory :=
  fun b off => (getField m (address h b off)).getD GroupScan.zero

theorem represented (access : Allowed h m) : Represents h m (prior h m) := by
  intro b off valid
  let p := address h b off
  obtain ⟨limit,rd⟩ := allow_iff.mp (access p (slot_cell h valid)).2
  have lo : allow m false p 16 = true := allow_iff.mpr ⟨by omega,fun j hj => rd j (by omega)⟩
  have hi : allow m false (p+16) 16 = true := by
    refine allow_iff.mpr ⟨by omega,?_⟩
    intro j hj
    rw [Nat.add_assoc]
    exact rd (16+j) (by omega)
  change getField m p = some ((getField m p).getD GroupScan.zero)
  simp only [getField,guard,lo,hi,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]
  rfl

private theorem initialized (p q : Extended) (mem : Memory) {b off : Nat}
    (v : slot b off) :
    (fields 22 p ++ fields 24 q).foldl record mem b off = frame p q (mem 31) b off := by
  unfold slot at v
  by_cases scratch : b = 31
  · subst b
    simp [fields,record,write,frame]
  · have banks : b = 22 ∨ b = 23 ∨ b = 24 := by omega
    have offsets : off = 0 ∨ off = 32 ∨ off = 64 ∨ off = 96 := by omega
    rcases banks with rfl|rfl|rfl <;> rcases offsets with rfl|rfl|rfl|rfl <;> rfl

theorem projected (access : Allowed h m) {p q : Extended} (hp : PointFits p) (hq : PointFits q) :
    ∃ u scratch, project h m p q = some u ∧ Writes h m u ∧ Represents h u (frame p q scratch) := by
  have ok : ∀ v ∈ fields 22 p ++ fields 24 q, good v := by
    intro v hv
    rcases List.mem_append.mp hv with left|right
    · exact goodFields hp (by decide) v left
    · exact goodFields hq (by decide) v right
  obtain ⟨u,done,w,r⟩ := place access (represented access) _ ok
  refine ⟨u,prior h m 31,done,w,?_⟩
  intro b off v
  rw [← initialized p q (prior h m) v]
  exact r b off v

#print axioms represented
#print axioms projected
end Fastpq.Security.DeployGroup.Helper
