import Std

/-! Appendix C.5. Finite, real-coordinate purified query hybrids. Complex amplitudes
can use two real coordinates per basis element. The scalar ring is an arbitrary
linearly ordered commutative ring. Square-root upper bounds are specified by
inequalities on their squares, so no numerical approximations enter the proof.

The Rust anchors identify the schedule and the replayed answers. The ideal oracle
and its programming are experiments in the proof, not operations in Rust. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn commit_ood_composition<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_fri_rounds(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Hybrid
open Std Lean.Grind
attribute [local instance] Semiring.natCast

variable {R I J A B : Type} [CommRing R]

/-- A finite sum, with explicit enumeration of the coordinates. -/
def total (xs : List I) (f : I → R) : R :=
  match xs with
  | [] => 0
  | x::tail => f x + total tail f

theorem total_add (xs : List I) (f g : I → R) :
    total xs (fun i => f i + g i) = total xs f + total xs g := by
  induction xs with
  | nil => simp only [total]; grind
  | cons x xs ih => simp only [total, ih]; grind

theorem total_mul (xs : List I) (a : R) (f : I → R) :
    total xs (fun i => a * f i) = a * total xs f := by
  induction xs with
  | nil => simp only [total]; grind
  | cons x xs ih => simp only [total, ih]; grind

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

theorem total_mono {f g : I → R} (xs : List I) (h : ∀ i, f i ≤ g i) :
    total xs f ≤ total xs g := by
  induction xs with
  | nil => exact Std.le_refl _
  | cons i xs ih => simp only [total]; have := h i; grind

theorem total_nonneg (xs : List I) {f : I → R} (h : ∀ i, 0 ≤ f i) :
    0 ≤ total xs f := by
  induction xs with
  | nil => exact Std.le_refl _
  | cons i xs ih => simp only [total]; have := h i; grind

theorem square_bound {x b : R} (hb : 0 ≤ b) (h : x^2 ≤ b^2) :
    -b ≤ x ∧ x ≤ b := by
  constructor
  · by_cases he : -b ≤ x
    · exact he
    have h₁ : 0 < -x-b := by grind
    have h₂ : 0 < -x+b := by grind
    have := OrderedRing.mul_pos h₁ h₂
    grind
  · by_cases he : x ≤ b
    · exact he
    have h₁ : 0 < x-b := by grind
    have h₂ : 0 < x+b := by grind
    have := OrderedRing.mul_pos h₁ h₂
    grind

/-- A classical finite probability law. The support need not be uniform. -/
structure Law (R I : Type) [CommRing R] [LE R] where
  atoms : List I
  w : I → R
  nonneg : ∀ i, 0 ≤ w i
  normalized : total atoms w = 1

def Law.avg (d : Law R I) (f : I → R) := total d.atoms fun i => d.w i * f i

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Law.const (d : Law R I) (c : R) : d.avg (fun _ => c) = c := by
  unfold avg
  have he : (fun i => d.w i * c) = fun i => c * d.w i := by funext; grind
  rw [he, total_mul, d.normalized]
  grind

theorem Law.mono (d : Law R I) {f g : I → R} (h : ∀ i, f i ≤ g i) :
    d.avg f ≤ d.avg g :=
  total_mono _ fun i => OrderedRing.mul_le_mul_of_nonneg_left (h i) (d.nonneg i)

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Law.add (d : Law R I) (f g : I → R) :
    d.avg (fun i => f i + g i) = d.avg f + d.avg g := by
  unfold avg
  rw [← total_add]
  congr 1
  funext; grind

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Law.scale (d : Law R I) (c : R) (f : I → R) :
    d.avg (fun i => c * f i) = c * d.avg f := by
  unfold avg
  rw [← total_mul]
  congr 1
  funext; grind

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Law.sum (d : Law R I) (xs : List J) (f : I → J → R) :
    d.avg (fun i => total xs (f i)) = total xs (fun j => d.avg (fun i => f i j)) := by
  induction xs with
  | nil => simp only [total, Law.const]
  | cons j xs ih => simp only [total, Law.add, ih]

/-- The squared mean is bounded by the second moment. -/
theorem Law.jensen (d : Law R I) (f : I → R) :
    (d.avg f)^2 ≤ d.avg (fun i => (f i)^2) := by
  have h := d.mono (f := fun i => (2*d.avg f)*f i)
      (g := fun i => (f i)^2 + (d.avg f)^2) (fun i => by
        have := OrderedRing.sq_nonneg (a := f i - d.avg f)
        grind)
  rw [d.scale, d.add, d.const] at h
  grind

/-- Squared Euclidean norm, also the mass of the corresponding basis measurement. -/
def mass (xs : List I) (v : I → R) := total xs fun i => (v i)^2

def prob (ys : List J) (accept : J → Bool) (v : J → R) :=
  total ys fun j => if accept j then (v j)^2 else 0

/-- Squared change in a two-outcome Born probability is at most the squared
distance of unit purifications. The proof sums a square on each outcome,
with opposite signs on the two outcomes. -/
theorem born (ys : List J) (accept : J → Bool) (u v : J → R)
    (hu : mass ys u = 1) (hv : mass ys v = 1) :
    (prob ys accept u - prob ys accept v)^2 ≤ mass ys (fun j => u j - v j) := by
  let d := prob ys accept u - prob ys accept v
  have bound (zs : List J) :
      4*d*(2*(prob zs accept u - prob zs accept v) - (mass zs u - mass zs v)) ≤
      4*mass zs (fun j => u j - v j) + 2*d^2*(mass zs u + mass zs v) := by
    induction zs with
    | nil => simp only [prob, mass, total]; grind
    | cons j zs ih =>
      have sq := OrderedRing.sq_nonneg (a := d * (u j - v j))
      simp only [prob, mass, total] at ih ⊢
      cases h : accept j with
      | true =>
        have := OrderedRing.sq_nonneg (a := 2*(u j-v j) - d*(u j+v j))
        simp only [if_true]; grind
      | false =>
        have := OrderedRing.sq_nonneg (a := 2*(u j-v j) + d*(u j+v j))
        simp; grind
  have h := bound ys
  rw [hu, hv] at h
  dsimp [d] at h
  grind

/-- The suffix of a purified run, including any workspace and measurement
records, as an additive isometry into the final real-coordinate space. -/
structure Evolution (R : Type) [CommRing R] (xs : List I) (ys : List J) where
  run : (I → R) → J → R
  add : ∀ u v j, run (fun i => u i + v i) j = run u j + run v j
  norm : ∀ u, mass ys (run u) = mass xs u

def restrictTo (bad : I → Bool) (v : I → R) (i : I) : R := if bad i then v i else 0

/-- Two isometric futures agreeing off the edited coordinates cost at most
twice the projected norm. No orthogonality of their two images is assumed. -/
theorem projected {xs : List I} {ys : List J} (u v : Evolution R xs ys)
    (accept : J → Bool) (bad : I → Bool) (x : I → R) (hx : mass xs x = 1)
    (same : ∀ z : I → R, (∀ i, bad i = true → z i = 0) → u.run z = v.run z) :
    (prob ys accept (u.run x) - prob ys accept (v.run x))^2 ≤
      4 * mass xs (restrictTo bad x) := by
  let b := restrictTo bad x
  let g := fun i => x i - b i
  have eq : (fun i => g i + b i) = x := by funext i; dsimp [g]; grind
  have good := same g (by intro i hi; simp [g, b, restrictTo, hi]; grind)
  have diff : (fun j => u.run x j - v.run x j) =
      (fun j => u.run b j - v.run b j) := by
    funext j
    have hu := u.add g b j
    have hv := v.add g b j
    rw [eq, good] at hu
    rw [eq] at hv
    grind
  have h := born ys accept (u.run x) (v.run x) ((u.norm x).trans hx) ((v.norm x).trans hx)
  rw [diff] at h
  have h' := total_mono ys (f := fun j => (u.run b j - v.run b j)^2)
      (g := fun j => 2*((u.run b j)^2 + (v.run b j)^2)) (by
        intro j
        have := OrderedRing.sq_nonneg (a := u.run b j + v.run b j)
        grind)
  rw [total_mul, total_add] at h'
  change _ ≤ 2 * (mass ys (u.run b) + mass ys (v.run b)) at h'
  rw [u.norm, v.norm] at h'
  change _ ≤ 4 * mass xs b
  apply Std.le_trans h
  exact Std.le_trans h' (by grind)


/-- Nonzero Fourier cells of a basis term after a sequence of operations.
A query can change the frequency of one cell. Filtering on work-register
coordinates or a classical reply can discard terms, but cannot add a cell.
Cancellation and repeated visits are allowed. -/
inductive Reachable (A : Type) : Nat → List A → Prop where
  | initial : Reachable A 0 []
  | work {t xs ys} : Reachable A t xs → ys.Sublist xs → Reachable A t ys
  | query {t xs ys} (a : A) : Reachable A t xs →
      ys.Sublist (a::xs) → Reachable A (t+1) ys

theorem Reachable.sparse {t : Nat} {xs : List A} (h : Reachable A t xs) :
    xs.length ≤ t := by
  induction h with
  | initial => exact Nat.le_refl _
  | work _ h ih => exact Nat.le_trans h.length_le ih
  | query a _ h ih => have := h.length_le; simp only [List.length_cons] at this; omega

/-- A blind update shared by both tables cannot introduce a difference at
any address at which they agreed before. -/
theorem overlay {V : Type} (f g : A → V) (patch : A → Option V) (hidden : A → Bool)
    (same : ∀ a, hidden a = false → f a = g a) {a : A} (ha : hidden a = false) :
    (patch a).getD (f a) = (patch a).getD (g a) := by rw [same a ha]

def mark (R : Type) [CommRing R] (b : Bool) : R := if b then 1 else 0

/-- A union bound on a single basis term, without independence between
addresses. Empty batches or zero frequencies contribute zero. -/
theorem sparse_hit (d : Law R B) (hit : B → A → Bool) (p : R)
    (rare : ∀ a, d.avg (fun b => mark R (hit b a)) ≤ p) (cells : List A) :
    d.avg (fun b => mark R (cells.any (hit b))) ≤ (cells.length : R)*p := by
  induction cells with
  | nil => simp only [List.any_nil, mark, Bool.false_eq_true, if_false, Law.const,
      List.length_nil, Semiring.natCast_zero]; grind
  | cons a tail ih =>
    have h := d.mono (f := fun b => mark R ((a::tail).any (hit b)))
        (g := fun b => mark R (hit b a) + mark R (tail.any (hit b))) (by
          intro b
          simp only [List.any_cons]
          cases hit b a <;> cases tail.any (hit b) <;> simp [mark] <;> grind)
    rw [d.add] at h
    rw [List.length_cons, Semiring.natCast_succ]
    have := rare a
    grind

/-- After fixing a classical branch the *same* input state must work for
all private choices b. In the first comparison it is the state before the
reply in Fourier coordinates, and cells i lists the nonzero frequencies.
In the second it is the state of the prefix without hidden writes, and
cells i lists just the address in the query register. The isometries may
include arbitrary adaptive continuations. -/
structure Edit (R : Type) [CommRing R] [LE R] where
  Idx : Type
  Out : Type
  Coin : Type
  Addr : Type
  xs : List Idx
  ys : List Out
  d : Law R Coin
  x : Idx → R
  unit : mass xs x = 1
  cells : Idx → List Addr
  hit : Coin → Addr → Bool
  left : Coin → Evolution R xs ys
  right : Coin → Evolution R xs ys
  accept : Out → Bool
  agree : ∀ b z, (∀ i, (cells i).any (hit b) = true → z i = 0) →
    (left b).run z = (right b).run z

def Edit.change (e : Edit R) (b : e.Coin) : R :=
  prob e.ys e.accept ((e.left b).run e.x) - prob e.ys e.accept ((e.right b).run e.x)

def Edit.bad (e : Edit R) (b : e.Coin) (i : e.Idx) := (e.cells i).any (e.hit b)

def Edit.rare (e : Edit R) (p : R) : Prop :=
  0 ≤ p ∧ ∀ a, e.d.avg (fun b => mark R (e.hit b a)) ≤ p

theorem Edit.restricted (e : Edit R) {n : Nat} (sparse : ∀ i, (e.cells i).length ≤ n)
    {p : R} (rare : e.rare p) :
    e.d.avg (fun b => mass e.xs (restrictTo (e.bad b) e.x)) ≤ (n : R)*p := by
  unfold mass
  rw [Law.sum e.d e.xs (fun b i => (restrictTo (e.bad b) e.x i)^2)]
  have h := total_mono e.xs
      (f := fun i => e.d.avg (fun b => (restrictTo (e.bad b) e.x i)^2))
      (g := fun i => ((n : R)*p)*(e.x i)^2) (by
        intro i
        have he : (fun b => (restrictTo (e.bad b) e.x i)^2) =
            fun b => (e.x i)^2 * mark R ((e.cells i).any (e.hit b)) := by
          funext b
          unfold restrictTo bad mark
          split <;> grind
        dsimp only
        rw [he, Law.scale]
        have ha := sparse_hit e.d e.hit p rare.2 (e.cells i)
        have hn := OrderedRing.mul_le_mul_of_nonneg_right
            (OrderedRing.natCast_le_natCast_of_le _ _ (sparse i)) rare.1
        have hh := OrderedRing.mul_le_mul_of_nonneg_left (Std.le_trans ha hn)
            (OrderedRing.sq_nonneg (a := e.x i))
        grind)
  rw [total_mul] at h
  change _ ≤ ((n : R)*p) * mass e.xs e.x at h
  rw [e.unit] at h
  exact Std.le_trans h (by grind)

theorem Edit.square (e : Edit R) {n : Nat} (sparse : ∀ i, (e.cells i).length ≤ n)
    {p : R} (rare : e.rare p) :
    (e.d.avg e.change)^2 ≤ 4*((n : R)*p) := by
  have h := e.d.mono (f := fun b => e.change b ^ 2)
      (g := fun b => 4 * mass e.xs (restrictTo (e.bad b) e.x))
      (fun b => projected (e.left b) (e.right b) e.accept (e.bad b) e.x e.unit (e.agree b))
  rw [Law.scale] at h
  have ha := e.restricted sparse rare
  exact Std.le_trans (e.d.jensen e.change) (Std.le_trans h (by grind))

/-- The retained public branch can be correlated with the address law.
We need a bound only on the mean of the *conditional* upper envelopes. -/
structure Comparison (R : Type) [CommRing R] [LE R] where
  Branch : Type
  branches : Law R Branch
  edit : Branch → Edit R
  envelope : Branch → R
  rare : ∀ y, (edit y).rare (envelope y)

def Comparison.delta (c : Comparison R) :=
  c.branches.avg fun y => (c.edit y).d.avg (c.edit y).change

theorem Comparison.bound (c : Comparison R) {n : Nat}
    (sparse : ∀ y i, ((c.edit y).cells i).length ≤ n)
    {s : R} (hs : 0 ≤ s) (havg : (n : R) * c.branches.avg c.envelope ≤ s^2) :
    -(2*s) ≤ c.delta ∧ c.delta ≤ 2*s := by
  apply square_bound (by grind)
  have h := c.branches.mono
      (f := fun y => ((c.edit y).d.avg (c.edit y).change)^2)
      (g := fun y => 4 * ((n : R) * c.envelope y))
      (fun y => (c.edit y).square (sparse y) (c.rare y))
  rw [Law.scale, Law.scale] at h
  apply Std.le_trans (c.branches.jensen _)
  exact Std.le_trans h (by grind)


section Oracle
variable {V W : Type}

/-- A classical Fourier coordinate assignment, with the neutral frequency
specified explicitly. Swapping at the selected addresses is involutive. -/
def mix (targets : A → Bool) (f g : A → V) : A → V :=
  fun a => if targets a then g a else f a

theorem mix_swap (targets : A → Bool) (f g : A → V) :
    mix targets (mix targets f g) (mix targets g f) = f := by
  funext a; unfold mix; split <;> rfl

/-- The Fourier-basis ancilla starts at frequency zero (a uniform table in
the original basis). The ancillary register holds the former contents. -/
noncomputable def withFresh (zero : V) (z : W → (A → V) → R)
    (w : W) (f g : A → V) : R := by
  classical
  exact if g = fun _ => zero then z w f else 0

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
/-- The swap and the identity agree on every vector whose support is
frequency zero on all targets. This includes the retained old register. -/
theorem uniform_swap (zero : V) (targets : A → Bool) (z : W → (A → V) → R)
    (good : ∀ w f a, targets a = true → f a ≠ zero → z w f = 0)
    (w : W) (f g : A → V) :
    withFresh zero z w (mix targets f g) (mix targets g f) = withFresh zero z w f g := by
  classical
  have support (a b : A → V) (nz : withFresh zero z w a b ≠ 0) :
      mix targets a b = a ∧ mix targets b a = b := by
    unfold withFresh at nz
    split at nz
    next h =>
      have ha (i : A) (hit : targets i = true) : a i = zero := by
        by_cases e : a i = zero
        · exact e
        · exact False.elim (nz (good w a i hit e))
      constructor <;> funext i <;> unfold mix <;> split
      · rw [h, ha i (by assumption)]
      · rfl
      · rw [h, ha i (by assumption)]
      · rfl
    next => contradiction
  by_cases left : withFresh zero z w (mix targets f g) (mix targets g f) = 0
  · by_cases right : withFresh zero z w f g = 0
    · exact left.trans right.symm
    obtain ⟨a,b⟩ := support f g right
    rw [a,b]
  · obtain ⟨a,b⟩ := support _ _ left
    rw [mix_swap] at a b
    rw [←a, ←b]

omit [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
/-- Querying two tables with the same XOR action agrees on amplitudes
supported off the omitted addresses, including arbitrary work registers. -/
theorem query_same (xor : V → V → V) (f g : A → V) (hidden : A → Bool)
    (same : ∀ a, hidden a = false → f a = g a)
    (z : W → A → V → R) (good : ∀ w a r, hidden a = true → z w a r = 0)
    (w : W) (a : A) (r : V) :
    z w a (xor r (f a)) = z w a (xor r (g a)) := by
  cases h : hidden a with
  | false => rw [same a h]
  | true => rw [good _ _ _ h, good _ _ _ h]

end Oracle



/-- A joint description of two neighboring experiments. Each endpoint
is its actual averaged Born probability. The shared branch distribution
can include all classical prior history, work-register measurements and
the public request. The inner law is conditional on that branch. -/
def Comparison.connects (c : Comparison R) (a b : R) : Prop :=
  a = c.branches.avg (fun y =>
    (c.edit y).d.avg fun i => prob (c.edit y).ys (c.edit y).accept
      (((c.edit y).left i).run (c.edit y).x)) ∧
  b = c.branches.avg (fun y =>
    (c.edit y).d.avg fun i => prob (c.edit y).ys (c.edit y).accept
      (((c.edit y).right i).run (c.edit y).x))

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Law.sub (d : Law R I) (f g : I → R) :
    d.avg (fun i => f i - g i) = d.avg f - d.avg g := by
  have h := d.add (fun i => f i - g i) g
  have e : (fun i => f i - g i + g i) = f := by funext; grind
  rw [e] at h
  grind

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Comparison.difference (c : Comparison R) {a b : R} (h : c.connects a b) :
    c.delta = a - b := by
  rw [h.1,h.2, ← Law.sub]
  unfold Comparison.delta
  congr 1
  funext y
  rw [← Law.sub]
  rfl

/-- Failed attempts may change the entire subsequent computation.
On successful attempts require equal output laws under a coupling. -/
structure Abort (R : Type) [CommRing R] [LE R] (a b ε : R) where
  Coin : Type
  d : Law R Coin
  fail : Coin → Bool
  l : Coin → R
  r : Coin → R
  left : a = d.avg l
  right : b = d.avg r
  valid : ∀ i, (0 ≤ l i ∧ l i ≤ 1) ∧ (0 ≤ r i ∧ r i ≤ 1)
  onSuccess : ∀ i, fail i = false → l i = r i
  failure : d.avg (fun i => mark R (fail i)) ≤ ε

theorem Abort.bound {a b ε : R} (q : Abort R a b ε) :
    -ε ≤ a - b ∧ a - b ≤ ε := by
  have one (f g : q.Coin → R) (hf : ∀ i, f i ≤ 1) (hg : ∀ i, 0 ≤ g i)
      (same : ∀ i, q.fail i = false → f i = g i) :
      q.d.avg f - q.d.avg g ≤ ε := by
    rw [← Law.sub]
    apply Std.le_trans _ q.failure
    apply q.d.mono
    intro i
    cases h : q.fail i with
    | false => simp only [mark, Bool.false_eq_true, if_false]; have := same i h; grind
    | true => simp only [mark, if_true]; have := hf i; have := hg i; grind
  have h := one q.r q.l (fun i => (q.valid i).2.2) (fun i => (q.valid i).1.1)
    (fun i h => (q.onSuccess i h).symm)
  have h' := one q.l q.r (fun i => (q.valid i).1.2) (fun i => (q.valid i).2.1) q.onSuccess
  have hl := q.left
  have hr := q.right
  grind

/-- Telescoping for arbitrary intermediate games. No independence between
their changes is required. -/
theorem telescope (g : Nat → R) (n : Nat) (b : R)
    (step : ∀ i, i < n → -b ≤ g i - g (i+1) ∧ g i - g (i+1) ≤ b) :
    -((n : R)*b) ≤ g 0 - g n ∧ g 0 - g n ≤ (n : R)*b := by
  induction n with
  | zero => rw [Semiring.natCast_zero]; grind
  | succ n ih =>
    have s := step n (Nat.lt_succ_self _)
    have h := ih (fun i hi => step i (Nat.lt_succ_of_lt hi))
    rw [Semiring.natCast_succ]
    grind

/-- One independent answer per tree level, even when multiple queries
enter the same fiber. The terminal uses a duplicate-child parent. -/
def batchCount : Nat := 24 + 24 + 20 + 16 + 13 + 10 + 8 + 2 + 1 + 9 + 9

theorem batches : 2 * batchCount = 272 := by decide

/-- Semantic interface for one adjacent pair of multi-request games.
The input to each reprogramming comparison is the state before the
reply, with previous replacements in a separate overlay. For each query
comparison it is the prefix state computed *without* hidden writes.
The address bounds are local obligations on these experiments, rather
than assumptions about their distinguishing advantage. -/
structure Reply (R : Type) [CommRing R] [LE R] (t : Nat) (ρ η ε a b : R) where
  batchGame : Nat → R
  queryGame : Nat → R
  starts : batchGame 0 = a
  middle : batchGame batchCount = queryGame 0
  batch : ∀ i, i < batchCount → Comparison R
  query : ∀ i, i < t → Comparison R
  batchLink : ∀ i hi, (batch i hi).connects (batchGame i) (batchGame (i+1))
  queryLink : ∀ i hi, (query i hi).connects (queryGame i) (queryGame (i+1))
  prior : ∀ i hi y j, ∃ s, s ≤ t ∧
    Reachable _ s (((batch i hi).edit y).cells j)
  preAddress : ∀ i hi y, (batch i hi).envelope y ≤ ρ
  single : ∀ i hi y j, (((query i hi).edit y).cells j).length ≤ 1
  postAddress : ∀ i hi, (query i hi).branches.avg (query i hi).envelope ≤ η
  dropped : Abort R (queryGame t) b ε

theorem Reply.bound {t : Nat} {ρ η ε a b u v : R}
    (h : Reply R t ρ η ε a b)
    (hu : 0 ≤ u) (hu2 : (t : R)*ρ ≤ u^2) (hv : 0 ≤ v) (hv2 : η ≤ v^2) :
    -(272*u + 2*(t : R)*v + ε) ≤ a-b ∧ a-b ≤ 272*u + 2*(t : R)*v + ε := by
  have pre := telescope h.batchGame batchCount (2*u) (by
    intro i hi
    rw [← Comparison.difference _ (h.batchLink i hi)]
    apply Comparison.bound _ (n := t) _ hu
    · have he := (h.batch i hi).branches.mono (h.preAddress i hi)
      rw [Law.const] at he
      have ht : (0 : R) ≤ t := by
        have := OrderedRing.ofNat_nonneg (R := R) t
        rwa [Semiring.ofNat_eq_natCast] at this
      exact Std.le_trans (OrderedRing.mul_le_mul_of_nonneg_left he ht) hu2
    · intro y j
      obtain ⟨s,hs,hr⟩ := h.prior i hi y j
      exact Nat.le_trans hr.sparse hs)
  have post := telescope h.queryGame t (2*v) (by
    intro i hi
    rw [← Comparison.difference _ (h.queryLink i hi)]
    apply Comparison.bound _ (h.single i hi) hv
    rw [Semiring.natCast_one]
    have := h.postAddress i hi
    grind)
  have hab := h.dropped.bound
  rw [h.starts,h.middle] at pre
  have coeff : (batchCount : R) = 136 := by
    change ((136 : Nat) : R) = 136
    exact (Semiring.ofNat_eq_natCast _).symm
  rw [coeff] at pre
  grind

/-- Appendix C.5, Theorem 4. Game i has m−i genuine requests followed
by i simulated requests. The schedules, request distributions and quantum
continuations may depend on i. The two simultaneous bounds implement
the cap at one, without a square-root or absolute-value primitive. -/
theorem adaptive {t m : Nat} {ρ η ε u v : R}
    (game : Nat → R)
    (valid : ∀ i, i ≤ m → 0 ≤ game i ∧ game i ≤ 1)
    (reply : ∀ i, i < m → Reply R t ρ η ε (game i) (game (i+1)))
    (hu : 0 ≤ u) (hu2 : (t : R)*ρ ≤ u^2) (hv : 0 ≤ v) (hv2 : η ≤ v^2) :
    let budget := (m : R)*(272*u + 2*(t : R)*v + ε)
    (-1 ≤ game 0 - game m ∧ game 0 - game m ≤ 1) ∧
    (-budget ≤ game 0 - game m ∧ game 0 - game m ≤ budget) := by
  constructor
  · have ha := valid 0 (Nat.zero_le m)
    have hb := valid m (Nat.le_refl _)
    grind
  · exact telescope game m _ fun i hi => (reply i hi).bound hu hu2 hv hv2

end Fastpq.Security.Hybrid
