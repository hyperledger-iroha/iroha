import Fastpq.Security.CoherentPrivacy

/-! Appendix C.5. Prepare the support of the state at an oracle instruction.
Only the occupied columns pass through the physical instruction. A wire
that was blank on arrival can therefore become occupied on departure.
The decoder is an injective map of the physical output coordinates into
the observer's workspace. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.ObserverReal
open Std Lean.Grind Hybrid RawOperations RawExecution Coherent Observer
noncomputable section
open scoped Classical

variable {R X A Y Z C : Type} [CommRing R] {xs : List X} {as : List A} {ys : List Y}
  {zs : List Z}

def chain (a : Matrix R xs ys) (b : Matrix R ys zs) : Matrix R xs zs where
  entries z x := b.gate.run (fun y => a.entries y x) z
  columns := by
    have dot (v w : Y → R) :
        total zs (fun z => b.gate.run v z * b.gate.run w z) = total ys (fun y => v y * w y) := by
      change Quantum.dot zs (Workspace.apply ys b.entries v) (Workspace.apply ys b.entries w) =
        Quantum.dot ys v w
      rw [Workspace.adjoint]
      exact Workspace.sum_equal ys (fun y hy => congrArg (v y * ·) (b.columns.leftInverse w y hy))
    refine ⟨a.columns.unique,?_,?_⟩
    · intro x hx
      exact (dot _ _).trans (a.columns.unit x hx)
    · intro x hx i hi ne
      exact (dot _ _).trans (a.columns.orthogonal x hx i hi ne)

theorem chain_run (a : Matrix R xs ys) (b : Matrix R ys zs) (v : X → R) :
    (chain a b).gate.run v = b.gate.run (a.gate.run v) := by
  rw [apply_matrix a,linear_matrix b]
  rfl

def series (m : Nat → Matrix R xs xs) : List Nat → Matrix R ys xs → Matrix R ys xs
  | [], a => a
  | j :: js, a => series m js (chain a (m j))

theorem series_run (m : Nat → Matrix R xs xs) (js : List Nat) (a : Matrix R ys xs) (v : Y → R) :
    (series m js a).gate.run v = (execute m js).run (a.gate.run v) := by
  induction js generalizing a with
  | nil => rfl
  | cons j js ih => rw [series,ih,chain_run]; rfl

theorem idle_range (nd : xs.Nodup) (js : List Nat) (v : X → R)
    (support : ∀ x, x ∉ xs → v x = 0) :
    (execute (fun _ => (Route.id nd).matrix) js).run v = v := by
  have step : (Route.id nd).matrix.gate.run v = v := by
    funext x
    change total xs (fun i => ket R i x * v i) = _
    by_cases mem : x ∈ xs
    · rw [Workspace.single nd x mem]
      · rw [ket,if_pos rfl,Semiring.one_mul]
      · intro i _ ne
        rw [ket,if_neg (Ne.symm ne),Semiring.zero_mul]
    · rw [support x mem]
      refine (Workspace.sum_equal xs (v := fun _ => 0) ?_).trans ?_
      · intro i hi
        rw [ket,if_neg (show x ≠ i from fun eq => mem (eq ▸ hi)),Semiring.zero_mul]
      · rw [Workspace.constant,Semiring.mul_zero]
  induction js with
  | nil => rfl
  | cons j js ih =>
    change (execute (fun _ => (Route.id nd).matrix) js).run
      ((Route.id nd).matrix.gate.run v) = _
    rw [step,ih]

theorem ket_support (f : X → Y) (mem : ∀ x ∈ xs, f x ∈ ys) (v : X → R) :
    ∀ y, y ∉ ys → Coherent.sum xs (fun x => ket R (f x)) v y = 0 := by
  intro y out
  unfold Coherent.sum
  refine (Workspace.sum_equal xs (u := fun x => ket R (f x) y * v x) (v := fun _ => 0) ?_).trans ?_
  · intro x hx
    exact (congrArg (· * v x) (show ket R (f x) y = 0 from if_neg (show y ≠ f x from fun eq => out (eq ▸ mem _ hx)))).trans (Semiring.zero_mul _)
  · rw [Workspace.constant,Semiring.mul_zero]

def active (xs : List X) (v : X → R) := xs.filter (fun x => decide (v x ≠ 0))

theorem truncate (xs : List X) (v w : X → R) :
    total (active xs v) (fun x => w x * v x) = total xs (fun x => w x * v x) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    by_cases zero : v x = 0
    · simp [active,zero,total,Semiring.mul_zero,AddCommMonoid.zero_add] at ih ⊢
      exact ih
    · simp [active,zero,total] at ih ⊢
      exact congrArg (w x * v x + ·) ih

def prepare (xs : List X) (v : X → R) (unit : mass xs v = 1) :
    Matrix R [()] (active xs v) where
  entries x _ := v x
  columns := by
    refine ⟨by simp,?_,fun _ _ _ _ ne => False.elim (ne rfl)⟩
    intro _ _
    rw [truncate]
    simpa only [mass,Semiring.pow_two] using unit

theorem restrict_run (m : Matrix R xs ys) (v : X → R) :
    m.gate.run v = Coherent.sum (active xs v) (fun x y => m.entries y x) v := by
  funext y
  exact (truncate xs v (m.entries y)).symm

theorem prepare_run (input : Route (active xs v) as) (unit : mass xs v = 1) :
    (chain (prepare xs v unit) input.matrix).gate.run (fun _ => (1:R)) =
      Coherent.sum (active xs v) (fun x => ket R (input.send x)) v := by
  rw [chain_run]
  have first : (prepare xs v unit).gate.run (fun _ => (1:R)) = v := by
    funext x
    change total [()] (fun _ => v x * 1) = _
    rw [total,total,Semiring.mul_one,Semiring.add_zero]
  rw [first]
  rfl

end
end Fastpq.Security.ObserverReal
