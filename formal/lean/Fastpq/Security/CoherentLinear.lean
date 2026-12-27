import Fastpq.Security.ObserverCompiler

/-! Appendix C.5. Change of coordinates for a coherent observer. The
coefficients may have either sign. The sum in an output amplitude is
formed before squaring. Several orthogonal outputs can share a label. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn prepare_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Coherent
open Std Lean.Grind Hybrid RawOperations Observer RawExperiment QuerySampler OpeningView
noncomputable section

variable {R X Y Z W C H : Type} [CommRing R] {xs : List X} {ys : List Y} {zs : List Z}

def sum (xs : List X) (v : X → Y → R) (w : X → R) (y : Y) :=
  total xs (fun x => v x y * w x)

/-- Superpositions include the phase of every column. -/
def Linear (f : (Y → R) → Z → R) : Prop :=
  ∀ (X : Type) (xs : List X) (v : X → Y → R) (w : X → R),
    f (sum xs v w) = sum xs (fun x => f (v x)) w

theorem linear_matrix (m : Matrix R ys zs) : Linear m.gate.run := by
  intro X xs v w
  funext z
  change total ys (fun y => m.entries z y * total xs (fun x => v x y * w x)) =
    total xs (fun x => total ys (fun y => m.entries z y * v x y) * w x)
  simp only [← total_mul,← Workspace.scaleRight,Semiring.mul_assoc]
  exact Workspace.swap _ _ _

theorem apply_matrix (m : Matrix R xs ys) (v : X → R) :
    m.gate.run v = sum xs (fun x y => m.entries y x) v := rfl

theorem apply_basis (m : Matrix R xs ys) (x : X) (hx : x ∈ xs) :
    m.gate.run (ket R x) = fun y => m.entries y x := by
  funext y
  change total xs (fun i => m.entries y i * ket R x i) = _
  rw [Workspace.single m.columns.unique x hx]
  · rw [ket,if_pos rfl,Semiring.mul_one]
  · intro z _ ne
    rw [ket,if_neg ne,Semiring.mul_zero]

/-- Equality on each enumerated basis column implies equality on every
state, including input vectors entangled with the work coordinates. -/
theorem commute {T : Type} {ts : List T} (g : Matrix R xs ys) (a : Matrix R xs zs)
    (b : Matrix R ys ts) {f : (Z → R) → T → R} (lin : Linear f)
    (eq : ∀ x ∈ xs, b.gate.run (fun y => g.entries y x) = f (fun z => a.entries z x))
    (v : X → R) : b.gate.run (g.gate.run v) = f (a.gate.run v) := by
  rw [apply_matrix g,apply_matrix a,linear_matrix b,lin]
  funext t
  apply Workspace.sum_equal
  intro x hx
  simp only [eq x hx]

theorem linear_pull (pull : Z → Y) : Linear (fun v : Y → R => v ∘ pull) :=
  fun _ _ _ _ => rfl

theorem linear_fresh {A V : Type} (zero : V) (q : Nat) :
    Linear (fresh (R := R) (W := W) (A := A) zero q) := by
  classical
  intro X xs v w
  funext y
  by_cases blank : y.spare = fun _ => zero
  · simp only [fresh,withFresh,blank,if_true,sum]
  · simp only [fresh,withFresh,blank,if_false,sum,Semiring.zero_mul,Workspace.constant,
      Semiring.mul_zero]

theorem Linear.comp {f : (X → R) → Y → R} {g : (Y → R) → Z → R}
    (a : Linear f) (b : Linear g) : Linear (fun v => g (f v)) := by
  intro W ws m w
  exact (congrArg g (a W ws m w)).trans (b W ws _ w)

variable {B K : Type} [Field B] [Field K] {m : OpeningPrivacy.Map B K} {q : Nat}

theorem linear_swap (s : Swap R m q) (b : Bool) (c : s.Coin) :
    Linear (s.frame.action b c) := by
  cases b
  · exact linear_fresh _ _
  · exact (linear_fresh _ _).comp (linear_pull _)

variable [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K]
  {h : Hidden B K}

theorem linear_read (s : Read R h) (t : K) (b : Bool) (c : Nat × Pads B) :
    Linear ((s.frame t).action b c) := linear_pull _

omit [IsCharP B modulus] [IsCharP K modulus] [DecidableEq B] [DecidableEq K] in
theorem restrict (a : Matrix R xs ys) (lab : X → H) (out : Y → H)
    (preserve : ∀ y ∈ ys, ∀ x ∈ xs, a.entries y x ≠ 0 → out y = lab x)
    (event : H → Bool) (v : X → R) :
    prob xs (fun x => event (lab x)) v = prob ys (fun y => event (out y)) (a.gate.run v) := by
  have project {I : Type} (ls : List I) (tag : I → H) (u : I → R) :
      prob ls (fun i => event (tag i)) u = mass ls (fun i => if event (tag i) then u i else 0) := by
    apply Workspace.sum_equal
    intro i _
    split <;> grind only
  rw [project,project,← a.gate.norm]
  apply Workspace.sum_equal
  intro y hy
  apply congrArg (fun z : R => z^2)
  change total xs (fun x => a.entries y x * (if event (lab x) then v x else 0)) =
    if event (out y) then total xs (fun x => a.entries y x * v x) else 0
  split
  next yes =>
    apply Workspace.sum_equal
    intro x hx
    by_cases z : a.entries y x = 0
    · rw [z,Semiring.zero_mul,Semiring.zero_mul]
    rw [← preserve y hy x hx z,if_pos yes]
  next no =>
    have zero (l : List X) : total l (fun _ => (0:R)) = 0 := by
      induction l <;> simp only [total, *,AddCommMonoid.zero_add]
    apply Eq.trans _ (zero xs)
    apply Workspace.sum_equal
    intro x hx
    by_cases z : a.entries y x = 0
    · rw [z,Semiring.zero_mul]
    rw [← preserve y hy x hx z,if_neg no,Semiring.mul_zero]

end
end Fastpq.Security.Coherent
