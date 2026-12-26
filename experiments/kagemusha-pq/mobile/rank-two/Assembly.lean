import Packed

/-!
A group contains a nuisance polynomial in lane zero and up to three
payload lanes. It is enough for the live labels across all groups to
cover the two faces of the cube up to explicitly zero omitted columns.
The grouping need not respect cube order or any phase boundaries.
-/
namespace RankTwo.Packed
open Lean.Grind Setup
variable {K : Type u} [Field K] {n : Nat} {α β : Type}

def sum (f : α → K) : List α → K
  | [] => 0
  | x::xs => f x + sum f xs

theorem sum_append (f : α → K) (xs ys : List α) :
    sum f (xs ++ ys) = sum f xs + sum f ys := by
  induction xs with
  | nil => simp only [List.nil_append,sum]; grind
  | cons x xs ih => simp only [List.cons_append,sum,ih]; grind

theorem sum_map (f : α → K) (g : β → α) (xs : List β) :
    sum f (xs.map g) = sum (fun x => f (g x)) xs := by
  induction xs with
  | nil => rfl
  | cons x xs ih => simp only [List.map,sum,ih]

theorem sum_perm (f : α → K) {xs ys : List α} (p : xs.Perm ys) :
    sum f xs = sum f ys := by
  induction p with
  | nil => rfl
  | cons _ _ ih => simp only [sum,ih]
  | swap => simp only [sum]; grind
  | trans _ _ ih jh => exact ih.trans jh

theorem sum_zero (f : α → K) (xs : List α) (h : ∀ i ∈ xs, f i = 0) :
    sum f xs = 0 := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    have z : f x = 0 := h x (List.mem_cons_self)
    have t : sum f xs = 0 := ih (fun i hi => h i (List.mem_cons_of_mem _ hi))
    rw [sum,z,t]
    grind

def addresses : (n : Nat) → List (Bits n)
  | 0 => [PUnit.unit]
  | n+1 => (addresses n).map (fun i => (false,i)) ++ (addresses n).map (fun i => (true,i))

theorem sum_cube (n : Nat) (f : Table K n) : sum f (addresses n) = total n f := by
  induction n with
  | zero => simp only [addresses,sum,total]; grind
  | succ n ih =>
    rw [addresses]
    change sum (α := Bool × Bits n) f _ = _
    rw [sum_append,sum_map,sum_map,ih,ih,total]

abbrev Index (n : Nat) := Bool × Bits n
abbrev Columns (K : Type u) (n : Nat) := Bits n → List K

def all (n : Nat) : List (Index n) :=
  (addresses n).map (fun i => (false,i)) ++ (addresses n).map (fun i => (true,i))

def faces (Y M : Columns K n) (i : Index n) := if i.1 then M i.2 else Y i.2
def atPoint (n : Nat) (Y : Columns K n) (x : K) : Table K n := fun i => eval x (Y i)
def coeff (n : Nat) (τ : K) (rs : Vec K n) (i : Index n) :=
  (if i.1 then τ else 1-τ) * chi n rs i.2

def term (n : Nat) (Y M : Columns K n) (τ : K) (rs : Vec K n) (x : K) (i : Index n) :=
  coeff n τ rs i * eval x (faces Y M i)

theorem sum_faces (n : Nat) (Y M : Columns K n) (τ : K) (rs : Vec K n) (x : K) :
    sum (term n Y M τ rs x) (all n) =
    mle n (mix τ (atPoint n Y x) (atPoint n M x)) rs := by
  rw [all,sum_append,sum_map,sum_map,sum_cube,sum_cube,← total_add]
  unfold mle dot
  congr 1
  funext i
  simp only [term,coeff,faces,atPoint,mix,blend,Bool.false_eq_true,if_false,if_true]
  grind

structure Group (K : Type u) (n : Nat) where
  nuisance : List K
  i : Option (Index n)
  j : Option (Index n)
  k : Option (Index n)

def single : Option (Index n) → List (Index n)
  | none => []
  | some i => [i]

def entries (n : Nat) : List (Group K n) → List (Index n)
  | [] => []
  | g::gs => single g.i ++ (single g.j ++ (single g.k ++ entries n gs))

def slot (Y M : Columns K n) : Option (Index n) → List K
  | none => []
  | some i => faces Y M i

def mult (n : Nat) (τ : K) (rs : Vec K n) : Option (Index n) → K
  | none => 0
  | some i => coeff n τ rs i

def chunk (n : Nat) (Y M : Columns K n) (τ : K) (rs : Vec K n) (g : Group K n) :=
  weight (mult n τ rs g.i) (mult n τ rs g.j) (mult n τ rs g.k)
    (pack g.nuisance (slot Y M g.i) (slot Y M g.j) (slot Y M g.k))

def assemble (n : Nat) (Y M : Columns K n) (τ : K) (rs : Vec K n) : List (Group K n) → List K
  | [] => []
  | g::gs => add (chunk n Y M τ rs g) (assemble n Y M τ rs gs)

theorem one (n : Nat) (Y M : Columns K n) (τ : K) (rs : Vec K n) (x : K) (i : Option (Index n)) :
    mult n τ rs i * eval x (slot Y M i) = sum (term n Y M τ rs x) (single i) := by
  cases i <;> simp only [mult,slot,single,eval,sum,term] <;> grind

theorem group_sum (n : Nat) (Y M : Columns K n) (τ : K) (rs : Vec K n) (x : K)
    (gs : List (Group K n)) :
    (rem4 x (assemble n Y M τ rs gs)).c3 = sum (term n Y M τ rs x) (entries n gs) := by
  induction gs with
  | nil => rfl
  | cons g gs ih =>
    rw [assemble,rem_add,entries,sum_append,sum_append,sum_append]
    simp only [plus,chunk,lane,one,ih]
    grind

theorem column_projection (n : Nat) (Y M : Columns K n) (τ : K) (rs : Vec K n) (x : K)
    (gs : List (Group K n)) (omitted : List (Index n))
    (cover : (entries n gs ++ omitted).Perm (all n))
    (zero : ∀ i ∈ omitted, eval x (faces Y M i) = 0) :
    (rem4 x (assemble n Y M τ rs gs)).c3 =
      mle n (mix τ (atPoint n Y x) (atPoint n M x)) rs := by
  have empty : sum (term n Y M τ rs x) omitted = 0 := by
    apply sum_zero
    intro i hi
    rw [term,zero i hi]
    grind
  rw [group_sum,← sum_faces,← sum_perm (term n Y M τ rs x) cover,sum_append,empty]
  grind

#print axioms sum_append
#print axioms sum_map
#print axioms sum_perm
#print axioms sum_zero
#print axioms sum_cube
#print axioms sum_faces
#print axioms one
#print axioms group_sum
#print axioms column_projection
end RankTwo.Packed
