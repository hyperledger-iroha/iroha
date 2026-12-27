import AffinePull

/-!
Eliminate scratch coefficients after transposing through all operations.
Each raw word has one coordinate in the resulting linear functional.
-/
namespace AffinePull
open Lean.Grind
variable {I J K : Type}

def union (d : Domain I) (e : Domain J) : Domain (Sum I J) where
  keys := d.keys.map Sum.inl ++ e.keys.map Sum.inr
  once := by
    rw [List.nodup_append]
    refine ⟨?_,?_,?_⟩
    · rw [List.Nodup,List.pairwise_map]
      exact List.Pairwise.imp (fun h i => h (Sum.inl.inj i)) d.once
    · rw [List.Nodup,List.pairwise_map]
      exact List.Pairwise.imp (fun h i => h (Sum.inr.inj i)) e.once
    · intro a ha b hb
      obtain ⟨_,_,rfl⟩ := List.mem_map.mp ha
      obtain ⟨_,_,rfl⟩ := List.mem_map.mp hb
      intro eq
      cases eq
  all := by
    intro a
    cases a with
    | inl i => exact List.mem_append_left _ (List.mem_map.mpr ⟨i,d.all i,rfl⟩)
    | inr j => exact List.mem_append_right _ (List.mem_map.mpr ⟨j,e.all j,rfl⟩)

variable [Field K]

def start (x : I → K) (s : J → K) : Sum I J → K := Sum.elim x s

def project (e : Domain J) (s : J → K) (y : Form (Sum I J) K) : Form I K :=
  ⟨fun i => y.w (.inl i), y.c + dot e (fun j => y.w (.inr j)) s⟩

theorem projectEval (d : Domain I) (e : Domain J) (s : J → K)
    (y : Form (Sum I J) K) (x : I → K) :
    eval d (project e s y) x = eval (union d e) y (start x s) := by
  simp only [eval,project,dot,union,sum_append,sum_map,start,Sum.elim_inl,Sum.elim_inr]
  grind

variable [DecidableEq I] [DecidableEq J]

def compile (e : Domain J) (s : J → K) (ops : List (Op (Sum I J) K))
    (y : Form (Sum I J) K) : Form I K := project e s (pull ops y)

theorem raw (d : Domain I) (e : Domain J) (x : I → K) (s : J → K)
    (ops : List (Op (Sum I J) K)) (y : Form (Sum I J) K) :
    eval d (compile e s ops y) x = run (union d e) ops (start x s) y := by
  rw [compile,projectEval,pullRun]

/-- The commitment needs to authenticate only the linear functional.
The offset can be removed by the verifier without reading private words. -/
theorem obligation (d : Domain I) (e : Domain J) (x : I → K) (s : J → K)
    (ops : List (Op (Sum I J) K)) (y : Form (Sum I J) K) (rhs : K) :
    let f := compile e s ops y
    dot d f.w x = rhs - f.c ↔ run (union d e) ops (start x s) y = rhs := by
  dsimp only
  rw [← raw,eval]
  grind

#print axioms raw
#print axioms obligation
end AffinePull
