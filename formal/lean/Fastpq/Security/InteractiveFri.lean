import Fastpq.Security.Interactive

/-! Weighted mixed-arity FRI with arbitrary prover words. A surviving start
contributes one entry, so two paths landing at the same position remain two
entries. All probabilities in this file are integer counts, in units of one
original start. The external Reed–Solomon theorem is an explicit premise. -/

-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_DEGREES:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/fri_fold.rs::fn fold_coset(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn check_terminal_degree(

namespace Fastpq.Security
open Lean.Grind Fastpq.GraphDegree
open Sumeragi.Availability.Interpolation (evaluate)
noncomputable section
open scoped Classical
variable {K : Type u} {A : Type v} {B : Type w}

theorem tally_map (xs : List A) (f : A → B) (g : B → Nat) :
    tally (xs.map f) g = tally xs (fun x => g (f x)) := by
  induction xs <;> simp [*]

theorem tally_agreeing (xs : List A) (p : A → Prop) (g : A → Nat) :
    tally (agreeing xs p) g = tally xs (fun x => flag (p x)*g x) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    unfold agreeing at *
    by_cases h : p x <;> simp [flag, h, ih]

theorem tally_at_least (xs : List A) (p : A → Prop) (x : A) (hx : x ∈ xs) (hp : p x) :
    1 ≤ tally xs (fun y => flag (p y)) := by
  rw [← agreeing_count]
  exact List.length_pos_of_mem (on_agreeing.mpr ⟨hx,hp⟩)

def occurrences (xs : List K) (y : K) := tally xs (fun x => flag (x = y))

/-- Multiplicities encode a subprobability with every atom at most 1/|D|. -/
structure Weights (domain paths : List K) : Prop where
  support : paths ⊆ domain
  total : paths.length ≤ 8388608
  atom : ∀ y ∈ domain, domain.length * occurrences paths y ≤ 8388608

theorem initial_weights {domain : List K} (nd : domain.Nodup)
    (size : domain.length = 8388608) : Weights domain domain := by
  refine ⟨fun _ h => h, Nat.le_of_eq size, fun y hy => ?_⟩
  have one : occurrences domain y ≤ 1 := by
    unfold occurrences
    clear size hy
    induction domain with
    | nil => exact Nat.zero_le _
    | cons x xs ih =>
      obtain ⟨fresh, rest⟩ := List.nodup_cons.mp nd
      rw [tally_cons]
      by_cases h : x = y
      · have z : tally xs (fun x => flag (x = y)) = 0 := by
          rw [← agreeing_count]
          apply List.length_eq_zero_iff.mpr
          apply List.eq_nil_iff_forall_not_mem.mpr
          intro a ha
          obtain ⟨mem, eq⟩ := on_agreeing.mp ha
          exact fresh ((eq.trans h.symm) ▸ mem)
        rw [z]; simp [h, flag]
      · simpa [flag,h] using ih rest
  exact Nat.le_trans (Nat.mul_le_mul_left _ one) (by simp [size])

/-- A checked incoming equality preserves every copy of an agreeing start. -/
def trim (paths : List K) (predicted actual : K → K) :=
  agreeing paths (fun x => predicted x = actual x)

theorem trim_weights {domain paths : List K} (w : Weights domain paths)
    (predicted actual : K → K) : Weights domain (trim paths predicted actual) := by
  refine ⟨fun _ h => w.support (on_agreeing.mp h).1,
    Nat.le_trans (List.length_filter_le _ _) w.total, ?_⟩
  intro y hy
  apply Nat.le_trans _ (w.atom y hy)
  apply Nat.mul_le_mul_left
  unfold occurrences trim
  rw [tally_agreeing]
  apply tally_mono
  intro x _
  by_cases h : predicted x = actual x <;> simp [flag,h]

variable [Field K]

def Far (paths : List K) (d : Nat) (f : K → K) : Prop :=
  ∀ g : K → K, Represented d g →
    6 * tally paths (fun x => flag (f x = g x)) < 8388608

theorem trim_far {paths : List K} {d : Nat} {predicted : K → K}
    (far : Far paths d predicted) (actual : K → K) :
    Far (trim paths predicted actual) d actual := by
  intro g hg
  apply Nat.lt_of_le_of_lt _ (far g hg)
  apply Nat.mul_le_mul_left
  unfold trim
  rw [tally_agreeing]
  apply tally_mono
  intro x _
  by_cases h : predicted x = actual x <;> simp [flag,h]

theorem terminal_count {paths : List K} {f : K → K} (far : Far paths 2 f)
    (line : Represented 2 f) : paths.length ≤ 1398101 := by
  have h := far f line
  simp only [flag, ↓reduceIte, tally_const, Nat.mul_one] at h
  omega

/-- Shape of one layer, with the actual coset and the map defining a fiber. -/
structure FiberMap (D E : List K) (a : Nat) : Prop where
  arity : 0 < a
  size : D.length = E.length * a
  image : ∀ x ∈ D, x^a ∈ E
  fiber : ∀ y ∈ E, ∃ nodes : List K, nodes.length ≤ a ∧
    ∀ x ∈ D, x^a = y → x ∈ nodes

def descend (paths : List K) (a : Nat) := paths.map (fun x => x^a)

theorem push_weights {D E paths : List K} {a : Nat} (w : Weights D paths)
    (step : FiberMap D E a) : Weights E (descend paths a) := by
  refine ⟨?_, by simpa [descend] using w.total, ?_⟩
  · intro y hy
    obtain ⟨x, hx, rfl⟩ := List.mem_map.mp hy
    exact step.image _ (w.support hx)
  intro y hy
  obtain ⟨nodes, width, fiber⟩ := step.fiber y hy
  let inside := agreeing nodes (fun x => x ∈ D)
  have width' : inside.length ≤ a := Nat.le_trans (List.length_filter_le _ _) width
  have le : occurrences (descend paths a) y ≤ tally inside (occurrences paths) := by
    unfold occurrences descend
    rw [tally_map, tally_swap]
    apply tally_mono
    intro x hx
    by_cases h : x^a = y
    · rw [show flag (x^a = y) = 1 by simp [flag,h]]
      exact tally_at_least inside (fun z => x = z) x
        (on_agreeing.mpr ⟨fiber _ (w.support hx) h, w.support hx⟩) rfl
    · simp [flag,h]
  have m : D.length * tally inside (occurrences paths) ≤ inside.length * 8388608 := by
    rw [← tally_scale, ← tally_const]
    exact tally_mono fun x hx => w.atom x (on_agreeing.mp hx).2
  have t := Nat.le_trans m (Nat.mul_le_mul_right 8388608 width')
  rw [step.size, Nat.mul_comm E.length, Nat.mul_assoc] at t
  exact Nat.le_trans (Nat.mul_le_mul_left _ le) (Nat.le_of_mul_le_mul_left t step.arity)

def values (words : List (K → K)) (x : K) := words.map (fun w => w x)

def batch (words : List (K → K)) (coin : K) (x : K) :=
  evaluate (values words x) coin

def Joint (paths : List K) (d : Nat) (words : List (K → K)) : Prop :=
  ∃ ps : List (K → K), ps.length = words.length ∧ (∀ p ∈ ps, Represented d p) ∧
    8388608 ≤ 6 * tally paths (fun x => flag (values words x = values ps x))

/-- Exact reduced-rate range used by the q77 instance of the external weighted
correlated agreement theorem (Ben-Sasson et al., Theorem 4.2 and Corollary 4.4).
The counting measure on `coins` is over distinct extension-field scalars.
We require the theorem only for integer weights on these six profiles. -/
def WeightedAgreement (coins : List K) : Prop :=
  ∀ (domain paths : List K) (d : Nat) (words : List (K → K)),
    (domain.length,d) ∈ [(8388608,131072),(524288,8192),(32768,512),(4096,64),(512,8),(128,2)] →
    domain.Nodup → Weights domain paths →
    (words.length - 1) * 2^43 <
      tally coins (fun t => flag (¬Far paths d (batch words t))) →
    Joint paths d words

theorem agreement_cost {coins : List K} (wca : WeightedAgreement coins)
    {D paths : List K} {d : Nat} {words : List (K → K)}
    (profile : (D.length,d) ∈
      [(8388608,131072),(524288,8192),(32768,512),(4096,64),(512,8),(128,2)])
    (nd : D.Nodup) (w : Weights D paths) (bad : ¬Joint paths d words) :
    tally coins (fun t => flag (¬Far paths d (batch words t))) ≤ (words.length-1)*2^43 :=
  Nat.le_of_not_gt (fun h => bad (wca _ _ _ _ profile nd w h))

/-- Multiplication by X is just a zero coefficient at the front. -/
theorem rep_shift {f : K → K} {d : Nat} (h : Represented d f) :
    Represented (d+1) (fun x => x*f x) := by
  obtain ⟨p,hp,e⟩ := h
  exact ⟨0::p, by simp [hp], fun x => by rw [evaluate, e, AddCommMonoid.zero_add]⟩

theorem rep_power (a : Nat) : Represented (a+1) (fun x : K => x^a) := by
  induction a with
  | zero => simpa only [Semiring.pow_zero] using (PolynomialBounds.constant (1:K))
  | succ a ih =>
    simpa only [Semiring.pow_succ, CommSemiring.mul_comm] using rep_shift ih

/-- Substitute X^a in a width-(b+1) polynomial. -/
theorem rep_substitute {f : K → K} {b : Nat} (a : Nat) (h : Represented (b+1) f) :
    Represented (a*b+1) (fun x => f (x^a)) := by
  obtain ⟨p,hp,e⟩ := h
  rw [← funext e]
  clear e
  induction b generalizing p with
  | zero =>
    cases p with
    | nil => exact PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le _)
    | cons c cs =>
      have nil : cs = [] := List.length_eq_zero_iff.mp (by rw [List.length_cons] at hp; omega)
      subst cs
      simpa only [Nat.mul_zero, Nat.zero_add, evaluate, Semiring.mul_zero, Semiring.add_zero]
        using PolynomialBounds.constant c
  | succ b ih =>
    cases p with
    | nil => exact PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le _)
    | cons c cs =>
      have prev := ih cs (Nat.le_of_succ_le_succ hp)
      exact PolynomialBounds.mono
        (PolynomialBounds.add (PolynomialBounds.constant c)
          (PolynomialBounds.mul (rep_power a) prev))
        (by simp only [productWidth, Nat.mul_succ]; split <;> omega)

/-- Interleave one degree-bounded polynomial per fiber coefficient. -/
theorem lift_degree (a b : Nat) (ps : List (K → K))
    (bound : ∀ p ∈ ps, Represented (b+1) p) :
    Represented (a*b+ps.length) (fun x => evaluate (values ps (x^a)) x) := by
  induction ps with
  | nil => exact PolynomialBounds.mono PolynomialBounds.zero (Nat.zero_le _)
  | cons p ps ih =>
    have tail := rep_shift (ih fun q hq => bound q (.tail _ hq))
    exact PolynomialBounds.mono
      (PolynomialBounds.add (rep_substitute a (bound p (.head _))) tail)
      (by simp only [List.length_cons]; omega)

/-- The coefficients interpolate the *actual* committed word on each fiber.
There is no low-degree hypothesis on this word. -/
def Restricts (D : List K) (a : Nat) (words : List (K → K)) (f : K → K) : Prop :=
  ∀ x ∈ D, evaluate (values words (x^a)) x = f x

theorem lift_forbidden {D paths : List K} {a b : Nat} {words : List (K → K)}
    {f : K → K} (support : paths ⊆ D) (len : words.length = a)
    (fiber : Restricts D a words f) (far : Far paths (a*(b+1)) f) :
    ¬ Joint (descend paths a) (b+1) words := by
  rintro ⟨ps, size, bound, many⟩
  have degree := lift_degree a b ps bound
  rw [size, len, ← Nat.mul_succ] at degree
  apply Nat.not_le_of_gt (far _ degree)
  apply Nat.le_trans many
  apply Nat.mul_le_mul_left
  unfold descend
  rw [tally_map]
  apply tally_mono
  intro x hx
  apply flag_mono
  intro h
  exact (fiber x (support hx)).symm.trans (congrArg (fun v => evaluate v x) h)

/-- The exceptional beta set depends on the current word, never the next one.
Every next word preserves the invariant outside this one set. -/
theorem fold_step {coins : List K} (wca : WeightedAgreement coins)
    {D E paths : List K} {a b : Nat} {words : List (K → K)} {f : K → K}
    (map : FiberMap D E a) (nd : E.Nodup)
    (profile : (E.length,b+1) ∈
      [(8388608,131072),(524288,8192),(32768,512),(4096,64),(512,8),(128,2)])
    (w : Weights D paths) (far : Far paths (a*(b+1)) f)
    (len : words.length = a) (fiber : Restricts D a words f) :
    let next := descend paths a
    tally coins (fun t => flag (¬Far next (b+1) (batch words t))) ≤ (a-1)*2^43 ∧
      ∀ t, Far next (b+1) (batch words t) → ∀ g,
        Weights E (trim next (batch words t) g) ∧ Far (trim next (batch words t) g) (b+1) g := by
  have pushed := push_weights w map
  have cost := agreement_cost wca profile nd pushed (lift_forbidden w.support len fiber far)
  rw [len] at cost
  exact ⟨cost, fun _ ok g => ⟨trim_weights pushed _ g, trim_far ok g⟩⟩

end
end Fastpq.Security
