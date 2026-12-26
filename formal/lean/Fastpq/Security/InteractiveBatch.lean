import Fastpq.Security.InteractiveFri

/-! The DEEP power batch. A retained column uses the shift X² and the two
linear factors. A quotient chunk uses X and one factor. The proof works for
arbitrary commitments and out-of-domain claims made before the scalar is drawn. -/

-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn new(z: F, trace_root:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security
open Lean.Grind Fastpq.GraphDegree
open Sumeragi.Availability.Interpolation (evaluate)
noncomputable section
open scoped Classical
variable {K : Type u} [Field K]

/-- Removing a leading X from a low-degree polynomial gives a representative
one coefficient shorter. Nonzero samples pin down the value at zero too. -/
theorem unshift {n m : Nat} {h : K → K} (known : Represented m h)
    (short : Represented (n+1) (fun x => x*h x))
    (small : n ≤ m) {xs : List K} (nd : xs.Nodup)
    (enough : m ≤ xs.length) (nz : ∀ x ∈ xs, x ≠ 0) :
    Represented n h := by
  obtain ⟨p, len, ev⟩ := short
  change ∀ x, evaluate p x = x*h x at ev
  have van : evaluate p 0 = 0 := by rw [ev, Semiring.zero_mul]
  have shorter : p.tail.length ≤ n := by rw [List.length_tail]; omega
  have equal : ∀ x, x * evaluate p.tail x = x * h x := by
    intro x
    rw [← ev]
    cases p with
    | nil => exact Semiring.mul_zero _
    | cons a ps =>
      simp only [evaluate, Semiring.zero_mul, Semiring.add_zero] at van
      simp only [List.tail_cons, evaluate, van, AddCommMonoid.zero_add]
  have unique := polynomial_unique known
    (show Represented m (evaluate p.tail) from
      ⟨_, Nat.le_trans shorter small, fun _ => rfl⟩)
    xs nd enough (fun x hx => by
      have e : x * (h x - evaluate p.tail x) = 0 := by
        have := equal x
        grind only
      exact AddCommGroup.sub_eq_zero_iff.mp ((Field.of_mul_eq_zero e).resolve_left (nz x hx)))
  exact ⟨_,shorter, fun x => (congrFun unique x).symm⟩

def shifted (two : Bool) (h : K → K) (x : K) :=
  if two then x * (x * h x) else x * h x

/-- A shift identity on the common agreement set is a polynomial identity. -/
theorem shifted_degree {h s : K → K} {two : Bool}
    (hb : Represented 131072 h) (sb : Represented 131072 s)
    {xs : List K} (nd : xs.Nodup) (enough : 131074 ≤ xs.length)
    (nz : ∀ x ∈ xs, x ≠ 0) (hits : ∀ x ∈ xs, shifted two h x = s x) :
    Represented (if two then 131070 else 131071) h := by
  have hs : Represented 131074 (shifted two h) := by
    cases two
    · exact PolynomialBounds.mono (rep_shift hb) (by decide)
    · exact rep_shift (rep_shift hb)
  have identity := polynomial_unique hs (PolynomialBounds.mono sb (by decide)) xs nd enough hits
  rw [← identity] at sb
  have many : 131072 ≤ xs.length := by omega
  cases two
  · exact unshift (n := 131071) hb sb (by decide) nd many nz
  · have mid : Represented 131073 (fun x => x*h x) := rep_shift hb
    have once := unshift (n := 131071) mid sb (by decide) nd (by omega) nz
    exact unshift (n := 131070) hb once (by decide) nd many nz

/-- The affine interpolant takes the claimed value at each out-of-domain
point. The denominator-cleared definition of the DEEP word is checked below. -/
structure DeepColumn (K : Type u) where
  two : Bool
  z : K
  zNext : K
  line : K → K
  source : K → K
  divided : K → K

def factor (c : DeepColumn K) (x : K) :=
  if c.two then (x-c.z)*(x-c.zNext) else x-c.z

def ColumnData (D : List K) (c : DeepColumn K) : Prop :=
  Represented 2 c.line ∧ ∀ x ∈ D, c.source x = c.line x + factor c x*c.divided x

def Realized (xs : List K) (c : DeepColumn K) (f : K → K) : Prop :=
  Represented 131072 f ∧ (∀ x ∈ xs, f x = c.source x) ∧ f c.z = c.line c.z ∧
    (c.two = true → f c.zNext = c.line c.zNext)

theorem reconstruct_column {D xs : List K} (sub : xs ⊆ D) (nd : xs.Nodup)
    (enough : 131074 ≤ xs.length) (nz : ∀ x ∈ xs, x ≠ 0)
    {c : DeepColumn K} (valid : ColumnData D c)
    {h s : K → K} (hb : Represented 131072 h) (sb : Represented 131072 s)
    (hits : ∀ x ∈ xs, c.divided x = h x ∧ shifted c.two c.divided x = s x) :
    ∃ f, Realized xs c f := by
  have bound := shifted_degree (two := c.two) hb sb nd enough nz (fun x hx => by
    obtain ⟨a,b⟩ := hits x hx
    rw [← b]
    simp [shifted,a])
  have linear (z : K) : Represented 2 (fun x => x-z) := by
    have id : Represented 2 (fun x : K => x) := by
      simpa only [Semiring.mul_one] using rep_shift (PolynomialBounds.constant (1:K))
    exact PolynomialBounds.sub id (PolynomialBounds.constant z)
  have deg : Represented (if c.two then 3 else 2) (factor c) := by
    unfold factor
    cases h : c.two
    · exact linear c.z
    · exact PolynomialBounds.mul (linear c.z) (linear c.zNext)
  refine ⟨fun x => c.line x + factor c x*h x, ?_, ?_, ?_, ?_⟩
  · apply PolynomialBounds.mono (PolynomialBounds.add valid.1 (PolynomialBounds.mul deg bound))
    cases c.two <;> decide
  · intro x hx
    rw [valid.2 x (sub hx), (hits x hx).1]
  · simp [factor, AddCommGroup.sub_self, Semiring.zero_mul, Semiring.add_zero]
  · intro two
    simp [factor, two, AddCommGroup.sub_self, Semiring.mul_zero, Semiring.zero_mul,
      Semiring.add_zero]

def deepPairs : List (DeepColumn K) → List (K → K)
  | [] => []
  | c::cs => c.divided :: shifted c.two c.divided :: deepPairs cs

theorem deepPairs_length (cs : List (DeepColumn K)) : (deepPairs cs).length = 2*cs.length := by
  induction cs <;> simp [deepPairs, *, Nat.mul_add]

theorem reconstruct_pairs {D xs : List K} (sub : xs ⊆ D) (nd : xs.Nodup)
    (enough : 131074 ≤ xs.length) (nz : ∀ x ∈ xs, x ≠ 0)
    {cs : List (DeepColumn K)} (valid : ∀ c ∈ cs, ColumnData D c)
    {ps : List (K → K)} (len : ps.length = (deepPairs cs).length)
    (bounded : ∀ p ∈ ps, Represented 131072 p)
    (hits : ∀ x ∈ xs, values (deepPairs cs) x = values ps x) :
    ∀ c ∈ cs, ∃ f, Realized xs c f := by
  induction cs generalizing ps with
  | nil => simp
  | cons c cs ih =>
    cases ps with
    | nil => simp [deepPairs] at len
    | cons h hs =>
      cases hs with
      | nil => simp [deepPairs] at len
      | cons s ps =>
        have split (x : K) (hx : x ∈ xs) :
            c.divided x = h x ∧ shifted c.two c.divided x = s x ∧
            values (deepPairs cs) x = values ps x := by
          simpa [deepPairs, values] using hits x hx
        intro a mem
        rcases List.mem_cons.mp mem with rfl|rest
        · exact reconstruct_column sub nd enough nz (valid _ (.head _))
            (bounded h (.head _)) (bounded s (.tail _ (.head _))) (fun x hx =>
              ⟨(split x hx).1,(split x hx).2.1⟩)
        · exact ih (fun q hq => valid q (.tail _ hq))
            (ps := ps) (by simpa [deepPairs] using len)
            (fun q hq => bounded q (.tail _ (.tail _ hq))) (fun x hx => (split x hx).2.2) a rest

/-- Common agreement yields a simultaneous candidate for all retained rows,
both quotient chunks and the independently committed composition mask. -/
def Listed (D : List K) (mask : K → K) (cs : List (DeepColumn K)) : Prop :=
  ∃ xs : List K, xs ⊆ D ∧ xs.Nodup ∧ 8388608 ≤ 6 * xs.length ∧
    (∃ r, Represented 131072 r ∧ ∀ x ∈ xs, r x = mask x) ∧
    ∀ c ∈ cs, ∃ f, Realized xs c f

theorem batch_lifts {D : List K} {mask : K → K} {cs : List (DeepColumn K)}
    (nd : D.Nodup) (nz : ∀ x ∈ D, x ≠ 0) (valid : ∀ c ∈ cs, ColumnData D c)
    (joint : Joint D 131072 (mask :: deepPairs cs)) : Listed D mask cs := by
  obtain ⟨ps,len,bounds,many⟩ := joint
  cases ps with
  | nil => simp at len
  | cons r ps =>
    let xs := agreeing D (fun x => values (mask :: deepPairs cs) x = values (r::ps) x)
    have sub : xs ⊆ D := fun _ h => (on_agreeing.mp h).1
    have unique : xs.Nodup := nd.sublist List.filter_sublist
    have count : 8388608 ≤ 6*xs.length := by unfold xs; rw [agreeing_count]; exact many
    have split (x : K) (hx : x ∈ xs) : mask x = r x ∧ values (deepPairs cs) x = values ps x := by
      simpa [values] using (on_agreeing.mp hx).2
    exact ⟨xs,sub,unique,count,⟨r,bounds _ (.head _),fun x hx => (split _ hx).1.symm⟩,
      reconstruct_pairs sub unique (by omega) (fun x hx => nz _ (sub hx)) valid
        (ps := ps) (by simpa using len) (fun p hp => bounds p (.tail _ hp))
        (fun x hx => (split x hx).2)⟩

theorem batch_step {coins : List K} (wca : WeightedAgreement coins)
    {D : List K} {mask : K → K} {cs : List (DeepColumn K)}
    (nd : D.Nodup) (size : D.length = 8388608) (nz : ∀ x ∈ D, x ≠ 0)
    (len : cs.length = 303) (valid : ∀ c ∈ cs, ColumnData D c)
    (excluded : ¬ Listed D mask cs) :
    let words := mask :: deepPairs cs
    tally coins (fun t => flag (¬Far D 131072 (batch words t))) ≤ 606*2^43 ∧
    ∀ t, Far D 131072 (batch words t) → ∀ f,
      Weights D (trim D (batch words t) f) ∧ Far (trim D (batch words t) f) 131072 f := by
  have w := initial_weights nd size
  have cost := agreement_cost wca (D := D) (d := 131072) (words := mask :: deepPairs cs)
    (by rw [size]; exact .head _) nd w (fun h => excluded (batch_lifts nd nz valid h))
  simp only [List.length_cons, deepPairs_length, len] at cost
  exact ⟨cost,fun _ ok f => ⟨trim_weights w _ f, trim_far ok f⟩⟩

end
end Fastpq.Security
