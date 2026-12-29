import GateRows

/-!
Degree accounting on a univariate restriction. Represent a gate as
a sum of products of affine wire and constant forms. Pulling an
address selector into the term adds one degree. All weights beta
act on the endpoints, so beta does not consume another degree.
-/
namespace GateDegree
open Setup Lean.Grind RankTwo.Rows

variable {K : Type} [Field K]

def Degree (d : Nat) (f : K → K) : Prop :=
  ∃ p : List K, p.length ≤ d+1 ∧ ∀ x, f x = horner x p

def plus : List K → List K → List K
| [], p => p
| a::p, [] => a::p
| a::p, b::r => (a+b)::plus p r

theorem plus_correct (p r : List K) :
    (plus p r).length ≤ max p.length r.length ∧
    ∀ x : K, horner x (plus p r) = horner x p + horner x r := by
  induction p generalizing r with
  | nil =>
    rw [plus]
    constructor
    · omega
    · intro x; rw [horner]; grind
  | cons a p ih =>
    cases r with
    | nil =>
      rw [plus]
      constructor
      · omega
      · intro x; simp only [horner]; grind
    | cons b r =>
      obtain ⟨size,value⟩ := ih r
      rw [plus,List.length_cons,List.length_cons,List.length_cons]
      constructor
      · omega
      · intro x
        rw [horner,value,horner,horner]
        grind

theorem base (c : K) (d : Nat) : Degree d (fun _ => c) := by
  refine ⟨[c],by simp,?_⟩
  intro x
  rw [horner,horner]
  grind

theorem combine {d : Nat} {f g : K → K} (hf : Degree d f) (hg : Degree d g) :
    Degree d (fun x => f x + g x) := by
  obtain ⟨p,hp,ep⟩ := hf
  obtain ⟨r,hr,er⟩ := hg
  obtain ⟨size,value⟩ := plus_correct p r
  refine ⟨plus p r,by omega,?_⟩
  intro x
  simp only [ep,er,value]

theorem scaled (a : K) (p : List K) (x : K) :
    horner x (p.map fun c => a*c) = a * horner x p := by
  induction p with
  | nil => rw [List.map_nil,horner]; grind
  | cons c p ih =>
    rw [List.map_cons,horner,ih,horner]
    grind

theorem scale {d : Nat} {f : K → K} (a : K) (hf : Degree d f) :
    Degree d (fun x => a * f x) := by
  obtain ⟨p,hp,ep⟩ := hf
  refine ⟨p.map (fun c => a*c),?_,?_⟩
  · rw [List.length_map]; exact hp
  · intro x; simp only [scaled,ep]

theorem differences {a b : K → K} (ha : Degree 8 a) (hb : Degree 8 b) :
    Degree 8 (fun x => a x - b x) := by
  have eq : (fun x => a x - b x) = (fun x => a x + (-1)*b x) := by
    funext x; grind
  rw [eq]
  exact combine ha (scale (-1) hb)

/-- Raw wire and selector values are affine when restricted to one axis. -/
abbrev Line (K : Type) := K × K
def apply (a : Line K) (x : K) := a.1 + a.2*x

theorem affine {d : Nat} {f : K → K} (a : Line K) (hf : Degree d f) :
    Degree (d+1) (fun x => apply a x * f x) := by
  obtain ⟨p,hp,ep⟩ := hf
  have h1 : Degree (d+1) (fun x => a.1*f x) :=
    scale a.1 (show Degree (d+1) f from ⟨p,by omega,ep⟩)
  have h2 : Degree (d+1) (fun x => x*(a.2*f x)) := by
    refine ⟨0::p.map (fun c => a.2*c),?_,?_⟩
    · rw [List.length_cons,List.length_map]; omega
    · intro x; simp only [horner,scaled,ep]; grind
  have e : (fun x => apply a x * f x) =
      (fun x => a.1*f x + x*(a.2*f x)) := by
    funext x; unfold apply; grind
  rw [e]
  exact combine h1 h2

def term : List (Line K) → K → K
| [], _ => 1
| a::v, x => apply a x * term v x

theorem term_degree (v : List (Line K)) (d : Nat) (size : v.length ≤ d) :
    Degree d (term v) := by
  induction v generalizing d with
  | nil => exact base 1 d
  | cons a v ih =>
    cases d with
    | zero => simp at size
    | succ d =>
      have t := ih d (by simpa using size)
      exact affine a t

def total {A : Type} (f : A → K → K) : List A → K → K
| [], _ => 0
| a::as, x => f a x + total f as x

theorem terms {A : Type} (d : Nat) (f : A → K → K) (v : List A)
    (ok : ∀ a ∈ v, Degree d (f a)) : Degree d (total f v) := by
  induction v with
  | nil => exact base 0 d
  | cons a v ih =>
    rw [List.forall_mem_cons] at ok
    exact combine ok.1 (ih ok.2)

/-- A residual already expanded on this round's line. Its factors can
include publicly fixed gate constants that vary by row. -/
abbrev Polynomial (K : Type) := List (List (Line K))
def eval (p : Polynomial K) (x : K) := total term p x

theorem gate (p : Polynomial K) (cap : ∀ v ∈ p, v.length ≤ 7) :
    Degree 7 (eval p) :=
  terms 7 term p (fun v h => term_degree v 7 (cap v h))

abbrev Kind (K : Type) := Line K × List (K × Polynomial K)

def selected (kind : Kind K) (x : K) :=
  apply kind.1 x * total (fun z => fun r => z.1 * eval z.2 r) kind.2 x

def short (a : Kind K) := ∀ z ∈ a.2, ∀ v ∈ z.2, v.length ≤ 7

theorem selector (a : Kind K) (h : short a) : Degree 8 (selected a) :=
  affine a.1 (terms 7 _ a.2 (fun z hz => scale z.1 (gate z.2 (h z hz))))

/-- The outer list may enumerate both gate kinds and suffix assignments.
All suffix beta weights and t powers are scalars on this line. -/
theorem whole (v : List (Kind K)) (cap : ∀ a ∈ v, short a)
    {mask : K → K} (bounded : Degree 8 mask) :
    Degree 8 (fun x => total selected v x + mask x) :=
  combine (terms 8 selected v (fun a h => selector a (cap a h))) bounded

#print axioms differences
#print axioms affine
#print axioms term_degree
#print axioms gate
#print axioms selector
#print axioms whole
end GateDegree
