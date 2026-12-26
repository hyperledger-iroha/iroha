import Fastpq.Security.InteractiveTapes
import Fastpq.Security.PrivacyCRT

/-! Appendix C.2 and C.4. Build the Frobenius map, its fixed field and its
fourth iterate from finite field enumerations. The round-three decoder rejects
exactly the fixed points. No assumption about the size of a particular orbit
is needed. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_prover/src/field.rs::const FP4_NON_RESIDUE_V1:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::fn check_ood(

namespace Fastpq.Security.Goldilocks
open Lean.Grind OpeningPrivacy GraphDegree QuerySampler
attribute [local instance] Semiring.natCast
noncomputable section
variable {B K : Type} [Field B] [Field K]

private def prod : List K → K
  | [] => 1
  | a::xs => a * prod xs

private theorem perm_prod {xs ys : List K} (h : xs.Perm ys) : prod xs = prod ys := by
  induction h with
  | nil => rfl
  | cons _ _ ih => rw [prod,prod,ih]
  | swap => simp only [prod]; grind only
  | trans _ _ ih jh => exact ih.trans jh

/-- Multiplication by a unit permutes all nonzero elements. -/
private theorem fieldPower (xs : List K) (nd : xs.Nodup) (full : ∀ x, x ∈ xs)
    (x : K) : x^xs.length = x := by
  classical
  let ys := xs.erase 0
  have mem (y : K) : y ∈ ys ↔ y ≠ 0 := by
    constructor
    · intro h e
      exact nd.not_mem_erase (e ▸ h)
    · exact fun h => (List.mem_erase_of_ne h).mpr (full y)
  have len : xs.length = ys.length+1 := by
    rw [show ys = xs.erase 0 from rfl,List.length_erase_of_mem (full 0)]
    have := List.length_pos_of_mem (full 0)
    omega
  rw [len, Semiring.pow_succ]
  by_cases h : x = 0
  · rw [h,Semiring.mul_zero]
  have cancel := Field.inv_mul_cancel h
  have perm : (ys.map (x * ·)).Perm ys := by
    have unique : ys.Nodup := nd.erase _
    have uq : (ys.map (x * ·)).Nodup := by
      apply List.Pairwise.map _ _ unique
      intro a b ne eq
      exact ne (by grind only)
    apply List.perm_iff_count.mpr
    intro y
    rw [uq.count,unique.count]
    have same : y ∈ ys.map (x * ·) ↔ y ∈ ys := by
      rw [List.mem_map,mem]
      constructor
      · rintro ⟨z,hz,rfl⟩ zero
        exact (Field.of_mul_eq_zero zero).elim h ((mem z).mp hz)
      · intro nz
        have eq : x*(x⁻¹*y) = y := by grind only
        exact ⟨_,(mem _).mpr (fun e => nz (by rw [← eq,e,Semiring.mul_zero])),eq⟩
    simp only [same]
  have scale (l : List K) : prod (l.map (x * ·)) = x^l.length * prod l := by
    induction l with
    | nil => simp [prod,Semiring.pow_zero,Semiring.mul_one]
    | cons a l ih =>
      simp only [List.map_cons,List.length_cons,prod,ih,Semiring.pow_succ]
      grind only
  have nonzero (l : List K) (ok : ∀ z ∈ l, z ≠ 0) : prod l ≠ 0 := by
    induction l with
    | nil => exact Ne.symm Field.zero_ne_one
    | cons a l ih =>
      rw [prod]
      exact fun e => (Field.of_mul_eq_zero e).elim (ok a (.head _))
        (ih fun z hz => ok z (.tail _ hz))
  have eq := (scale ys).symm.trans (perm_prod perm)
  have := Field.mul_inv_cancel (nonzero ys (fun z => (mem z).mp))
  grind only

private theorem shift (n : Nat) :
    Represented n (fun x : K => (x+1)^n - x^n) := by
  induction n with
  | zero =>
    simpa only [Semiring.pow_zero,AddCommGroup.sub_self] using (PolynomialBounds.zero (F := K))
  | succ n ih =>
    have h := PolynomialBounds.add (PolynomialBounds.add (rep_shift ih) ih)
      (rep_power (K := K) n)
    rw [show max (max (n+1) n) (n+1) = n+1 by omega] at h
    have eq : (fun x : K => (x+1)^(n+1) - x^(n+1)) =
        fun x => x*((x+1)^n - x^n) + ((x+1)^n - x^n) + x^n := by
      funext x
      simp only [Semiring.pow_succ]
      grind only
    rw [eq]
    exact h

private theorem power (m : Map B K) (s : FieldSizes B K) (x : B) :
    (m.apply x)^modulus = m.apply x := by
  rw [← mapPow,← s.baseCount,fieldPower s.base s.distinct s.allBase]

private theorem baseUnique (m : Map B K) (s : FieldSizes B K) : (s.base.map m.apply).Nodup :=
  List.Pairwise.map _ (fun _ _ ne eq => ne (m.injective eq)) s.distinct

/-- (X+1)^p-X^p has degree at most p-1 and agrees with 1 on all p base
points. Scaling the translation gives additivity at any two elements. -/
theorem additive (m : Map B K) (s : FieldSizes B K) (x y : K) :
    (x+y)^modulus = x^modulus + y^modulus := by
  have one : (fun a : K => (a+1)^modulus - a^modulus) = fun _ => 1 := by
    apply polynomial_unique (shift modulus)
      (PolynomialBounds.mono (PolynomialBounds.constant 1) (by decide)) _
      (baseUnique m s) (by simp only [List.length_map,s.baseCount,Nat.le_refl])
    intro z hz
    obtain ⟨a,_,rfl⟩ := List.mem_map.mp hz
    rw [power m s,← m.one,← m.add,power m s,m.add]
    grind only
  by_cases h : y = 0
  · have zero : (0:K)^modulus = 0 := by simpa only [m.zero] using power m s 0
    rw [h,zero,Semiring.add_zero,Semiring.add_zero]
  have atRatio := congrFun one (x*y⁻¹)
  have q := Field.inv_mul_cancel h
  have same : (x*y⁻¹+1)^modulus = (x*y⁻¹)^modulus + 1 := by grind only
  have z : (x*y⁻¹+1)*y = x+y := by grind only
  have step := congrArg (fun a : K => a^modulus) z
  dsimp only at step
  rw [CommSemiring.mul_pow,same] at step
  have ratio : (x*y⁻¹)^modulus * y^modulus = x^modulus := by
    rw [← CommSemiring.mul_pow,Semiring.mul_assoc,q,Semiring.mul_one]
  grind only

def sigma (m : Map B K) (s : FieldSizes B K) : Map K K where
  apply x := x^modulus
  zero := by simpa only [m.zero] using power m s 0
  one := Semiring.one_pow _
  add := additive m s
  mul := fun x y => CommSemiring.mul_pow x y _

/-- Any extra fixed point would give p distinct nonzero roots of
X^(p-1)-1. Its value at zero rules this out. -/
theorem fixed (m : Map B K) (s : FieldSizes B K) (x : K) :
    (sigma m s).apply x = x ↔ ∃ b, m.apply b = x := by
  classical
  constructor
  · intro hx
    change x^modulus = x at hx
    apply Classical.byContradiction
    intro absent
    let xs := s.base.map m.apply
    have nd := baseUnique m s
    have zero : (0:K) ∈ xs := List.mem_map.mpr ⟨0,s.allBase _,m.zero⟩
    have nx : x ∉ xs := fun h => absent (let ⟨a,_,eq⟩ := List.mem_map.mp h; ⟨a,eq⟩)
    have nodes : (x :: xs.erase 0).Nodup :=
      List.nodup_cons.mpr ⟨fun h => nx (List.mem_of_mem_erase h),nd.erase _⟩
    have len : modulus-1+1 ≤ (x :: xs.erase 0).length := by
      rw [List.length_cons,List.length_erase_of_mem zero]
      simp only [xs,List.length_map,s.baseCount,Nat.le_refl]
    have eq : (fun a : K => a^(modulus-1)) = fun _ => 1 := by
      apply polynomial_unique (rep_power _) (PolynomialBounds.mono
        (PolynomialBounds.constant 1) (by decide)) _ nodes len
      intro a ha
      have pair : a ≠ 0 ∧ a^modulus = a := by
        rcases List.mem_cons.mp ha with rfl|mem
        · exact ⟨fun e => nx (e ▸ zero),hx⟩
        obtain ⟨b,_,eb⟩ := List.mem_map.mp (List.mem_of_mem_erase mem)
        exact ⟨fun e => nd.not_mem_erase (e ▸ mem),eb ▸ power m s b⟩
      have step := Semiring.pow_succ a (modulus-1)
      rw [show modulus-1+1 = modulus by decide,pair.2] at step
      have := Field.mul_inv_cancel pair.1
      grind only
    have bad : (0:K)^(modulus-1) = 1 := congrFun eq 0
    rw [show modulus-1 = (modulus-2)+1 by decide,Semiring.pow_succ,Semiring.mul_zero] at bad
    exact Field.zero_ne_one bad
  · rintro ⟨b,rfl⟩
    exact power m s b

private theorem nested (x : K) (n k : Nat) : (x^n)^k = x^(n*k) := by
  induction k with
  | zero => simp [Semiring.pow_zero]
  | succ k ih => rw [Semiring.pow_succ,ih,Nat.mul_succ,Semiring.pow_add]

theorem period (m : Map B K) (s : FieldSizes B K) (nd : s.extension.Nodup) (x : K) :
    let f := (sigma m s).apply
    f (f (f (f x))) = x := by
  change (((x^modulus)^modulus)^modulus)^modulus = x
  rw [nested,nested,nested,show modulus*(modulus*(modulus*modulus)) = s.extension.length by
    rw [s.quartic,s.baseCount]; decide]
  exact fieldPower _ nd s.allExtension x

private theorem cover {X : Type} {xs ys : List X} (unique : xs.Nodup)
    (card : xs.length = ys.length) (full : ∀ x, x ∈ ys) (x : X) : x ∈ xs := by
  apply Classical.byContradiction
  intro missing
  have h := countInjection (List.nodup_cons.mpr ⟨missing,unique⟩) (ys := ys) id
    (fun _ _ _ _ eq => eq) (fun a _ => full a)
  rw [List.length_cons,card] at h
  exact Nat.not_succ_le_self _ h

variable [IsCharP B modulus] [IsCharP K modulus]

omit [Field K] [IsCharP K modulus] in
private theorem residue (s : FieldSizes B K) (b : B) : ∃ i, i < modulus ∧ (i:B) = b := by
  have nd : ((List.range modulus).map fun i : Nat => (i:B)).Nodup := by
    apply List.pairwise_map.mpr
    apply List.Pairwise.imp_of_mem _ List.nodup_range
    intro i j hi hj ne eq
    exact ne ((IsCharP.natCast_eq_iff_of_lt modulus (List.mem_range.mp hi)
      (List.mem_range.mp hj)).mp eq)
  obtain ⟨i,h,e⟩ := List.mem_map.mp
    (cover nd (by rw [List.length_map,List.length_range,s.baseCount]) s.allBase b)
  exact ⟨_,List.mem_range.mp h,e⟩

omit [IsCharP B modulus] [IsCharP K modulus] in
private theorem cast (m : Map B K) (n : Nat) : m.apply (n:B) = (n:K) := by
  induction n with
  | zero => simp only [Semiring.natCast_zero,m.zero]
  | succ n ih => rw [Semiring.natCast_succ,Semiring.natCast_succ,m.add,m.one,ih]

/-- The four canonical words with the upper three zero encode every
base-field value. Injectivity rules out any second, non-base encoding. -/
theorem outside (m : Map B K) (s : FieldSizes B K) {g z : K} (root : g^4 = 7)
    (mem : z ∈ Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g))) :
    ¬ ∃ b, m.apply b = z := by
  obtain ⟨xs,hx,ok⟩ := List.mem_filterMap.mp mem
  intro inside
  obtain ⟨b,hb⟩ := inside
  obtain ⟨i,hi,rfl⟩ := residue s b
  rw [cast] at hb
  have he : Tapes.fp4 g [i,0,0,0] = z := by
    simp only [Tapes.fp4,FieldExtension.evaluate,Semiring.natCast_zero,
      Semiring.zero_mul,Semiring.add_zero,hb]
  have word : [i,0,0,0] ∈ Sampling.tapes (List.range Game.p) 4 := by
    have iz : i < Game.p := hi
    have pos : 0 < Game.p := by decide
    simp [Sampling.tapes,iz,pos]
  unfold Tapes.nonbase at ok
  split at ok
  · cases ok
  next nonzero =>
    have eq := Tapes.fp4_encoding g root xs hx _ word ((Option.some.inj ok).trans he.symm)
    subst xs
    exact nonzero rfl

/-- The round-three decoder covers exactly K minus the fixed field, each
value occurring once in the canonical list before raw-tape multiplicity. -/
theorem ood (m : Map B K) (s : FieldSizes B K) {g : K} (root : g^4 = 7) (z : K) :
    z ∈ Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g)) ↔ (sigma m s).apply z ≠ z := by
  rw [Ne,fixed]
  refine ⟨outside m s root,fun h => ?_⟩
  let zs := Tapes.outcomes 4 (Tapes.nonbase (Tapes.fp4 g))
  have nd : (zs ++ s.base.map m.apply).Nodup := by
    refine List.nodup_append.mpr ⟨Tapes.ood_distinct (Tapes.fp4_encoding g root),
      baseUnique m s,?_⟩
    intro x hx y hy eq
    obtain ⟨b,_,rfl⟩ := List.mem_map.mp hy
    exact outside m s root hx ⟨b,eq.symm⟩
  have card : (zs ++ s.base.map m.apply).length = s.extension.length := by
    unfold zs
    rw [List.length_append,List.length_map,Tapes.ood_size,s.quartic,s.baseCount]
    decide
  rcases List.mem_append.mp (cover nd card s.allExtension z) with mem|mem
  · exact mem
  obtain ⟨b,_,eq⟩ := List.mem_map.mp mem
  exact False.elim (h ⟨b,eq⟩)

private theorem read_member {A : Type} (m : Nat) (raw : List Nat) (post : List Nat → Option A)
    {a : A} (ok : Tapes.read Game.p m raw post = some a) :
    ∃ xs ∈ Sampling.tapes (List.range Game.p) m, post xs = some a := by
  induction raw generalizing m post with
  | nil =>
    cases m with
    | zero => exact ⟨[],.head _,ok⟩
    | succ _ => cases ok
  | cons x raw ih =>
    cases m with
    | zero => exact ⟨[],.head _,ok⟩
    | succ m =>
      rw [Tapes.read] at ok
      split at ok
      next small =>
        obtain ⟨xs,mem,eq⟩ := ih m (fun l => post (x::l)) ok
        exact ⟨x::xs, List.mem_flatMap.mpr ⟨x,List.mem_range.mpr small,
          List.mem_map.mpr ⟨xs,mem,rfl⟩⟩,eq⟩
      next => exact ih _ post ok

/-- In particular the raw tape may contain skipped words and an unused
suffix. Only the first four canonical limbs reach the non-base test. -/
theorem decoded_ood (m : Map B K) (s : FieldSizes B K) {g z : K} (root : g^4 = 7)
    {raw : List Nat} (ok : (Tapes.ood (Tapes.fp4 g)).decode raw = some z) :
    ¬ ∃ b, m.apply b = z :=
  outside m s root (List.mem_filterMap.mpr
    (read_member 4 raw (Tapes.nonbase (Tapes.fp4 g)) ok))

end
end Fastpq.Security.Goldilocks
