import ColumnFold
import Accepted

/-!
Instantiate the fixed-prefix theorem using the byte product sums,
column reconstruction and scalar reconstruction. Each mask coordinate
is an integer. The arithmetic checked by the verifier takes place in
the two fields.
-/
namespace ColumnFold.FS
open Lean.Grind

variable {I R D K F E : Type} [Field F] [Field E]

/-- Reduction of signed integer representatives into the base field. -/
structure Reduction (F : Type) [Field F] where
  red : Int → F
  zero : red 0 = 0
  add : ∀ a b, red (a+b) = red a + red b
  mul : ∀ a b, red (a*b) = red a * red b

abbrev Byte := Fin 256
def digit (f : Reduction F) (v : Byte) := f.red v.val

def sumBytes (is : List I) (u v : I → Byte) : Int :=
  Box.products (is.map (fun i => (u i,v i)))

theorem sumBound (is : List I) (n : is.length = 1024) (u v : I → Byte) :
    -Box.J ≤ sumBytes is u v ∧ sumBytes is u v ≤ Box.J :=
  Box.displacement _ (by rw [List.length_map,n])

theorem sumNonnegative (is : List I) (u v : I → Byte) :
    0 ≤ sumBytes is u v := Int.natCast_nonneg _

theorem sumField (f : Reduction F) (is : List I) (u v : I → Byte) :
    f.red (sumBytes is u v) = total is (fun i => digit f (u i) * digit f (v i)) := by
  induction is with
  | nil => exact f.zero
  | cons i is ih =>
    unfold sumBytes at *
    rw [List.map_cons,Box.products,Int.natCast_add,Int.natCast_mul,f.add,f.mul,ih,total]
    rfl

/-- An arbitrary draw function absorbs all the fixed public context.
    The two components of its argument are the reconstructed T and γ. -/
structure Prefix (I R D K F E : Type) [Field F] [Field E] where
  f : Reduction F
  e : Lift F E
  is : List I
  n : is.length = 1024
  ds : List D
  rs : List R
  A : K → D → F
  a : D → E
  η : R → E
  α : I → E
  U : I → K → F
  y : E
  c : E → R → I → Byte
  digits : ∀ t, Digits e rs η α (fun j i => digit f (c t j i)) t
  draw : ((R → K → F) × E) → Option E

variable (s : Prefix I R D K F E)

def base (z : Vec (R × D)) (j : R) (d : D) := s.f.red (z (j,d))
def coeff (t : E) (j : R) (i : I) := digit s.f (s.c t j i)
def aux (z : Vec (R × D)) := auxiliary s.e s.ds s.a s.rs s.η (base s z)
def instanceOf : Public (R × D) E ((R → K → F) × E) where
  image r := (fun j => column s.ds s.A (base s r j),aux s r)
  draw := s.draw
  residual t z :=
    (fun j => first s.ds s.A s.is s.U (coeff s t j) (base s z j),aux s z - t*s.y)

variable (x : I → D → Byte)
def words (i : I) (d : D) := digit s.f (x i d)
def offsets (t : E) (k : R × D) := sumBytes s.is (s.c t k.1) (fun i => x i k.2)

structure Satisfies : Prop where
  columns : (fun i => column s.ds s.A (words s x i)) = s.U
  claim : value s.e s.ds s.a s.is s.α (words s x) = s.y

theorem translateField (r : Vec (R × D)) (t : E) :
    base s (plusVec r (offsets s x t)) =
      response s.is (coeff s t) (words s x) (base s r) := by
  funext j d
  unfold base plusVec offsets
  rw [s.f.add,sumField]
  rfl

theorem rebuild (h : Satisfies s x) (r : Vec (R × D)) (t : E) :
    (instanceOf s).residual t (plusVec r (offsets s x t)) = (instanceOf s).image r := by
  simp only [instanceOf,aux,translateField]
  apply Prod.ext
  · funext j
    exact h.columns ▸ commitment s.ds s.A s.is (coeff s t j) (words s x) (base s r j)
  · rw [←h.claim]
    exact scalar s.e s.ds s.a s.is s.rs s.η s.α (words s x) (base s r)
      (coeff s t) t (s.digits t)

def witness (h : Satisfies s x) : Input (instanceOf s) where
  delta := offsets s x
  bound t k := sumBound s.is s.n (s.c t k.1) (fun i => x i k.2)
  rebuild r t _ _ := rebuild s x h r t

theorem acceptedPair (h : Satisfies s x) (q : Pair (instanceOf s)) :
    ∃ r : Kept (witness s x h), emit r = q ∧
      ∀ u : Kept (witness s x h), emit u = q → u = r :=
  fiber (witness s x h) q

theorem commonInner (h : Satisfies s x) {r : Vec (R × D)} (hr : ByteInner r)
    {t : E} (draw : s.draw ((instanceOf s).image r) = some t) :
    Accept (witness s x h) r t := by
  have nonneg : ∀ c k, 0 ≤ (witness s x h).delta c k :=
    fun c k => sumNonnegative s.is (s.c c k.1) (fun i => x i k.2)
  have a := byteRange (witness s x h) nonneg hr t
  exact ⟨a.1,draw,a.2⟩

#print axioms sumBound
#print axioms sumNonnegative
#print axioms sumField
#print axioms translateField
#print axioms rebuild
#print axioms acceptedPair
#print axioms commonInner
end ColumnFold.FS
