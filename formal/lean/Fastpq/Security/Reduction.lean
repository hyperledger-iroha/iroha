import Fastpq.Security.InteractiveSoundness
import Fastpq.Security.Oracle

/-! From interactive safety to a local tape test. The test recognizes
whether *some* legal prover continuation can lose the next invariant.
Choosing one witness per answer gives a single adaptive prover, so charging
all such answers simultaneously costs only one round's rate. The choice
depends on the recovered prefix, never on a later database lookup. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(

namespace Fastpq.Security.Oracle
open Game
noncomputable section
open scoped Classical

/-- A recovered prefix determines the full raw tape decoding and the
possible interactive continuations. Reject is always allowed. -/
structure Frontier (o : Alphabet) (a : Address) where
  raw : Nat → List Nat
  label : List Nat → Nat
  inverse : ∀ y ∈ o.values a, label (raw y) = y
  legal : Nat → History → Prop
  refuse : ∀ y, legal y (.stop false)
  e : Rat
  budget : e ∈ costs
  rest : List Rat

abbrev Parser (o : Alphabet) := (a : Address) → View → Frontier o a
variable {o : Alphabet} {a : Address}

def Frontier.choices (f : Frontier o a) (k : List Nat → History) :=
  ∀ y ∈ o.values a, f.legal y (k (f.raw y))

def Frontier.ask (f : Frontier o a) (k : List Nat → History) : History :=
  .read ((o.values a).map f.raw)
    (by rw [List.length_map]; exact Nat.lt_of_lt_of_le (Nat.two_pow_pos _) (o.size a)) k

def Ready (f : Frontier o a) :=
  ∀ k, f.choices k → Safe (f.ask k) (f.e :: f.rest)

def exceptional (f : Frontier o a) (y : Nat) :=
  ∃ u, f.legal y u ∧ ¬ Safe u f.rest

def frontierTest (p : Parser o) : Test := fun addr view y =>
  decide (Ready (p addr view) ∧ exceptional (p addr view) y)

private theorem head_rate (f : Frontier o a) :
    ((o.values a).countP (fun y => decide (Ready f ∧ exceptional f y)) : Rat) ≤
      ((o.values a).length : Rat) * f.e := by
  by_cases ok : Ready f
  · have sel (y : Nat) : ∃ u, f.legal y u ∧ (exceptional f y → ¬ Safe u f.rest) := by
      by_cases e : exceptional f y
      · obtain ⟨u, l, h⟩ := e
        exact ⟨u,l, fun _ => h⟩
      · exact ⟨.stop false, f.refuse y, fun h => False.elim (e h)⟩
    let k := fun t => Classical.choose (sel (f.label t))
    have spec (y : Nat) (hy : y ∈ o.values a) :
        f.legal y (k (f.raw y)) ∧ (exceptional f y → ¬ Safe (k (f.raw y)) f.rest) := by
      unfold k
      rw [f.inverse y hy]
      exact Classical.choose_spec (sel y)
    have step := ok k (fun y hy => (spec y hy).1)
    unfold Frontier.ask at step
    cases step with
    | @step _ bad _ _ _ _ rate cont =>
      rw [List.countP_map,List.length_map] at rate
      apply Rat.le_trans _ rate
      apply Rat.natCast_le_natCast.mpr
      have subset (y : Nat) (hy : y ∈ o.values a) (h : exceptional f y) : bad (f.raw y) = true := by
        cases hb : bad (f.raw y)
        · exact False.elim ((spec y hy).2 h (cont _ (List.mem_map.mpr ⟨y,hy,rfl⟩) hb))
        · rfl
      have mono (ys : List Nat) (sub : ys ⊆ o.values a) :
          ys.countP (fun y => decide (Ready f ∧ exceptional f y)) ≤ ys.countP (bad ∘ f.raw) := by
        induction ys with
        | nil => simp
        | cons y ys ih =>
          specialize ih fun _ h => sub (.tail _ h)
          rw [List.countP_cons, List.countP_cons]
          apply Nat.add_le_add ih
          by_cases e : exceptional f y
          · simp [ok,e,subset y (sub (.head _)) e]
          · simp [e]
      exact mono _ (fun _ h => h)
  · simp only [ok,false_and,decide_false]
    rw [List.countP_eq_zero.mpr (by simp)]
    exact Rat.mul_nonneg Rat.natCast_nonneg (rates.1 _ f.budget)

theorem rate (p : Parser o) : localRate o (frontierTest p) costs.sum := by
  intro d a
  let f := p a (previous d a)
  have one (e : Rat) (xs : List Rat) (all : ∀ x ∈ xs, 0 ≤ x) (member : e ∈ xs) :
      e ≤ xs.sum := by
    have pos (ys : List Rat) (h : ∀ y ∈ ys, 0 ≤ y) : 0 ≤ ys.sum := by
      induction ys with
      | nil => simp
      | cons y ys ih =>
        rw [List.sum_cons]
        exact Rat.add_nonneg (h y (.head _)) (ih fun z hz => h z (.tail _ hz))
    induction xs with
    | nil => contradiction
    | cons x xs ih =>
      have tail := fun y (hy : y ∈ xs) => all y (.tail _ hy)
      rw [List.sum_cons]
      rcases List.mem_cons.mp member with rfl|m
      · have := pos xs tail; grind
      · have := ih tail m; have := all x (.head _); grind
  exact Rat.le_trans (head_rate f) (Rat.mul_le_mul_of_nonneg_left
    (one f.e costs rates.1 f.budget) Rat.natCast_nonneg)

/-- The recovered verifier record follows a branch at each next tape.
The link asks only for inclusion of legal extensions and the prescribed
remaining round schedule. It makes no probability or flag assumption. -/
abbrev current (p : Parser o) (d : Table) (a : Address) := p a (previous d a)

inductive Path (p : Parser o) (d : Table) : Address → Prop where
  | endAt {a y} (cell : (a,y) ∈ d) (real : y ∈ o.values a)
      (last : (current p d a).legal y (.stop true)) : Path p d a
  | follow {a b y} (cell : (a,y) ∈ d) (real : y ∈ o.values a)
      (cost : (current p d a).rest = (current p d b).e :: (current p d b).rest)
      (extend : ∀ k, (current p d b).choices k →
         (current p d a).legal y ((current p d b).ask k))
      (tail : Path p d b) : Path p d a

theorem record {p : Parser o} {d : Table} (path : Path p d a)
    (start : Ready (current p d a)) : flagged (frontierTest p) d := by
  induction path with
  | @endAt a y mem _ last =>
    refine .inr ⟨(a,y),mem,decide_eq_true ⟨start, .stop true, last, ?_⟩⟩
    intro h
    cases h
  | @follow a b y mem _ cost extend _ ih =>
    by_cases e : exceptional (current p d a) y
    · exact .inr ⟨(a,y),mem,decide_eq_true ⟨start,e⟩⟩
    apply ih
    intro k valid
    rw [← cost]
    exact Classical.byContradiction fun bad => e ⟨_,extend k valid,bad⟩

/-- Instantiate the initial frontier from the ten-round q77 tree.
The dummy tape can select a different subsequent strategy on each outcome. -/
theorem ready_q77 {K : Type} [Lean.Grind.Field K] {coins zs D : List K}
    (space : ChallengeSpace coins zs D) (f : Frontier o a)
    (order : f.e :: f.rest = costs)
    (legal : ∀ y ∈ o.values a, ∀ u, f.legal y u → AlphaTree coins zs D u) :
    Ready f := by
  intro k valid
  rw [order]
  change Safe _ ((0:Rat) :: costs.drop 1)
  apply Safe.step (bad := fun _ => false)
  · simp
  intro raw h _
  obtain ⟨y,hy,rfl⟩ := List.mem_map.mp h
  exact alpha_safe space (legal y hy _ (valid y hy))

end
end Fastpq.Security.Oracle
