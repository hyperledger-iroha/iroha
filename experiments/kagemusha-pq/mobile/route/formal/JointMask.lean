import Std

/-!
A fixed pair of quadratic points and one quartic point give eight base
coordinates. For one combined evaluation U(t) + t^(n+1) V(t) per point,
the two cubic pads contribute eight columns. The bijection results
assume that the resulting matrix has a checked two-sided inverse.

The two bijections describe separate views, for fixed points and fixed
unmasked contributions. Over a finite field each output has one
preimage, so uniform independent pad coefficients make either view
uniform. These results do not imply uniformity of both views
together, of individually disclosed U and V, or of a view conditioned
on pad-dependent commitments or a Fiat–Shamir transcript.
-/
namespace Gap.JointMask
open Lean.Grind
abbrev Vec (F : Type) := Fin 8 → F
abbrev Mat (F : Type) := Fin 8 → Vec F
variable {F E K : Type} [Field F] [Field E] [Field K]

def dot (a x : Vec F) : F :=
  a 0*x 0 + a 1*x 1 + a 2*x 2 + a 3*x 3 +
  a 4*x 4 + a 5*x 5 + a 6*x 6 + a 7*x 7

def act (A : Mat F) (x : Vec F) : Vec F := fun i => dot (A i) x

/-- Entrywise checks in the base field. Row i against column j. -/
def identityProduct (A B : Mat F) : Prop :=
  ∀ i j, dot (A i) (fun k => B k j) = if i = j then 1 else 0

def checked (A B : Mat F) : Prop := identityProduct A B ∧ identityProduct B A

private theorem compose (A B : Mat F) (x : Vec F) (i : Fin 8) :
    act A (act B x) i = dot (fun j => dot (A i) (fun k => B k j)) x := by
  simp only [act, dot]
  grind

private theorem cases8 : ∀ i : Fin 8,
    i = 0 ∨ i = 1 ∨ i = 2 ∨ i = 3 ∨ i = 4 ∨ i = 5 ∨ i = 6 ∨ i = 7 := by decide

private theorem cancel (A B : Mat F) (h : identityProduct A B) (x : Vec F) :
    act A (act B x) = x := by
  funext i
  rw [compose]
  simp only [h i]
  rcases cases8 i with h | h | h | h | h | h | h | h <;> rw [h] <;> simp [dot] <;> grind

/-- A base-linear projection of an extension value onto one coordinate. -/
structure Component {F T : Type} [Field F] [Field T] (up : F → T) where
  get : T → F
  add : ∀ a b, get (a+b) = get a + get b
  scale : ∀ a b, get (a*up b) = get a * b

/-- Columns 0…3 act on L and columns 4…7 on R. -/
def weight (n : Nat) (t : K) (j : Fin 8) : K :=
  if j.val < 4 then t^j.val else t^(n+1) * t^(j.val-4)

def row {up : F → K} (c : Component up) (n : Nat) (t : K) : Vec F := fun j => c.get (weight n t j)

def pad (u : F → K) (n : Nat) (t : K) (x : Vec F) : K :=
  (u (x 0) + t*(u (x 1) + t*(u (x 2) + t*u (x 3)))) +
    t^(n+1)*(u (x 4) + t*(u (x 5) + t*(u (x 6) + t*u (x 7))))

theorem linear {u : F → K} (c : Component u) (n : Nat) (t : K) (x : Vec F) :
    c.get (pad u n t x) = dot (row c n t) x := by
  let w := weight n t
  have hw : pad u n t x =
    w 0*u (x 0) + w 1*u (x 1) + w 2*u (x 2) + w 3*u (x 3) +
    w 4*u (x 4) + w 5*u (x 5) + w 6*u (x 6) + w 7*u (x 7) := by
    unfold pad
    change _ =
      t^0*u (x 0) + t^1*u (x 1) + t^2*u (x 2) + t^3*u (x 3) +
      t^(n+1)*t^0*u (x 4) + t^(n+1)*t^1*u (x 5) +
      t^(n+1)*t^2*u (x 6) + t^(n+1)*t^3*u (x 7)
    grind
  rw [hw]
  simp only [w, c.add, c.scale, dot, row]

/-- The intended instantiation uses the two and four standard coordinates
of E/F and K/F. Only additivity and compatibility with scalar multiplication
are needed to prove the results about the eight extracted coordinates. -/
structure Sample (F E K : Type) [Field F] [Field E] [Field K] where
  n : Nat
  u : E
  v : E
  t : K
  toE : F → E
  toK : F → K
  ce : Fin 2 → Component toE
  ck : Fin 4 → Component toK

abbrev Triple (E K : Type) := E × E × K

namespace Sample
variable (s : Sample F E K)

/-- The ordered rows are u₀, u₁, v₀, v₁, τ₀, τ₁, τ₂, τ₃. -/
def coords (a : Triple E K) : Vec F := fun i =>
  match i.val with
  | 0 => (s.ce 0).get a.1
  | 1 => (s.ce 1).get a.1
  | 2 => (s.ce 0).get a.2.1
  | 3 => (s.ce 1).get a.2.1
  | 4 => (s.ck 0).get a.2.2
  | 5 => (s.ck 1).get a.2.2
  | 6 => (s.ck 2).get a.2.2
  | _ => (s.ck 3).get a.2.2

def matrix : Mat F := fun i j =>
  s.coords (weight s.n s.u j, weight s.n s.v j, weight s.n s.t j) i

/-- One combined mask value per point. -/
def combined (x : Vec F) : Vec F :=
  s.coords (pad s.toE s.n s.u x, pad s.toE s.n s.v x, pad s.toK s.n s.t x)

theorem combined_eq (x : Vec F) : s.combined x = act s.matrix x := by
  funext i
  rcases cases8 i with h | h | h | h | h | h | h | h <;> rw [h] <;> apply linear

/-- The fixed contributions can be arbitrary. In usage the coordinate
vector is that of U₀(z) + z^(n+1) V₀(z) at the three points. -/
def masked (base x : Vec F) : Vec F := fun i => base i + s.combined x i

def targets (y : Triple E K) : Vec F :=
  s.coords (s.u^s.n*y.1, s.v^s.n*y.2.1, s.t^s.n*y.2.2)

/-- A separate view, with the mask subtracted from z^n y. -/
def adjusted (y : Triple E K) (x : Vec F) : Vec F :=
  fun i => s.targets y i - s.combined x i

private theorem bijection {A B : Type} (f : A → B) (g : B → A)
    (left : ∀ a, g (f a) = a) (right : ∀ b, f (g b) = b) :
    Function.Injective f ∧ Function.Surjective f := by
  constructor
  · intro a b eq
    exact ((left a).symm.trans (congrArg g eq)).trans (left b)
  · exact fun b => ⟨g b, right b⟩

theorem masked_bijective (B : Mat F) (h : checked s.matrix B) (base : Vec F) :
    Function.Injective (s.masked base) ∧ Function.Surjective (s.masked base) := by
  apply bijection _ (fun y => act B (fun i => y i - base i))
  · intro x
    have k (a b : F) : a + b - a = b := by grind
    simp only [masked, combined_eq, k]
    exact cancel B _ h.2 x
  · intro y
    funext i
    simp only [masked, combined_eq, cancel _ _ h.1]
    grind

theorem adjusted_bijective (B : Mat F) (h : checked s.matrix B) (y : Triple E K) :
    Function.Injective (s.adjusted y) ∧ Function.Surjective (s.adjusted y) := by
  apply bijection _ (fun z => act B (fun i => s.targets y i - z i))
  · intro x
    have k (a b : F) : a - (a - b) = b := by grind
    simp only [adjusted, combined_eq, k]
    exact cancel B _ h.2 x
  · intro z
    funext i
    simp only [adjusted, combined_eq, cancel _ _ h.1]
    grind

end Sample
end Gap.JointMask

#print axioms Gap.JointMask.Sample.combined_eq
#print axioms Gap.JointMask.Sample.masked_bijective
#print axioms Gap.JointMask.Sample.adjusted_bijective
