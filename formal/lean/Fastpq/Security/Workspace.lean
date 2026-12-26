import Fastpq.Security.XorQuery

/-! Finite workspace gates from coefficient matrices. The observer may
choose any orthonormal columns, including rectangular matrices that add
workspace. This module derives the Evolution interface from the entries of
the matrix. Each step below retains work labels and all occupied cells.
A layout may permute coordinates, reorder a table, or insert and omit
zeros. No layout may change a nonzero amplitude or its work label. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(

namespace Fastpq.Security.Workspace
open Std Lean.Grind Hybrid Quantum
attribute [local instance] Semiring.natCast
variable {R I J : Type} [CommRing R]

theorem swap (xs : List I) (ys : List J) (f : I → J → R) :
    total xs (fun i => total ys (f i)) = total ys (fun j => total xs (fun i => f i j)) := by
  induction xs with
  | nil =>
    simp only [total]
    induction ys with
    | nil => rfl
    | cons _ _ ih => rw [total,←ih]; grind only
  | cons i xs ih => simp only [total,total_add,ih]

theorem scaleRight (xs : List I) (f : I → R) (a : R) :
    total xs (fun i => f i * a) = total xs f * a := by
  rw [CommSemiring.mul_comm _ a, ←total_mul]
  congr 1
  funext; grind only

theorem constant (xs : List I) (a : R) : total xs (fun _ => a) = (xs.length:R)*a := by
  induction xs with
  | nil => simp only [total,List.length_nil,Semiring.natCast_zero]; grind only
  | cons i xs ih => rw [total,List.length_cons,Semiring.natCast_succ,ih]; grind only

theorem sum_equal (xs : List I) {u v : I → R} (same : ∀ i ∈ xs, u i = v i) :
    total xs u = total xs v := by
  induction xs with
  | nil => rfl
  | cons i xs ih =>
    rw [total,total,same i (.head _),ih (fun j hj => same j (.tail _ hj))]

theorem single {xs : List I} (nd : xs.Nodup) (i : I) (hi : i ∈ xs) (v : I → R)
    (off : ∀ j ∈ xs, j ≠ i → v j = 0) : total xs v = v i := by
  induction xs with
  | nil => contradiction
  | cons j xs ih =>
    obtain ⟨fresh,nd⟩ := List.nodup_cons.mp nd
    rw [total]
    by_cases h : j = i
    · subst j
      have rest := sum_equal xs (u := v) (v := fun _ => 0)
        (fun k hk => off k (.tail _ hk) (by intro eq; exact fresh (eq ▸ hk)))
      rw [rest,constant]; grind only
    · rw [off j (.head _) h,
        ih nd ((List.mem_cons.mp hi).resolve_left (Ne.symm h)) (fun k hk => off k (.tail _ hk))]
      grind only

def apply (xs : List I) (m : J → I → R) (v : I → R) (j : J) :=
  total xs fun i => m j i * v i

def transpose (m : J → I → R) := fun i j => m j i

theorem adjoint (xs : List I) (ys : List J) (m : J → I → R) (v : I → R) (w : J → R) :
    dot ys (apply xs m v) w = dot xs v (apply ys (transpose m) w) := by
  simp only [dot,apply,transpose,←scaleRight,←total_mul]
  rw [swap ys xs (fun j i => m j i * v i * w j)]
  congr 1; funext; congr 1; funext; grind only

/-- The inner products of the concrete columns suffice for normalization. -/
structure Columns (xs : List I) (ys : List J) (m : J → I → R) : Prop where
  unique : xs.Nodup
  unit : ∀ i ∈ xs, total ys (fun j => m j i * m j i) = 1
  orthogonal : ∀ i ∈ xs, ∀ k ∈ xs, k ≠ i → total ys (fun j => m j i * m j k) = 0

section Matrices
variable {xs : List I} {ys : List J} {m : J → I → R}

theorem Columns.leftInverse (c : Columns xs ys m) (v : I → R) (i : I) (hi : i ∈ xs) :
    apply ys (transpose m) (apply xs m v) i = v i := by
  have expand : apply ys (transpose m) (apply xs m v) i =
      total xs (fun k => total ys (fun j => m j i * m j k) * v k) := by
    unfold apply transpose
    simp only [←total_mul]
    rw [swap ys xs (fun j k => m j i * (m j k * v k))]
    congr 1; funext k
    rw [←scaleRight]
    congr 1; funext; grind only
  rw [expand,single c.unique i hi, c.unit i hi]
  · grind only
  · intro k hk ne
    rw [c.orthogonal i hi k hk ne]
    grind only

theorem Columns.norm (c : Columns xs ys m) (v : I → R) :
    mass ys (apply xs m v) = mass xs v := by
  have h : ∀ (A : Type) (as : List A) (u : A → R), mass as u = dot as u u := by
    intro A as u
    unfold dot mass
    congr 1; funext; grind only
  rw [h,h,adjoint]
  exact sum_equal xs (fun i hi => congrArg (v i * ·) (c.leftInverse v i hi))

def Columns.gate (c : Columns xs ys m) : Evolution R xs ys where
  run := apply xs m
  add := by
    intro u v j
    unfold apply
    rw [←total_add]
    congr 1; funext; grind only
  norm := c.norm

end Matrices
open Oracle

private theorem lookup {d d' : Table} (reorder : d.Perm d') (ok : (d.map output).Nodup)
    (k : Key) : d.find? (fun c => decide (output c = k)) =
      d'.find? (fun c => decide (output c = k)) := by
  induction reorder with
  | nil => rfl
  | cons x h ih =>
    have tail := (List.nodup_cons.mp ok).2
    simp only [List.find?_cons,ih tail]
  | swap x y xs =>
    have h : output y ≠ output x := by
      intro eq
      exact (List.nodup_cons.mp ok).1 (List.mem_cons.mpr (.inl eq))
    simp only [List.find?_cons]
    split <;> split <;> grind
  | trans h _ ih jh =>
    exact (ih ok).trans (jh (ok.perm (h.map output)))

theorem recovery {d d' : Table} (reorder : d.Perm d') (ok : (d.map output).Nodup)
    (round n : Nat) : recover d round n = recover d' round n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    funext k
    rw [recover,recover,lookup reorder ok,ih]

theorem flags (test : Test) {d d' : Table} (reorder : d.Perm d') :
    flagged test d ↔ flagged test d' := by
  have nd := (reorder.map output).nodup_iff
  by_cases ok : (d.map output).Nodup
  · have prev (a : Address) : previous d a = previous d' a := by
      cases a with
      | draw c i s => exact congrFun (recovery reorder ok i 44) _
      | _ => rfl
    simp only [flagged,nd,reorder.mem_iff,prev]
  · exact iff_of_true (.inl ok) (.inl (fun h => ok (nd.mpr h)))

theorem map_total (xs : List I) (f : I → J) (g : J → R) :
    total (xs.map f) g = total xs (fun i => g (f i)) := by
  induction xs with
  | nil => rfl
  | cons _ _ ih => rw [List.map_cons,total,total,ih]

theorem append_total (xs ys : List I) (f : I → R) :
    total (xs ++ ys) f = total xs f + total ys f := by
  induction xs with
  | nil => simp only [total,List.nil_append]; grind only
  | cons _ _ ih => rw [List.cons_append,total,total,ih]; grind only

theorem flat_total (xs : List I) (f : I → List J) (g : J → R) :
    total (xs.flatMap f) g = total xs (fun i => total (f i) g) := by
  induction xs with
  | nil => rfl
  | cons _ _ ih => rw [List.flatMap_cons,append_total,total,ih]

structure Entry (R : Type) where
  work : Nat
  db : Table
  amp : R

abbrev State (R : Type) := List (Entry R)
def weight (a : Entry R) := a.amp^2

noncomputable def marked (test : Test) (a : Entry R) : R := by
  classical
  exact if flagged test a.db then a.amp^2 else 0

/-- Explicit coordinate changes preserve all nonzero entries, including
their multiplicity. -/
inductive Layout (R : Type) [CommRing R] : State R → State R → Prop where
  | nil : Layout R [] []
  | head {xs ys d d'} (w : Nat) (v : R) (h : d.Perm d') (rest : Layout R xs ys) :
      Layout R (⟨w,d,v⟩::xs) (⟨w,d',v⟩::ys)
  | swap (a b : Entry R) (xs) : Layout R (a::b::xs) (b::a::xs)
  | insert {xs ys} (w d) (rest : Layout R xs ys) : Layout R xs (⟨w,d,0⟩::ys)
  | erase {xs ys} (w d) (rest : Layout R xs ys) : Layout R (⟨w,d,0⟩::xs) ys
  | trans {xs ys zs} : Layout R xs ys → Layout R ys zs → Layout R xs zs

theorem Layout.refl (st : State R) : Layout R st st := by
  induction st with
  | nil => exact .nil
  | cons a _ ih => exact .head a.work a.amp (List.Perm.refl _) ih

theorem Layout.norm {s t : State R} (h : Layout R s t) :
    total t weight = total s weight := by
  induction h with
  | nil => rfl
  | head _ _ _ _ ih => rw [total,total,ih]; rfl
  | swap => simp only [total]; grind only
  | insert _ _ _ ih => rw [total,ih]; simp only [weight]; grind only
  | erase _ _ _ ih => rw [total,ih]; simp only [weight]; grind only
  | trans _ _ ih jh => exact jh.trans ih

theorem Layout.flag (test : Test) {s t : State R} (h : Layout R s t) :
    total t (marked test) = total s (marked test) := by
  induction h with
  | nil => rfl
  | @head _ _ d d' _ _ perm _ ih =>
    rw [total,total,ih]
    by_cases h : flagged test d
    · simp only [marked,h,(flags test perm).mp h,if_true]
    · have h' : ¬ flagged test d' := fun k => h ((flags test perm).mpr k)
      simp only [marked,h,h',if_false]
  | swap => simp only [total]; grind only
  | insert _ _ _ ih => rw [total,ih]; simp only [marked]; split <;> grind only
  | erase _ _ _ ih => rw [total,ih]; simp only [marked]; split <;> grind only
  | trans _ _ ih jh => exact jh.trans ih

def Sparse (n : Nat) (s : State R) := ∀ a ∈ s, a.amp ≠ 0 → a.db.length ≤ n

theorem Layout.sparse {s t : State R} (h : Layout R s t) {n} (old : Sparse n s) :
    Sparse n t := by
  induction h with
  | nil => exact old
  | @head xs ys d d' w v perm _ ih =>
    intro a mem nz
    rcases List.mem_cons.mp mem with h|h
    · subst a
      change d'.length ≤ n
      rw [← perm.length_eq]
      exact old _ (.head _) nz
    · exact ih (fun i hi => old i (.tail _ hi)) a h nz
  | swap a b xs =>
    intro i hi
    exact old i ((List.Perm.swap _ _ _).mem_iff.mpr hi)
  | insert w d _ ih =>
    intro i hi nz
    rcases List.mem_cons.mp hi with h|h
    · subst i; exact False.elim (nz rfl)
    · exact ih old i h nz
  | erase _ _ _ ih => exact ih fun i hi => old i (.tail _ hi)
  | trans _ _ ih jh => exact jh (ih old)

/-- One explicitly finite vector at a fixed database. Omit all-zero
vectors before changing basis. -/
structure Fiber (R : Type) [CommRing R] (basis : List Nat) where
  db : Table
  x : Nat → R
  live : ∃ i ∈ basis, x i ≠ 0

def vector (d : Table) (basis : List Nat) (x : Nat → R) : State R :=
  basis.map fun i => ⟨i,d,x i⟩

theorem vector_norm (d : Table) (basis : List Nat) (x : Nat → R) :
    total (vector d basis x) weight = mass basis x := map_total _ _ _

theorem vector_flag (test : Test) (d : Table) (basis : List Nat) (x : Nat → R) :
    total (vector d basis x) (marked test) =
      @ite R (flagged test d) (Classical.propDecidable _) (mass basis x) 0 := by
  classical
  rw [vector,map_total]
  by_cases h : flagged test d
  · simp only [marked,h,if_true,mass]
  · simp only [marked,h,if_false]
    induction basis with
    | nil => rfl
    | cons _ _ ih => rw [total,ih]; grind only

/-- Every block sees the same workspace matrix. Database slices
can have arbitrary and unequal input masses. -/
structure Gate (R : Type) [CommRing R] where
  source : List Nat
  target : List Nat
  distinctOut : target.Nodup
  matrix : Nat → Nat → R
  columns : Columns source target matrix
  fibers : List (Fiber R source)
  disjoint : fibers.Pairwise (fun a b => ¬ a.db.Perm b.db)

def Gate.before (g : Gate R) := g.fibers.flatMap fun f => vector f.db g.source f.x
def Gate.after (g : Gate R) := g.fibers.flatMap fun f => vector f.db g.target (apply g.source g.matrix f.x)

theorem Gate.norm (g : Gate R) : total g.after weight = total g.before weight := by
  simp only [after,before,flat_total,vector_norm,g.columns.norm]

theorem Gate.flag (test : Test) (g : Gate R) :
    total g.after (marked test) = total g.before (marked test) := by
  simp only [after,before,flat_total,vector_flag,g.columns.norm]

theorem Gate.sparse (g : Gate R) {n} (h : Sparse n g.before) : Sparse n g.after := by
  intro a ha _
  obtain ⟨f,hf,hout⟩ := List.mem_flatMap.mp ha
  obtain ⟨i,_,rfl⟩ := List.mem_map.mp hout
  obtain ⟨j,hj,nonzero⟩ := f.live
  exact h ⟨j,f.db,f.x j⟩ (List.mem_flatMap.mpr
    ⟨f,hf,List.mem_map.mpr ⟨j,hj,rfl⟩⟩) nonzero

end Fastpq.Security.Workspace
