import Fastpq.Security.InteractiveSoundness
import Fastpq.OpeningPrivacy
import Fastpq.FieldBasis

/-! Finite rejection sampling for q77 scalar, OOD and vector challenges.
Each canonical limb list has exactly the same number of raw preimages. The
postprocessor may exclude outcomes (in particular, all base-field points).
The complete tape remains available to each adaptive continuation. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const CONSTRAINTS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const MAX_RAW_TAPE_BYTES:
-- Rust: crates/fastpq_prover/src/field.rs::const FP4_NON_RESIDUE_V1:

namespace Fastpq.Security
namespace Tapes
open Sampling
noncomputable section
open scoped Classical
variable {A B : Type}

/-- Consume accepted words until the requested quota is met. A noncanonical
u64 consumes tape space but does not consume quota. -/
def read (p : Nat) : Nat → List Nat → (List Nat → Option A) → Option A
  | 0, _, g => g []
  | _+1, [], _ => none
  | m+1, x::xs, g =>
    if x < p then read p m xs (fun tail => g (x::tail))
    else read p (m+1) xs g

/-- Number of raw n-word preimages of one specified m-word result. -/
def copies (p r : Nat) : Nat → Nat → Nat
  | n, 0 => (p+r)^n
  | 0, _+1 => 0
  | n+1, m+1 => copies p r n m + r * copies p r n (m+1)

theorem tally_append (xs ys : List A) (v : A → Nat) :
    tally (xs++ys) v = tally xs v + tally ys v := by
  induction xs <;> simp [*, Nat.add_assoc]

theorem tally_flatMap (xs : List A) (f : A → List B) (g : B → Nat) :
    tally (xs.flatMap f) g = tally xs (fun x => tally (f x) g) := by
  induction xs <;> simp [*, tally_append]

theorem tally_tapes (xs : List Nat) (n : Nat) (g : List Nat → Nat) :
    tally (tapes xs (n+1)) g =
      tally xs (fun a => tally (tapes xs n) (fun l => g (a::l))) := by
  rw [tapes, tally_flatMap]
  simp only [tally_map]

theorem tapes_length (xs : List Nat) (n : Nat) : (tapes xs n).length = xs.length^n := by
  induction n with
  | zero => simp [tapes]
  | succ n ih =>
    have h := tally_tapes xs n (fun _ => 1)
    simpa only [tally_const, Nat.mul_one, Nat.one_mul, ih, Nat.pow_succ, Nat.mul_comm] using h

def score (event : A → Prop) (x : Option A) := flag (∃ a, x = some a ∧ event a)

theorem multiplicity (p r n m : Nat) (g : List Nat → Option A) (event : A → Prop) :
    tally (tapes (List.range (p+r)) n) (fun t => score event (read p m t g)) =
      copies p r n m * tally (tapes (List.range p) m) (fun l => score event (g l)) := by
  induction n generalizing m g with
  | zero =>
    cases m with
    | zero => simp [read, copies, tapes]
    | succ m => simp [read, copies, tapes, score, flag]
  | succ n ih =>
    cases m with
    | zero =>
      simp only [read, copies, tally_const, tapes_length, List.length_range]
      rw [show tapes (List.range p) 0 = [[]] from rfl]
      simp
    | succ m =>
      rw [tally_tapes, copies, tally_tapes (List.range p)]
      let tail := tapes (List.range (p+r)) n
      let term := fun x => tally tail (fun t => score event (read p (m+1) (x::t) g))
      have good : tally (List.range p) term =
          copies p r n m * tally (List.range p) (fun a =>
            tally (tapes (List.range p) m) (fun l => score event (g (a::l)))) := by
        rw [← tally_scale]
        apply tally_congr
        intro a ha
        simp only [term,tail,read,List.mem_range.mp ha,↓reduceIte]
        exact ih m (fun l => g (a::l))
      have bad : tally ((List.range r).map (p+·)) term =
          r * (copies p r n (m+1) * tally (tapes (List.range p) (m+1))
            (fun l => score event (g l))) := by
        rw [tally_map]
        have h : (fun j => term (p+j)) = fun _ : Nat =>
            copies p r n (m+1) * tally (tapes (List.range p) (m+1))
              (fun l => score event (g l)) := by
          funext j
          simp only [term,tail,read,show ¬ p+j < p by omega,↓reduceIte]
          exact ih (m+1) g
        rw [h, tally_const, List.length_range]
      rw [tally_tapes] at bad
      have split : tally (List.range (p+r)) term = _ :=
        (congrArg (fun xs => tally xs term) (List.range_add (n := p) (m := r))).trans
          (tally_append _ _ term)
      rw [good,bad] at split
      rw [Nat.add_mul, Nat.mul_assoc r]
      exact split

theorem count_score (xs : List B) (g : B → Option A) (event : A → Prop) :
    (xs.countP fun x => decide (∃ a, g x = some a ∧ event a)) =
      tally xs (fun x => score event (g x)) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [List.countP_cons, ih, tally_cons, Nat.add_comm]
    simp [score, flag]

theorem post_score (xs : List B) (g : B → Option A) (event : A → Prop) :
    tally xs (fun x => score event (g x)) =
      tally (xs.filterMap g) (fun a => flag (event a)) := by
  induction xs with
  | nil => rfl
  | cons x xs ih =>
    rw [tally_cons, ih]
    cases h : g x <;> simp [h, score, flag]

theorem preimages (p r n m : Nat) (g : List Nat → Option A) (event : A → Prop) :
    ((tapes (List.range (p+r)) n).countP fun t =>
      decide (∃ a, read p m t g = some a ∧ event a)) =
      copies p r n m * tally ((tapes (List.range p) m).filterMap g)
        (fun a => flag (event a)) := by
  rw [count_score _ (fun t => read p m t g), multiplicity, post_score]

/-- The exact successful preimage count implies the subuniform `Draw` law
even when there is an abort predicate on the decoded limb sequence. -/
theorem balanced (p r n m : Nat) (g : List Nat → Option A) (event : A → Prop) :
    let raw := tapes (List.range (p+r)) n
    let outcomes := (tapes (List.range p) m).filterMap g
    (raw.countP fun t => decide (∃ a, read p m t g = some a ∧ event a)) * outcomes.length ≤
      raw.length * tally outcomes (fun a => flag (event a)) := by
  have success := preimages p r n m g (fun _ => True)
  simp only [show flag True = 1 by simp [flag], tally_const, Nat.mul_one] at success
  have le := Nat.le_trans (Nat.le_of_eq success.symm) List.countP_le_length
  dsimp only
  rw [preimages, Nat.mul_assoc, Nat.mul_comm (tally _ _), ← Nat.mul_assoc]
  exact Nat.mul_le_mul_right _ le

def outcomes (m : Nat) (g : List Nat → Option A) :=
  (tapes (List.range Game.p) m).filterMap g

def rawDraw (m : Nat) (g : List Nat → Option A) : Draw (outcomes m g) where
  tapes := rawTapes (m+6)
  positive := by
    unfold rawTapes
    rw [tapes_length,List.length_range]
    exact Nat.pow_pos (by decide)
  decode t := read Game.p m t g
  balanced event := by
    have h := balanced Game.p 4294967295 (m+6) m g event
    rw [show Game.p + 4294967295 = 2^64 by decide] at h
    exact h

def canonical (m : Nat) (encode : List Nat → A) :=
  outcomes m (fun l => some (encode l))

theorem canonical_size (m : Nat) (encode : List Nat → A) :
    (canonical m encode).length = Game.p^m := by
  unfold canonical outcomes
  rw [List.filterMap_eq_map',List.length_map,tapes_length,List.length_range]

/-- A 3698-word raw tape produces 923 independently represented field
elements, in coefficient order. Six noncanonical words can be skipped. -/
def alpha (encode : List Nat → A) : Draw (canonical 3692 encode) :=
  rawDraw 3692 (fun l => some (encode l))

/-- The batching and folding draws each use ten raw words. -/
def scalar (encode : List Nat → A) : Draw (canonical 4 encode) :=
  rawDraw 4 (fun l => some (encode l))

theorem scalar_size (encode : List Nat → A) :
    (canonical 4 encode).length = Game.k := canonical_size _ _

theorem vector_size (n : Nat) (encode : List Nat → A) :
    (canonical (4+4*n) encode).length = Game.k * Game.k^n := by
  rw [canonical_size, Nat.pow_add, Nat.pow_mul]
  rfl

theorem alpha_size (encode : List Nat → A) :
    (canonical 3692 encode).length = Game.k * Game.k^922 := vector_size 922 encode

/-- For four canonical limbs exactly the triples 0,0,0 in positions
one through three denote the excluded prime subfield. -/
def nonbase (encode : List Nat → A) (l : List Nat) : Option A :=
  if l.tail.all (· == 0) then none else some (encode l)

def ood (encode : List Nat → A) : Draw (outcomes 4 (nonbase encode)) :=
  rawDraw 4 (nonbase encode)

private theorem one_zero (p : Nat) (pos : 0 < p) :
    tally (List.range p) (fun a => if a == 0 then 1 else 0) = 1 := by
  cases p with
  | zero => contradiction
  | succ n =>
    rw [Nat.add_comm n 1, List.range_add, tally_append, tally_map]
    have no : (fun x : Nat => if 1+x == 0 then 1 else 0) = fun _ => 0 := by
      funext x
      simp [Nat.add_comm]
    rw [no,tally_const,Nat.mul_zero,Nat.add_zero]
    rfl

private theorem zero_tail (p n : Nat) (pos : 0 < p) :
    tally (tapes (List.range p) n) (fun a => if a.all (· == 0) then 1 else 0) = 1 := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [tally_tapes]
    apply Eq.trans _ (one_zero p pos)
    apply tally_congr
    intro a _
    by_cases h : a == 0
    · simpa only [List.all_cons,h,Bool.true_and,↓reduceIte] using ih
    · simp [h, tally_const]

private theorem base_count (p : Nat) (pos : 0 < p) :
    (tapes (List.range p) 4).countP (fun l => l.tail.all (· == 0)) = p := by
  have via_tally (xs : List (List Nat)) : xs.countP (fun l => l.tail.all (· == 0)) =
      tally xs (fun l => if l.tail.all (· == 0) then 1 else 0) := by
    induction xs <;> simp [List.countP_cons, *, Nat.add_comm]
  rw [via_tally, tally_tapes (List.range p) 3]
  apply Eq.trans _ (show tally (List.range p) (fun _ => 1) = p by simp [tally_const])
  apply tally_congr
  intro a _
  exact zero_tail p 3 pos

theorem ood_size (encode : List Nat → A) :
    (outcomes 4 (nonbase encode)).length = Game.k - Game.p := by
  let ts := tapes (List.range Game.p) 4
  have good : (fun l => (nonbase encode l).isSome) =
      fun l : List Nat => !(l.tail.all (· == 0)) := by
    funext l
    unfold nonbase
    cases h : l.tail.all (· == 0) <;> rfl
  have total := List.length_eq_countP_add_countP (l := ts) (fun l => l.tail.all (· == 0))
  have size : ts.length = Game.k := by
    unfold ts
    rw [tapes_length,List.length_range]
    rfl
  have base : ts.countP (fun l => l.tail.all (· == 0)) = Game.p :=
    base_count Game.p (by decide)
  rw [size,base] at total
  unfold outcomes
  rw [List.length_filterMap_eq_countP, good]
  change ts.countP (fun l => !(l.tail.all (· == 0))) = Game.k - Game.p
  have flip (x : Bool) : decide (¬ x = true) = !x := by cases x <;> rfl
  simp only [flip] at total
  omega

theorem tapes_distinct {xs : List Nat} (nd : xs.Nodup) (n : Nat) :
    (tapes xs n).Nodup := by
  induction n with
  | zero => simp [tapes]
  | succ n ih =>
    rw [tapes]
    apply List.pairwise_flatMap.mpr
    constructor
    · intro a _
      apply List.pairwise_map.mpr
      exact List.Pairwise.imp (fun h e => h (List.cons.inj e).2) ih
    · apply List.Pairwise.imp _ nd
      intro x y neq a ha b hb eq
      obtain ⟨_,_,rfl⟩ := List.mem_map.mp ha
      obtain ⟨_,_,rfl⟩ := List.mem_map.mp hb
      exact neq (List.cons.inj eq).1

private theorem post_distinct {xs : List A} (nd : xs.Nodup) (g : A → Option B)
    (inj : ∀ x ∈ xs, ∀ y ∈ xs, ∀ v, g x = some v → g y = some v → x = y) :
    (xs.filterMap g).Nodup := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨fresh, rest⟩ := List.nodup_cons.mp nd
    have tail := ih rest (fun a ha b hb => inj a (.tail _ ha) b (.tail _ hb))
    cases e : g x with
    | none => rw [List.filterMap_cons_none e]; exact tail
    | some v =>
      rw [List.filterMap_cons_some e, List.nodup_cons]
      refine ⟨?_,tail⟩
      intro hit
      obtain ⟨y,hy,ey⟩ := List.mem_filterMap.mp hit
      exact fresh ((inj x (.head _) y (.tail _ hy) v e ey).symm ▸ hy)

/-- Injectivity is needed only on actual four-limb canonical encodings. -/
def CanonicalEncoding (encode : List Nat → A) : Prop :=
  ∀ x ∈ tapes (List.range Game.p) 4, ∀ y ∈ tapes (List.range Game.p) 4,
    encode x = encode y → x = y

theorem scalar_distinct {encode : List Nat → A} (inj : CanonicalEncoding encode) :
    (canonical 4 encode).Nodup := by
  apply post_distinct (tapes_distinct List.nodup_range 4)
  intro x hx y hy v ex ey
  exact inj x hx y hy (Option.some.inj (ex.trans ey.symm))

theorem ood_distinct {encode : List Nat → A} (inj : CanonicalEncoding encode) :
    (outcomes 4 (nonbase encode)).Nodup := by
  apply post_distinct (tapes_distinct List.nodup_range 4)
  intro x hx y hy v ex ey
  apply inj x hx y hy
  unfold nonbase at ex ey
  split at ex
  · cases ex
  split at ey
  · cases ey
  exact Option.some.inj (ex.trans ey.symm)

variable {K : Type} [Lean.Grind.Field K]

theorem challenge_space {encode : List Nat → K} (inj : CanonicalEncoding encode)
    (wca : WeightedAgreement (canonical 4 encode)) {D : List K}
    (size : D.length = 8388608) (nd : D.Nodup) (nz : ∀ x ∈ D, x ≠ 0) :
    ChallengeSpace (canonical 4 encode) (outcomes 4 (nonbase encode)) D :=
  ⟨wca,scalar_size _,scalar_distinct inj,ood_size _,ood_distinct inj,size,nd,nz⟩

/-- The chosen-field descriptions of the Rust raw tapes provide all drawn
field indices needed for the ten-round bound. The acceptance tree retains its
raw tapes and can therefore branch differently on two encodings of one outcome. -/
theorem q77_tapes {encode : List Nat → K} (inj : CanonicalEncoding encode)
    (wca : WeightedAgreement (canonical 4 encode)) {D : List K}
    (size : D.length = 8388608) (nd : D.Nodup) (nz : ∀ x ∈ D, x ≠ 0)
    {dummy : List (List Nat)} (positive : 0 < dummy.length) {next : List Nat → History}
    (tree : ∀ raw ∈ dummy, AlphaTree (canonical 4 encode)
      (outcomes 4 (nonbase encode)) D (next raw)) :
    Game.prob (.read dummy positive next) < 1/2^198 :=
  q77_interactive (challenge_space inj wca size nd nz) positive tree

/-- Candidate rows descend to the fixed field. In the q77 application the
endomorphism is the p-power Frobenius. Fixedness of domain and retained word
values holds because the row leaves contain canonical base-field values. -/
theorem candidate_fixed (sigma : OpeningPrivacy.Map K K) {D : List K}
    (size : D.length = 8388608) (nd : D.Nodup) (domain : ∀ x ∈ D, sigma.apply x = x)
    {word row : Row K} (base : ∀ x ∈ D, ∀ i, sigma.apply (word x i) = word x i)
    (candidate : Candidate D word row) (i : Fin 301) :
    ∃ p : List K, p.length ≤ 131072 ∧ p.map sigma.apply = p ∧
      ∀ x, Sumeragi.Availability.Interpolation.evaluate p x = row x i := by
  obtain ⟨p,width,eval⟩ := candidate.1 i
  let xs := agreeing D (fun x => row x = word x)
  have count := candidate.2
  rw [← agreeing_count, size] at count
  change 8388608 ≤ 6*xs.length at count
  refine ⟨p,width,?_,eval⟩
  apply OpeningPrivacy.sameCoefficients _ _ xs (nd.sublist List.filter_sublist)
    (by rw [List.length_map]) (by rw [List.length_map]; omega)
  intro x hx
  obtain ⟨mem,matching⟩ := on_agreeing.mp hx
  have ev := OpeningPrivacy.mapEval sigma p x
  rw [domain x mem] at ev
  change ∀ y, Sumeragi.Availability.Interpolation.evaluate p y = row y i at eval
  rw [ev,eval,matching,base x mem i]

open Lean.Grind Fastpq.FieldExtension Fastpq.FieldInverse
open Fastpq.QuerySampler (modulus)
attribute [local instance] Semiring.natCast

private theorem limbs {xs : List Nat} {n p : Nat} (h : xs ∈ tapes (List.range p) n) :
    xs.length = n ∧ ∀ a ∈ xs, a < p := by
  induction n generalizing xs with
  | zero => simp [tapes] at h; simp [h]
  | succ n ih =>
    rw [tapes] at h
    obtain ⟨x,hx,inside⟩ := List.mem_flatMap.mp h
    obtain ⟨ys,hy,rfl⟩ := List.mem_map.mp inside
    obtain ⟨len,canon⟩ := ih hy
    refine ⟨by simp [len],?_⟩
    intro y mem
    rcases List.mem_cons.mp mem with rfl|rest
    · exact List.mem_range.mp hx
    · exact canon y rest

def fp4 (z : K) : List Nat → K
  | [a,b,c,d] => evaluate ⟨a,b,c,d⟩ z
  | _ => 0

private theorem four {xs : List Nat} (h : xs ∈ tapes (List.range Game.p) 4) :
    ∃ a b c d, xs = [a,b,c,d] ∧ Canonical ⟨a,b,c,d⟩ := by
  obtain ⟨len,bounds⟩ := limbs h
  clear h
  match xs, len with
  | [a,b,c,d], _ =>
    exact ⟨a,b,c,d,rfl,bounds a (by simp),bounds b (by simp),
      bounds c (by simp),bounds d (by simp)⟩

variable [IsCharP K modulus]

private def diff (x y : Nat) := (x + modulus - y) % modulus

private theorem cast_diff (x y : Nat) (hy : y < modulus) :
    (diff x y : K) = (x:K) - (y:K) := by
  have h := congrArg (fun i : Nat => (i:K)) (Nat.sub_add_cancel (show y ≤ x+modulus by omega))
  have z : ((modulus:Nat):K) = 0 := (IsCharP.natCast_eq_zero_iff modulus modulus).2 (by simp)
  simp only [Semiring.natCast_add,z,Semiring.add_zero] at h
  simp only [diff, IsCharP.natCast_emod]
  grind only

private theorem diff_zero {x y : Nat} (hx : x < modulus) (hy : y < modulus)
    (eq : diff x y = 0) : x = y := by
  unfold diff at eq
  by_cases le : y ≤ x
  · rw [Nat.mod_eq_sub_mod (show modulus ≤ x+modulus-y by omega),
      Nat.mod_eq_of_lt (by omega : x+modulus-y-modulus < modulus)] at eq
    omega
  · rw [Nat.mod_eq_of_lt (by omega : x+modulus-y < modulus)] at eq
    omega

/-- The actual quartic basis yields distinct decoded challenges for distinct
canonical limb lists, using the repository's X⁴−7 independence theorem. -/
theorem fp4_encoding (z : K) (root : z^4 = 7) : CanonicalEncoding (fp4 z) := by
  intro xs hx ys hy same
  obtain ⟨a,b,c,d,rfl,ha,hb,hc,hd⟩ := four hx
  obtain ⟨e,f,g,h,rfl,he,hf,hg,hh⟩ := four hy
  let delta : Limbs := ⟨diff a e,diff b f,diff c g,diff d h⟩
  have bounded (x y : Nat) : diff x y < modulus := Nat.mod_lt _ (by decide)
  have canon : Canonical delta := ⟨bounded _ _,bounded _ _,bounded _ _,bounded _ _⟩
  have van : evaluate delta z = 0 := by
    simp only [fp4,evaluate] at same
    simp only [delta,evaluate,cast_diff _ _ he,cast_diff _ _ hf,cast_diff _ _ hg,cast_diff _ _ hh]
    grind only
  have zero := FieldBasis.basisAt z root delta canon van
  have ae : a = e := diff_zero ha he (congrArg Coefficients.c0 zero)
  have bf : b = f := diff_zero hb hf (congrArg Coefficients.c1 zero)
  have cg : c = g := diff_zero hc hg (congrArg Coefficients.c2 zero)
  have dh : d = h := diff_zero hd hh (congrArg Coefficients.c3 zero)
  rw [ae,bf,cg,dh]

end
end Tapes
end Fastpq.Security
