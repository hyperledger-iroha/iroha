import Iroha.Privacy.AdaptiveOpenings

/-!
# Counting successful proof-managed note draws

A fixed prefix can include the health decision, the authorization hedge,
trace sampling, and the separate SHAKE seed. Start from the **first unused
word**, including bytes already buffered. Assume the rest of the source
is uniform even given this prefix. Reject out-of-range words, draw the
next coefficient immediately after an acceptance and stop on exhaustion.

All counts use finite tapes of equal length. A gate can constrain both the
accepted coefficient and the number of attempts left on its acceptance.
This models the sampler before conditioning on commitments, subsequent
proof success or any witness-dependent decision.
-/

namespace Iroha.Privacy.NoteSampler

/-- Every length-n tape over an alphabet of q words, each exactly once. -/
def tapes (q : Nat) : Nat → List (List Nat)
  | 0 => [[]]
  | n + 1 => (List.range q).flatMap fun x => (tapes q n).map (x :: ·)

/-- Count tapes meeting a predicate. -/
def count (q n : Nat) (test : List Nat → Bool) : Nat :=
  (tapes q n).countP test

/-- Constraints on one canonical result and the remaining attempts for it.
A false constraint excludes the tape from a count. It never causes a retry. -/
structure Gate where
  accept : Nat → Bool
  spare : Nat → Bool

/-- On the first canonical word, pass the entire unused tape to the next
draw. Unused attempts are never skipped in the source. -/
def draw (p : Nat) (g : Gate) (next : List Nat → Bool) : Nat → List Nat → Bool
  | 0, _ | _ + 1, [] => false
  | k + 1, x :: xs =>
    if x < p then g.accept x && g.spare k && next xs else draw p g next k xs

/-- Sequence of draws with a fresh attempt allowance per coefficient. -/
def sample (p cap : Nat) : List Gate → List Nat → Bool
  | [] => fun _ => true
  | g :: gs => draw p g (sample p cap gs) cap

/-- Number of successful tickets per specific field value, allowing for
unexamined trailing words and restricting the stopping index. -/
def ways (q r : Nat) (spare : Nat → Bool) : Nat → Nat
  | 0 => 0
  | k + 1 => (if spare k then q ^ k else 0) + r * ways q r spare k

private theorem sumConst (xs : List Nat) (n : Nat) :
    (xs.map (fun _ => n)).sum = xs.length * n := by
  induction xs <;> simp [*, Nat.succ_mul, Nat.add_comm]

private theorem total (q n : Nat) : (tapes q n).length = q ^ n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    simp only [tapes, List.length_flatMap, List.length_map, ih, sumConst, List.length_range,
      Nat.pow_succ, Nat.mul_comm q]

private theorem weighted (xs : List Nat) (test : Nat → Bool) (w : Nat) :
    (xs.map (fun x => if test x then w else 0)).sum = xs.countP test * w := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    cases h : test x <;> simp [h, ih, Nat.succ_mul, Nat.add_comm]

private theorem branch (p r k m : Nat) (g : Gate) (next : List Nat → Bool) :
    count (p+r) (m+1) (draw p g next (k+1)) =
      (List.range p).countP g.accept * (if g.spare k then count (p+r) m next else 0) +
      r * count (p+r) m (draw p g next k) := by
  unfold count
  rw [tapes, List.countP_flatMap, List.range_add, List.map_append, List.sum_append,
    List.map_map]
  congr 1
  · rw [← weighted]
    apply congrArg List.sum
    apply List.map_congr_left
    intro x hx
    have h := List.mem_range.mp hx
    cases hx' : g.accept x <;> cases hk : g.spare k <;>
      simp [Function.comp_def, List.countP_map, draw, h, hx', hk]
  · have h : ∀ w : Nat, ((List.range r).map (fun _ => w)).sum = r * w := by
      intro w
      rw [sumConst, List.length_range]
    rw [← h]
    apply congrArg List.sum
    apply List.map_congr_left
    intro x _
    have hx : ¬ p + x < p := by omega
    simp [Function.comp_def, List.countP_map, draw, hx]

private theorem step (p r tail hits : Nat) (g : Gate) (next : List Nat → Bool)
    (suffix : ∀ extra, count (p+r) (tail+extra) next = hits * (p+r)^extra)
    (k extra : Nat) :
    count (p+r) (k+tail+extra) (draw p g next k) =
      (List.range p).countP g.accept * ways (p+r) r g.spare k * hits * (p+r)^extra := by
  induction k generalizing extra with
  | zero => simp [count, show draw p g next 0 = (fun _ => false) from rfl, ways]
  | succ k ih =>
    rw [show k+1+tail+extra = k+tail+extra+1 by omega, branch, ih extra,
      show k+tail+extra = tail+(k+extra) by omega, suffix, Nat.pow_add, ways]
    cases g.spare k <;>
      simp only [Bool.false_eq_true, if_false, if_true, Nat.mul_add, Nat.add_mul,
        Nat.mul_zero, Nat.zero_add] <;> ac_rfl

/-- Per-position contribution to the total successful count. -/
def weight (p r cap : Nat) (g : Gate) : Nat :=
  (List.range p).countP g.accept * ways (p+r) r g.spare cap

/-- Product of weights in source order. -/
def mass (p r cap : Nat) : List Gate → Nat
  | [] => 1
  | g :: gs => weight p r cap g * mass p r cap gs

/-- Exact product law on a fresh suffix. Extra trailing capacity scales
all counts equally even though the word cursor advances by variable steps. -/
theorem suffixCount (p r cap : Nat) (gs : List Gate) (extra : Nat) :
    count (p+r) (cap*gs.length+extra) (sample p cap gs) =
      mass p r cap gs * (p+r)^extra := by
  induction gs generalizing extra with
  | nil => simp [sample, count, total, mass]
  | cons g gs ih =>
    rw [List.length_cons, Nat.mul_succ, Nat.add_comm (cap * gs.length), sample,
      step p r _ _ g _ ih, mass]
    rfl

/-- Only the stopping rule is imposed. -/
def unrestricted (stop : Nat → Bool) : Gate := ⟨fun _ => true, stop⟩

/-- Also require a specific canonical coefficient. -/
def pinned {p : Nat} (slot : Fin p × (Nat → Bool)) : Gate :=
  ⟨(· == slot.1.val), slot.2⟩

/-- Conditional on sampling success at any specified allowed stopping
indices of positive mass, all vectors of n canonical outputs have probability
1/p^n. This includes exact rejection counts or no restriction on them. -/
theorem exactConditional (p r cap : Nat) (slots : List (Fin p × (Nat → Bool))) (extra : Nat) :
    let size := cap*slots.length+extra
    count (p+r) size (sample p cap (slots.map (fun s => unrestricted s.2))) =
      p^slots.length * count (p+r) size (sample p cap (slots.map pinned)) := by
  have factor : mass p r cap (slots.map (fun s => unrestricted s.2)) =
      p^slots.length * mass p r cap (slots.map pinned) := by
    induction slots with
    | nil => simp [mass]
    | cons x xs ih =>
      have one : (List.range p).countP (pinned x).accept = 1 := by
        change (List.range p).count x.1.val = 1
        rw [List.count_range, if_pos x.1.isLt]
      simp only [List.map_cons, List.length_cons, Nat.pow_succ, mass, weight, ih, one]
      simp only [pinned, unrestricted, List.countP_true, List.length_range, Nat.one_mul]
      ac_rfl
  have left := suffixCount p r cap (slots.map (fun s => unrestricted s.2)) extra
  have right := suffixCount p r cap (slots.map pinned) extra
  simp only [List.length_map] at left right
  dsimp only
  rw [left, right, factor, Nat.mul_assoc]

/-- Per-value multiplicity times p accounts for every tape except the r^k
all-rejected tapes in a single draw. -/
theorem allWords (p r k : Nat) :
    p * ways (p+r) r (fun _ => true) k + r^k = (p+r)^k := by
  induction k with
  | zero => simp [ways]
  | succ k ih =>
    rw [ways, if_pos rfl, Nat.mul_add, Nat.pow_succ r, Nat.pow_succ (p+r),
      Nat.mul_add ((p+r)^k)]
    calc
      _ = (p+r)^k*p + (p * ways (p+r) r (fun _ => true) k + r^k)*r := by
        rw [Nat.add_mul]
        ac_rfl
      _ = _ := by rw [ih]

private theorem union (s b d : Nat) (h : s + b = d) (n : Nat) :
    d^n*d ≤ s^n*d + n*b*d^n := by
  induction n with
  | zero => simp
  | succ n ih =>
    calc
      _ = d^n*d*s + d^n*d*b := by rw [Nat.pow_succ, ← Nat.mul_add, h]
      _ ≤ (s^n*d + n*b*d^n)*s + d^n*d*b :=
        Nat.add_le_add_right (Nat.mul_le_mul_right _ ih) _
      _ ≤ s^n*d*s + n*b*d^n*d + d^n*d*b := by
        rw [Nat.add_mul]
        exact Nat.add_le_add_right (Nat.add_le_add_left
          (Nat.mul_le_mul_left _ (show s ≤ d by omega)) _) _
      _ = _ := by
        rw [Nat.succ_mul, Nat.pow_succ d, Nat.pow_succ s, Nat.add_mul (n*b)]
        ac_rfl

/-- Probability of any exhausted draw among n is at most n·(r/(p+r))^cap.
The inequality is cross-multiplied and covers the all-rejected case. -/
theorem capLoss (p r cap n extra : Nat) :
    let d := (p+r)^cap
    let size := cap*n+extra
    let success := count (p+r) size
      (sample p cap (List.replicate n (unrestricted (fun _ => true))))
    (p+r)^size * d ≤ success * d + n * r^cap * (p+r)^size := by
  let g := unrestricted (fun _ => true)
  let s := p * ways (p+r) r (fun _ => true) cap
  have hm : mass p r cap (List.replicate n g) = s^n := by
    induction n with
    | zero => rfl
    | succ n ih =>
      rw [List.replicate_succ, mass, ih, Nat.pow_succ, Nat.mul_comm (s^n)]
      simp [weight, g, unrestricted, s]
  have hc := suffixCount p r cap (List.replicate n g) extra
  rw [List.length_replicate, hm] at hc
  dsimp only
  rw [hc, Nat.pow_add, Nat.pow_mul]
  have bound := Nat.mul_le_mul_right ((p+r)^extra)
    (union _ _ _ (allWords p r cap) n)
  rw [Nat.add_mul] at bound
  exact Nat.le_trans (Nat.le_of_eq (by ac_rfl)) (Nat.le_trans bound
    (Nat.le_of_eq (by dsimp only [s]; ac_rfl)))

/-- The SHAKE stream is fixed given the history and the separate seed.
Word-wise XOR is a permutation, even when its pad is all zeros. -/
theorem whitening (pad x : UInt64) : x ^^^ pad ^^^ pad = x := by
  rw [UInt64.xor_assoc, UInt64.xor_self, UInt64.xor_zero]

set_option exponentiation.threshold 512 in
/-- The largest profile has 557 base columns and 119 auxiliaries.
The scalar cost of all 16-attempt caps is below 2⁻⁴⁹² per *unfiltered*
ideal-source proof. This is not a conditional bound after release. -/
theorem activeProfiles :
    let n := 976 * (557 + 119) + 4 * (3 * 138 + 18431)
    n = 735156 ∧ 976 - 8 ≥ 2 * 136 + 2 * 4 + 1 ∧
    n * (2^32-1)^16 * 2^492 < (2^64)^16 := by decide

/-- A position can depend on earlier transformed words, including the
rejection counter and the transition from masked boundary draws to raw
FRI draws. The pad may depend only on that state. -/
structure Pad (S : Type) where
  word : S → UInt64
  advance : S → UInt64 → S

variable {S : Type}

/-- Convert raw input into the words tested by the canonical sampler. -/
def transform (pad : Pad S) (s : S) : List UInt64 → List UInt64
  | [] => []
  | x :: xs =>
    let y := x ^^^ pad.word s
    y :: transform pad (pad.advance s y) xs

/-- Recover the source from the tested words, advancing on the tested
word in both directions. -/
def unmask (pad : Pad S) (s : S) : List UInt64 → List UInt64
  | [] => []
  | y :: ys => (y ^^^ pad.word s) :: unmask pad (pad.advance s y) ys

/-- A fixed-length uniform fresh suffix remains uniform after whitening,
including a switch to the zero pad at an adaptive word boundary. -/
theorem whiteningBijection (pad : Pad S) (s : S) (xs : List UInt64) :
    unmask pad s (transform pad s xs) = xs ∧
    transform pad s (unmask pad s xs) = xs ∧
    (transform pad s xs).length = xs.length := by
  induction xs generalizing s with
  | nil => simp [transform, unmask]
  | cons x xs ih =>
    simp only [transform, unmask, whitening, List.length_cons]
    exact ⟨congrArg (List.cons x) (ih _).1, congrArg (List.cons x) (ih _).2.1,
      congrArg Nat.succ (ih _).2.2⟩

/-- PQA1 reserves a second healthy block, unequal to the first, only
when its domain-separated digest is nonzero. Enumerate blocks by distinct
natural-number labels. This does not assume anything about SHA-256. -/
def pairs (healthy : List Nat) (nonzero : Nat → Bool) : List (Nat × Nat) :=
  (healthy.filter nonzero).flatMap fun hedge =>
    (healthy.filter (· != hedge)).map fun first => (first, hedge)

/-- For G healthy blocks and Z yielding a zero seed, exactly (G−Z)(G−1)
ordered pairs reach the next step. No claim of first-block uniformity
after this additional condition is needed by the suffix theorem. -/
theorem hedgeMass (healthy : List Nat) (nonzero : Nat → Bool) (distinct : healthy.Nodup) :
    (pairs healthy nonzero).length =
      (healthy.filter nonzero).length * (healthy.length - 1) := by
  rw [pairs, List.length_flatMap, ← sumConst]
  apply congrArg List.sum
  apply List.map_congr_left
  intro hedge h
  rw [List.length_map, ← distinct.erase_eq_filter,
    List.length_erase_of_mem (List.mem_filter.mp h).1]

/-- Excluding one of three possible hedge blocks favors that same label
in the first position. -/
example :
    let outcomes := pairs [0,1,2] (· != 2)
    outcomes.length = 4 ∧ outcomes.countP (·.1 == 2) = 2 ∧
      outcomes.countP (·.1 == 1) = 1 := by decide

/-- One coefficient has two tries, the next one also has two. The first
acceptance always consumes a single word, and the second must come on its
last try. The fourth unused word gives three tapes per prescribed pair. -/
example :
    let slots : List (Fin 2 × (Nat → Bool)) := [(1, (· == 1)), (0, (· == 0))]
    let matchBoth := sample 2 2 (slots.map pinned)
    count 3 4 matchBoth = 3 ∧ matchBoth [1,2,0,0] ∧ ¬matchBoth [1,0,2,0] := by decide

/-! ## Repeated attempts on fresh residual tapes

Each round first fixes a count of remaining coefficients and a surplus
of trailing words. The ticket is a complete fresh residual tape
after the whitening permutation. A pair of transitions must agree on
every successful tape at every related history. Only exhausted tapes are
charged here. Distinct health filters, release policy, different statement
failures or changes to the oracle require independent coupling arguments.
-/
namespace Fresh

open Iroha.Privacy.AdaptiveOpenings
open Repeated

variable {L R : Type} {same : L × R → Bool}

/-- Require n accepted coefficients, allowing all possible stopping indices. -/
def complete (p cap n : Nat) :=
  sample p cap (List.replicate n (unrestricted (fun _ => true)))

/-- The denominator is the number of equally likely fresh raw suffixes. -/
def width (p r cap n extra : Nat) : Nat := (p+r)^(cap*n+extra)

/-- Each rejected tape is charged once regardless of where exhaustion occurs. -/
def lost (p r cap n extra : Nat) : Nat :=
  width p r cap n extra - count (p+r) (cap*n+extra) (complete p cap n)

/-- Charge at most one full rejection run per requested coefficient. -/
theorem exhaustion (p r cap n extra : Nat) :
    lost p r cap n extra * (p+r)^cap ≤ n*r^cap * width p r cap n extra := by
  have h := capLoss p r cap n extra
  dsimp only at h
  unfold lost width complete
  rw [Nat.sub_mul]
  omega

/-- One common-tape coupling, with each marginal a function only of its
own history and the new tape. Stopped states can use constant transitions. -/
def coupled (p r cap n extra : Nat) (pos : 0 < p+r)
    (left : L → List Nat → L) (right : R → List Nat → R)
    (sync : ∀ z, same z → ∀ t ∈ tapes (p+r) (cap*n+extra), complete p cap n t →
      same (left z.1 t, right z.2 t)) : Round same where
  left x := (tapes (p+r) (cap*n+extra)).map (left x)
  right y := (tapes (p+r) (cap*n+extra)).map (right y)
  joint z := (tapes (p+r) (cap*n+extra)).map fun t => (left z.1 t, right z.2 t)
  d := width p r cap n extra
  b := lost p r cap n extra
  positive := Nat.pow_pos pos
  width _ := by rw [List.length_map, total]; rfl
  first _ := by simp [Function.comp_def]
  second _ := by simp [Function.comp_def]
  loss z h := by
    rw [List.countP_map]
    have partition (ts : List (List Nat)) :
        ts.countP (fun t => !complete p cap n t) + ts.countP (complete p cap n) = ts.length := by
      induction ts with
      | nil => rfl
      | cons x xs ih => cases hx : complete p cap n x <;> simp [hx] <;> omega
    have pr := partition (tapes (p+r) (cap*n+extra))
    rw [total] at pr
    unfold lost width count
    refine Nat.le_trans (List.countP_mono_left (q := fun t => !complete p cap n t) ?_) (by omega)
    intro t ht bad
    cases hv : complete p cap n t with
    | false => simp [hv]
    | true => simp [sync z h t ht hv] at bad

private theorem scaleLoss (p r cap n extra k : Nat) (positive : 0 < p+r)
    (word : n * r^cap * k < (p+r)^cap) :
    lost p r cap n extra * k < width p r cap n extra := by
  have pos : 0 < width p r cap n extra := Nat.pow_pos positive
  apply Nat.lt_of_mul_lt_mul_right (a := (p+r)^cap)
  calc
    _ = lost p r cap n extra * (p+r)^cap * k := by ac_rfl
    _ ≤ n*r^cap * width p r cap n extra * k :=
      Nat.mul_le_mul_right _ (exhaustion p r cap n extra)
    _ = n*r^cap * k * width p r cap n extra := by ac_rfl
    _ < _ := by rw [Nat.mul_comm (width p r cap n extra)]; exact Nat.mul_lt_mul_of_pos_right word pos

/-- Number of canonical Goldilocks words. -/
def modulus : Nat := 2^64 - 2^32 + 1

/-- Number of 64-bit words outside the field. -/
def rejected : Nat := 2^32 - 1

set_option exponentiation.threshold 512 in
/-- Convert the exact loss count into a bound for the production words.
Use at most the full profile count, even after some draws have been spent. -/
theorem tailBound (n extra : Nat) (bound : n ≤ 735156) :
    let p := modulus
    let r := rejected
    lost p r 16 n extra * 2^492 < width p r 16 n extra := by
  intro p r
  have q : p + r = 2^64 := by decide
  have word : n * r^16 * 2^492 < (p+r)^16 := by
    rw [q]
    exact Nat.lt_of_le_of_lt
      (Nat.mul_le_mul_right _ (Nat.mul_le_mul_right _ bound)) activeProfiles.2.2
  exact scaleLoss p r 16 n extra _ (by rw [q]; decide) word

/-- Uniform per-round cap loss composes over different tape sizes. Apply
with scale 2^492 from tailBound. The sharper lossCap remains available in
selectedGap for positive observable selection counts. -/
theorem retryBound (ks : List (Round same)) (scale : Nat)
    (each : ∀ k ∈ ks, k.b * scale ≤ k.d) :
    lossCap ks * scale ≤ ks.length * Repeated.mass ks := by
  refine Nat.le_trans (Nat.mul_le_mul_right _ (improvesUnion ks)) ?_
  induction ks with
  | nil => simp [Repeated.mass, budget]
  | cons k ks ih =>
    have head := each k (by simp)
    have tail := ih (fun i hi => each i (by simp [hi]))
    simp only [List.length_cons, Repeated.mass, budget, Nat.add_mul, Nat.one_mul]
    calc
      _ = k.d * (budget ks * scale) + (k.b * scale) * Repeated.mass ks := by ac_rfl
      _ ≤ k.d * (ks.length * Repeated.mass ks) + k.d * Repeated.mass ks :=
        Nat.add_le_add (Nat.mul_le_mul_left _ tail) (Nat.mul_le_mul_right _ head)
      _ = _ := by ac_rfl

/-- Each history gets a fresh suffix. The word budget is fixed for this
round. A reduction may count even unused dummy draws against it when
charging exhaustion. -/
structure Attempt (same : L × R → Bool) where
  draws : Nat
  extra : Nat
  within : draws ≤ 735156
  left : L → List Nat → L
  right : R → List Nat → R
  sync : ∀ z, same z →
    ∀ t ∈ tapes (modulus+rejected) (16*draws+extra), complete modulus 16 draws t →
      same (left z.1 t, right z.2 t)

/-- Project a pair of histories onto the two prescribed marginal kernels. -/
def Attempt.round (a : Attempt same) : Round same :=
  coupled modulus rejected 16 a.draws a.extra (by decide) a.left a.right a.sync

set_option exponentiation.threshold 512 in
/-- For the registered word size, rejection cap and worst-case trace
width, even adaptive attempts lose at most one part in 2^492 per
attempt to field exhaustion alone. The denominator includes failed
attempts, and no release or transcript law is inferred from this. -/
theorem registeredRetries (xs : List (Attempt same)) :
    lossCap (xs.map Attempt.round) * 2^492 ≤ xs.length * Repeated.mass (xs.map Attempt.round) := by
  rw [← List.length_map (f := Attempt.round) (as := xs)]
  apply retryBound
  intro k hk
  obtain ⟨a, _, rfl⟩ := List.mem_map.mp hk
  exact Nat.le_of_lt (tailBound a.draws a.extra a.within)

/-- Toy two-word alphabet. Each fresh attempt allows one word and
rejects the second symbol. Matched histories agree on success and one
side records an extra flag on exhaustion. -/
private def toy : Round (fun z : Bool × Bool => z.1 == z.2) :=
  coupled 1 1 1 1 0 (by decide)
    (fun h t => h || !complete 1 1 1 t) (fun h _ => h)
    (by
      rintro ⟨x, y⟩ h t _ ok
      simp only [Bool.not_true, Bool.or_false, ok]
      exact h)

/-- With two fresh tickets per step, all but one of the four paths can
exhaust before completion. The bound is exact. -/
example :
    let ks := [toy, toy]
    Repeated.mass ks = 4 ∧ lossCap ks = 3 ∧
      (run Round.left ks false).countP id = 3 ∧
      (run Round.right ks false).countP id = 0 := by decide

end Fresh

/-! ## Lifting adaptive opening translations to residual sampler tapes

Fix the consumed prefix, alphabet, tape length, cap and requested number
of canonical coefficients separately for each attempt.
A successful draw separates one canonical value from its rejected words.
Retain the exact ordered rejection lists and unused suffix as a frame. Any
bijection on the complete coefficient vector, even one chosen separately
for each frame, can replace just the accepted words. A failed tape stays
fixed. The counting argument may inspect a complete tape before choosing
the translation. It makes no claim about streaming implementation.
-/
namespace TapeCoupling

open AdaptiveOpenings

/-- Complete coefficient vectors in source order. -/
def Coins (p : Nat) : Nat → Type
  | 0 => Unit
  | n+1 => Fin p × Coins p n

/-- All rejected words before each acceptance and the untouched suffix. -/
def Frame : Nat → Type
  | 0 => List Nat
  | n+1 => List Nat × Frame n

private def pull (p : Nat) : Nat → List Nat → Option (Fin p × List Nat × List Nat)
  | 0, _ | _+1, [] => none
  | k+1, x :: xs =>
    if h : x < p then some (⟨x, h⟩, [], xs)
    else (pull p k xs).map fun (y, bad, rest) => (y, x :: bad, rest)

/-- Use the next word immediately after acceptance. A cap failure or
insufficient tape returns a common failure marker. -/
def extract (p cap : Nat) : (n : Nat) → List Nat → Option (Coins p n × Frame n)
  | 0, xs => some ((), xs)
  | n+1, xs =>
    match pull p cap xs with
    | none => none
    | some (x, bad, rest) =>
      (extract p cap n rest).map fun (c, f) => ((x, c), (bad, f))

/-- Put canonical symbols back into the accepted positions. -/
def put {p : Nat} : {n : Nat} → Coins p n → Frame n → List Nat
  | 0, _, xs => xs
  | _+1, (x, c), (bad, f) => bad ++ x.val :: put c f

private theorem pullAgrees (p k : Nat) (g : Gate) (xs : List Nat) (next : List Nat → Bool) :
    draw p g next k xs =
      match pull p k xs with
      | none => false
      | some (x, bad, rest) =>
        g.accept x.val && g.spare (k - (bad.length+1)) && next rest := by
  induction k generalizing xs with
  | zero => rfl
  | succ k ih =>
    cases xs with
    | nil => rfl
    | cons x xs =>
      by_cases ok : x < p
      · simp [pull, draw, ok]
      · rw [draw, if_neg ok, ih]
        cases h : pull p k xs <;> simp [pull, ok, h]

/-- Check the original restrictions after parsing. Each rejected word
and the accepted word use one attempt. No failed check causes a retry. -/
def permits (p cap : Nat) : (gs : List Gate) → Coins p gs.length → Frame gs.length → Bool
  | [], _, _ => true
  | g :: gs, (x, c), (bad, f) =>
    g.accept x.val && g.spare (cap - (bad.length+1)) && permits p cap gs c f

/-- Exact correspondence for any sequence of value and stopping-index
restrictions, including combinations of pinned and unrestricted draws. -/
theorem gated (p cap : Nat) (gs : List Gate) (xs : List Nat) :
    sample p cap gs xs =
      match extract p cap gs.length xs with
      | none => false
      | some (c, f) => permits p cap gs c f := by
  induction gs generalizing xs with
  | nil => rfl
  | cons g gs ih =>
    rw [sample, pullAgrees]
    dsimp only [List.length_cons]
    rw [extract]
    cases picked : pull p cap xs with
    | none => rfl
    | some triple =>
      obtain ⟨x, bad, rest⟩ := triple
      simp only [ih]
      cases h : extract p cap gs.length rest <;> simp [permits]

/-- This parser succeeds on exactly the tapes counted by the sampler. -/
theorem completes (p cap n : Nat) (xs : List Nat) :
    (extract p cap n xs).isSome = Fresh.complete p cap n xs := by
  unfold Fresh.complete
  induction n generalizing xs with
  | zero => rfl
  | succ n ih =>
    rw [List.replicate_succ, sample, pullAgrees, extract]
    cases h : pull p cap xs with
    | none => rfl
    | some triple =>
      obtain ⟨x, bad, rest⟩ := triple
      simpa [unrestricted] using ih rest

private theorem single {p k : Nat} {xs bad rest : List Nat} {x : Fin p}
    (h : pull p k xs = some (x, bad, rest)) :
    bad ++ x.val :: rest = xs ∧
      ∀ y : Fin p, ∀ ys, pull p k (bad ++ y.val :: ys) = some (y, bad, ys) := by
  induction k generalizing xs bad with
  | zero => cases h
  | succ k ih =>
    cases xs with
    | nil => cases h
    | cons a xs =>
      by_cases ok : a < p
      · simp [pull, ok] at h
        obtain ⟨rfl, rfl, rfl⟩ := h
        exact ⟨rfl, fun y ys => by simp [pull, y.isLt]⟩
      · simp only [pull, dif_neg ok, Option.map_eq_some_iff] at h
        obtain ⟨⟨b, tail, after⟩, prev, eq⟩ := h
        cases eq
        obtain ⟨back, forward⟩ := ih prev
        exact ⟨by simp [back], fun y ys => by simp [pull, ok, forward]⟩

variable {p cap n : Nat} {xs : List Nat} {c : Coins p n} {f : Frame n}

/-- Changing any accepted values preserves the entire frame and succeeds
at precisely the same positions, even at the last allowed word. -/
theorem rebuild (h : extract p cap n xs = some (c, f)) :
    put c f = xs ∧ ∀ d : Coins p n, extract p cap n (put d f) = some (d, f) := by
  induction n generalizing xs with
  | zero =>
    cases h
    refine ⟨rfl, ?_⟩
    intro d
    cases d
    rfl
  | succ n ih =>
    rw [extract] at h
    cases picked : pull p cap xs with
    | none => simp [picked] at h
    | some triple =>
      obtain ⟨x, bad, rest⟩ := triple
      simp only [picked, Option.map_eq_some_iff] at h
      obtain ⟨⟨c', f'⟩, read, eq⟩ := h
      cases eq
      obtain ⟨head, anyHead⟩ := single picked
      obtain ⟨tail, anyTail⟩ := ih read
      refine ⟨by rw [put, tail, head], ?_⟩
      intro d
      obtain ⟨y, ds⟩ := d
      rw [put, extract, anyHead]
      simp [anyTail]

private theorem admitted (q m : Nat) (t : List Nat) :
    t ∈ tapes q m ↔ t.length = m ∧ ∀ x ∈ t, x < q := by
  induction m generalizing t with
  | zero => cases t <;> simp [tapes]
  | succ m ih =>
    cases t with
    | nil => simp [tapes]
    | cons x xs => simp [tapes, ih, and_assoc, and_left_comm, and_comm]

private theorem distinct (q m : Nat) : (tapes q m).Nodup := by
  induction m with
  | zero => simp [tapes]
  | succ m ih =>
    rw [tapes, List.Nodup, List.pairwise_flatMap]
    constructor
    · intro a _
      rw [List.pairwise_map]
      exact List.Pairwise.imp (fun {_ _} ne eq => ne (List.cons.inj eq).2) ih
    · refine List.Pairwise.imp ?_ List.nodup_range
      intro a b ne x hx y hy eq
      obtain ⟨_, _, rfl⟩ := List.mem_map.mp hx
      obtain ⟨_, _, rfl⟩ := List.mem_map.mp hy
      exact ne (List.cons.inj eq).1

private theorem interchangeable (q : Nat) (le : p ≤ q) (d : Coins p n) :
    (put c f).length = (put d f).length ∧
    ((∀ x ∈ put c f, x < q) ↔ (∀ x ∈ put d f, x < q)) := by
  induction n with
  | zero => exact ⟨rfl, Iff.rfl⟩
  | succ n ih =>
    obtain ⟨x, c⟩ := c
    obtain ⟨y, d⟩ := d
    obtain ⟨bad, f⟩ := f
    obtain ⟨len, ok⟩ := ih (c:=c) (f:=f) d
    have hx := Nat.lt_of_lt_of_le x.isLt le
    have hy := Nat.lt_of_lt_of_le y.isLt le
    constructor
    · simp [put, len]
    · simp only [put, List.forall_mem_append, List.forall_mem_cons]
      simp [hx, hy, ok]

/-- Lift a whole-vector map to the actual residual tape, with identity
on failure. The map is allowed to depend on the frame. -/
def lift (cap : Nat) (change : Frame n → Coins p n → Coins p n) (t : List Nat) : List Nat :=
  match extract p cap n t with
  | none => t
  | some (c, f) => put (change f c) f

theorem inverse (cap : Nat) (change undo : Frame n → Coins p n → Coins p n)
    (cancel : ∀ f c, undo f (change f c) = c) (xs : List Nat) :
    lift cap undo (lift cap change xs) = xs := by
  cases h : extract p cap n xs with
  | none => simp [lift, h]
  | some pair =>
    obtain ⟨c, f⟩ := pair
    obtain ⟨back, again⟩ := rebuild h
    simp [lift, h, again, cancel, back]

private theorem mapsWithin (r size cap : Nat) (change : Frame n → Coins p n → Coins p n)
    (mem : xs ∈ tapes (p+r) size) : lift cap change xs ∈ tapes (p+r) size := by
  cases h : extract p cap n xs with
  | none => simpa [lift, h] using mem
  | some pair =>
    obtain ⟨c, f⟩ := pair
    obtain ⟨len, valid⟩ := interchangeable (c:=c) (f:=f) (p+r) (by omega) (change f c)
    rw [admitted, ← (rebuild h).1, len, valid] at mem
    simpa [admitted, lift, h] using mem

/-- Every finite uniform tape is still counted once. Covering arbitrary
lengths also covers an extra buffered suffix and shortages. -/
theorem rearranges (r size cap : Nat) (change undo : Frame n → Coins p n → Coins p n)
    (left : ∀ f c, undo f (change f c) = c) (right : ∀ f c, change f (undo f c) = c) :
    ((tapes (p+r) size).map (lift cap change)).Perm (tapes (p+r) size) := by
  let all := tapes (p+r) size
  rw [List.perm_iff_count]
  intro y
  have key (x : List Nat) : lift cap change x = y ↔ x = lift cap undo y := by
    constructor
    · intro eq
      rw [← eq, inverse cap change undo left]
    · intro eq
      rw [eq, inverse cap undo change right]
  have hits :
      (all.map (lift cap change)).count y = all.count (lift cap undo y) := by
    rw [List.count_eq_countP, List.countP_map, List.count_eq_countP]
    apply List.countP_congr
    intro x _
    simpa using key x
  have mem : lift cap undo y ∈ all ↔ y ∈ all := by
    constructor
    · intro h
      have back := mapsWithin r size cap change h
      rwa [inverse cap undo change right] at back
    · exact mapsWithin r size cap undo
  change (all.map _).count y = all.count y
  rw [hits, (distinct (p+r) size).count, (distinct (p+r) size).count]
  simp only [show lift cap undo y ∈ tapes (p+r) size ↔ y ∈ tapes (p+r) size from mem]

variable {Q A : Type}

/-- One failure marker, or the full successful frame together with the
adaptive opening history. The test may observe any function of these. -/
def observation (cap : Nat) (plan : Frame n → Plan Q A)
    (answer : Frame n → Coins p n → Q → A) (xs : List Nat) :
    Option (Frame n × List (Q × A)) :=
  (extract p cap n xs).map fun (c, f) => (f, view (plan f) (answer f c))

/-- Join the adaptive opening theorem to the uniform transformed-word
sampler. A translation is needed for each frame. The observation includes
the exact stopping schedule and unused suffix on success. Failure has the
same marker in both experiments. Selection using these observations preserves
the equality when its mass is positive.

This does not construct a translation for commitments, full proof responses,
oracle state or unrelated failures. Uniformity is an assumption on the
fresh residual words given the fixed prefix of each experiment. -/
theorem openingLaw (r size cap : Nat) (plan : Frame n → Plan Q A)
    (left right : Frame n → Coins p n → Q → A)
    (maps : ∀ f, Translation (plan f) (left f) (right f)) :
    ((tapes (p+r) size).map (observation cap plan left)).Perm
      ((tapes (p+r) size).map (observation cap plan right)) := by
  obtain ⟨forward, inv⟩ := Classical.axiomOfChoice
    (fun f => couple (plan f) (left f) (right f) (maps f))
  obtain ⟨backward, laws⟩ := Classical.axiomOfChoice inv
  have perm := rearranges r size cap forward backward
    (fun f => (laws f).1) (fun f => (laws f).2.1)
  have same (t) : observation cap plan right (lift cap forward t) =
      observation cap plan left t := by
    cases h : extract p cap n t with
    | none => simp [observation, lift, h]
    | some pair =>
      obtain ⟨c, f⟩ := pair
      simp [observation, lift, h, (rebuild h).2, (laws f).2.2]
  simpa only [List.map_map, Function.comp_def, same] using
    perm.map (observation cap plan right)

/-- Exact event counts on the original tape enumeration. -/
theorem openingCount (r size cap : Nat) (plan : Frame n → Plan Q A)
    (left right : Frame n → Coins p n → Q → A)
    (maps : ∀ f, Translation (plan f) (left f) (right f))
    (test : Option (Frame n × List (Q × A)) → Bool) :
    count (p+r) size (fun xs => test (observation cap plan left xs)) =
      count (p+r) size (fun xs => test (observation cap plan right xs)) := by
  have h := List.Perm.countP_eq test (openingLaw r size cap plan left right maps)
  simpa only [List.countP_map, Function.comp_def, count] using h

/-- A fixed-budget attempt. The plan and the two response functions can
depend on the entire common state and the frame. Only the common state
and the observation feed the next attempt. In particular, retaining a
secret-dependent continuation outside this state violates the model. -/
structure Attempt (H Q A : Type) where
  p : Nat
  r : Nat
  positive : 0 < p+r
  size : Nat
  cap : Nat
  n : Nat
  plan : H → Frame n → Plan Q A
  left : H → Frame n → Coins p n → Q → A
  right : H → Frame n → Coins p n → Q → A
  maps : ∀ h f, Translation (plan h f) (left h f) (right h f)
  next : H → Option (Frame n × List (Q × A)) → H

variable {H : Type}

/-- A fresh tape is drawn at every step. Pad an early stop by making
the subsequent state transition constant in the observation. A word
conditioned on through the frame cannot also count as fresh entropy. -/
def step (useLeft : Bool) (a : Attempt H Q A) (h : H) : List H :=
  let answer := if useLeft then a.left h else a.right h
  ((tapes (a.p+a.r) a.size).map (observation a.cap (a.plan h) answer)).map (a.next h)

/-- Equal terminal ticket multisets, including any retained failure
markers. Each fixed-budget round contributes the same number of tickets
at every history. The same release rule therefore selects equal multisets.
Conditioning is meaningful only for positive selected mass. -/
theorem repeated (xs : List (Attempt H Q A)) (h : H) :
    (Repeated.run (step true) xs h).Perm (Repeated.run (step false) xs h) := by
  induction xs generalizing h with
  | nil => exact List.Perm.refl _
  | cons a xs ih =>
    have current : (step true a h).Perm (step false a h) :=
      (openingLaw a.r a.size a.cap (a.plan h) (a.left h) (a.right h) (a.maps h)).map (a.next h)
    rw [Repeated.run, Repeated.run]
    refine (current.flatMap_right _).trans ?_
    induction step false a h with
    | nil => exact List.Perm.refl _
    | cons s ss rest =>
      rw [List.flatMap_cons, List.flatMap_cons]
      exact (ih s).append rest

/-- The second draw starts immediately after the first acceptance.
Swapping complete coefficients preserves leading and intermediate
rejections and the trailing unused word. A partial failure is untouched. -/
example :
    let swap := fun (_ : Frame 2) (c : Coins 2 2) => (c.2.1, (c.1, ()))
    lift (p:=2) (n:=2) 2 swap [2, 1, 2, 0, 1] = [2, 0, 2, 1, 1] ∧
    lift (p:=2) (n:=2) 2 swap [1, 2, 0, 1] = [0, 2, 1, 1] ∧
    lift (p:=2) (n:=2) 2 swap [1, 2, 2, 0] = [1, 2, 2, 0] := by decide

end TapeCoupling
end Iroha.Privacy.NoteSampler
