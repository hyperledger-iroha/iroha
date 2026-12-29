import Std

/-!
Column commitments and a two-coordinate linear response. Indices are
generic. The list of column labels and the list of challenge digits
determine the actual sums. The final conditional theorem takes a
uniqueness property of the two de-shifted masks as an input.
-/
namespace ColumnFold
open Lean.Grind
variable {I J K D F E : Type} [Field F] [Field E]

/-- The embedding of base words in the evaluation field. -/
structure Lift (F E : Type) [Field F] [Field E] where
  up : F → E
  zero : up 0 = 0
  add : ∀ a b, up (a+b) = up a + up b
  mul : ∀ a b, up (a*b) = up a * up b

def same (F : Type) [Field F] : Lift F F :=
  ⟨id, rfl, fun _ _ => rfl, fun _ _ => rfl⟩

def total (s : List I) (f : I → E) : E :=
  match s with
  | [] => 0
  | i :: is => f i + total is f

theorem plus (s : List I) (f g : I → E) :
    total s (fun i => f i + g i) = total s f + total s g := by
  induction s with
  | nil => simp only [total]; grind
  | cons i is ih => simp only [total,ih]; grind

theorem times (s : List I) (a : E) (f : I → E) :
    total s (fun i => a * f i) = a * total s f := by
  induction s with
  | nil => simp only [total]; grind
  | cons i is ih => simp only [total,ih]; grind

theorem transpose (s : List I) (t : List J) (f : I → J → E) :
    total s (fun i => total t (f i)) =
      total t (fun j => total s (fun i => f i j)) := by
  induction s with
  | nil =>
    simp only [total]
    induction t with
    | nil => rfl
    | cons j js ih => rw [total,←ih]; grind
  | cons i is ih =>
    simp only [total,ih]
    exact (plus t (f i) (fun j => total is (fun k => f k j))).symm

/-- Every read is a weighted base-linear form. Zero coefficients
    select which coordinates, including any random tail, are ignored. -/
def read (e : Lift F E) (ds : List D) (a : D → E) (x : D → F) :=
  total ds fun d => a d * e.up (x d)

theorem superpose (e : Lift F E) (ds : List D) (a : D → E)
    (u x : D → F) (c : F) :
    read e ds a (fun d => u d + c * x d) =
      read e ds a u + e.up c * read e ds a x := by
  unfold read
  rw [←times,←plus]
  congr 1
  funext d
  rw [e.add,e.mul]
  grind

def shift (is : List I) (c : I → F) (x : I → D → F) (d : D) :=
  total is fun i => c i * x i d

def answer (is : List I) (c : I → F) (x : I → D → F) (r : D → F) (d : D) :=
  r d + shift is c x d

def remove (is : List I) (c : I → F) (x : I → D → F) (z : D → F) (d : D) :=
  z d - shift is c x d

theorem recover (is : List I) (c : I → F) (x : I → D → F) (z : D → F) :
    answer is c x (remove is c x z) = z := by
  funext d
  unfold answer remove
  grind

theorem linear (e : Lift F E) (ds : List D) (a : D → E)
    (is : List I) (c : I → F) (x : I → D → F) (r : D → F) :
    read e ds a (answer is c x r) = read e ds a r +
      total is (fun i => e.up (c i) * read e ds a (x i)) := by
  induction is with
  | nil =>
    have h : answer [] c x r = r := by
      funext d
      simp only [answer,shift,total]
      grind
    rw [h,total]; grind
  | cons i is ih =>
    have h : answer (i::is) c x r = fun d => answer is c x r d + c i * x i d := by
      funext d
      simp only [answer,shift,total]
      grind
    rw [h,superpose,ih,total]
    grind

def column (ds : List D) (A : K → D → F) (v : D → F) (k : K) :=
  read (same F) ds (A k) v

def first (ds : List D) (A : K → D → F)
    (is : List I) (U : I → K → F) (c : I → F) (z : D → F) (k : K) :=
  column ds A z k - total is (fun i => c i * U i k)

/-- Reconstruct the auxiliary commitment of a response from public data. -/
theorem commitment (ds : List D) (A : K → D → F)
    (is : List I) (c : I → F) (x : I → D → F) (r : D → F) :
    first ds A is (fun i => column ds A (x i)) c (answer is c x r) = column ds A r := by
  funext k
  unfold first column
  rw [linear]
  simp only [same,id_eq]
  grind

def dot (s : List I) (a b : I → E) := total s fun i => a i * b i

def response (is : List I) (c : J → I → F) (x : I → D → F)
    (r : J → D → F) (j : J) := answer is (c j) x (r j)

def value (e : Lift F E) (ds : List D) (a : D → E)
    (is : List I) (α : I → E) (x : I → D → F) :=
  dot is α fun i => read e ds a (x i)

def Digits (e : Lift F E) (js : List J) (η : J → E)
    (α : I → E) (c : J → I → F) (u : E) : Prop :=
  ∀ i, dot js η (fun j => e.up (c j i)) = u * α i

theorem regroup (e : Lift F E) (is : List I) (js : List J) (η : J → E)
    (α b : I → E) (c : J → I → F) (u : E) (digits : Digits e js η α c u) :
    dot js η (fun j => total is (fun i => e.up (c j i) * b i)) =
      u * dot is α b := by
  let f (j : J) (i : I) := η j * (e.up (c j i) * b i)
  have rearrange : dot js η (fun j => total is (fun i => e.up (c j i) * b i)) =
      total js (fun j => total is (f j)) := by
    unfold dot
    congr 1
    funext j
    exact (times is (η j) (fun i => e.up (c j i) * b i)).symm
  rw [rearrange,transpose]
  unfold dot
  rw [←times]
  congr 1
  funext i
  have h : total js (fun j => f j i) = b i * dot js η (fun j => e.up (c j i)) := by
    unfold dot
    rw [←times]
    congr 1
    funext j
    unfold f
    grind
  rw [h,digits i]
  grind

/-- Exactly the linear term sent to the challenge transcript. -/
def auxiliary (e : Lift F E) (ds : List D) (a : D → E) (js : List J)
    (η : J → E) (z : J → D → F) :=
  dot js η fun j => read e ds a (z j)

theorem evaluation (e : Lift F E) (ds : List D) (a : D → E)
    (is : List I) (js : List J) (η : J → E) (α : I → E)
    (x : I → D → F) (r : J → D → F) (c : J → I → F) (u : E)
    (digits : Digits e js η α c u) :
    auxiliary e ds a js η (response is c x r) =
      auxiliary e ds a js η r + u * value e ds a is α x := by
  rw [value,←regroup e is js η α _ c u digits]
  unfold auxiliary dot
  rw [←plus]
  congr 1
  funext j
  simp only [response,linear]
  grind

theorem scalar (e : Lift F E) (ds : List D) (a : D → E)
    (is : List I) (js : List J) (η : J → E) (α : I → E)
    (x : I → D → F) (r : J → D → F) (c : J → I → F) (u : E)
    (digits : Digits e js η α c u) :
    auxiliary e ds a js η (response is c x r) - u * value e ds a is α x =
      auxiliary e ds a js η r := by
  rw [evaluation e ds a is js η α x r c u digits]
  grind

#print axioms plus
#print axioms times
#print axioms transpose
#print axioms superpose
#print axioms recover
#print axioms linear
#print axioms commitment
#print axioms regroup
#print axioms evaluation
#print axioms scalar
end ColumnFold
