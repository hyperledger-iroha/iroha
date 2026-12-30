import Direct

/-!
The original two tests use unequal points u and v of E. View the
coefficients and both points in a field K containing E. The extra check
uses τ = u + s(v−u) with s outside E. The same fixed residual is evaluated
at all three points. If *either* original test fails, at most 2n distinct
choices of s can satisfy the extra check.

The arithmetic specializes to a quartic K and a quadratic E over the
Goldilocks field. The count is conditional on a fixed polynomial and
distinct draws. It does not supply an opening, establish the security of
a Fiat–Shamir transcript, or replace the original two tests.
-/
namespace Gap.Quartic
open Lean.Grind
variable {K : Type} [Field K]

def tau (u v s : K) := u + s * (v - u)

theorem endpoints (u v : K) : tau u v 0 = u ∧ tau u v 1 = v := by
  unfold tau
  constructor <;> grind

theorem injective {u v : K} (huv : u ≠ v) : Function.Injective (tau u v) := by
  intro s t heq
  have hz : v-u ≠ 0 := by grind
  have hi := Field.mul_inv_cancel hz
  unfold tau at heq
  grind

/-- The only operations needed on the embedded quadratic field. -/
structure Inside (K : Type) [Field K] where
  mem : K → Prop
  sub : ∀ {a b}, mem a → mem b → mem (a - b)
  mul : ∀ {a b}, mem a → mem b → mem (a * b)
  inv : ∀ {a}, mem a → a ≠ 0 → mem a⁻¹

/-- The change of variable permutes the complement of the subfield. -/
theorem outside (E : Inside K) {u v : K} (hu : E.mem u) (hv : E.mem v)
    (huv : u ≠ v) (s : K) : ¬ E.mem (tau u v s) ↔ ¬ E.mem s := by
  have hz : v-u ≠ 0 := by grind
  have hi := Field.mul_inv_cancel hz
  have diff := E.sub hv hu
  constructor
  · intro fail hs
    have hun : E.mem (u - ((u-u) - s*(v-u))) := E.sub hu (E.sub (E.sub hu hu) (E.mul hs diff))
    have heq : u - ((u-u) - s*(v-u)) = tau u v s := by unfold tau; grind
    exact fail (heq ▸ hun)
  · intro fail ht
    have hsn := E.mul (E.sub ht hu) (E.inv diff hz)
    have heq : (tau u v s-u)*(v-u)⁻¹ = s := by unfold tau; grind
    exact fail (heq ▸ hsn)

theorem unique_parameter {u v z : K} (huv : u ≠ v) :
    ∃ s, tau u v s = z ∧ ∀ t, tau u v t = z → t = s := by
  have hz : v-u ≠ 0 := by grind
  have hi := Field.mul_inv_cancel hz
  have heq : tau u v ((z-u)*(v-u)⁻¹) = z := by unfold tau; grind
  exact ⟨_, heq, fun _ ht => injective huv (ht.trans heq.symm)⟩

/-- A polynomial below d with d distinct roots vanishes at any chosen
    point, even when the monomial list contains repeated indices. -/
theorem vanish_at {d : Nat} {P : Polynomial K} {xs : List K} (bd : below P d)
    (enough : d ≤ xs.length) (nd : xs.Nodup)
    (roots : ∀ t ∈ xs, ev P t = 0) (z : K) : ev P z = 0 := by
  induction d generalizing P xs with
  | zero =>
    cases P with
    | nil => rfl
    | cons a as => exact False.elim (Nat.not_lt_zero _ (bd a (by simp)))
  | succ d ih =>
    cases xs with
    | nil => simp at enough
    | cons x xs =>
      obtain ⟨fresh,tail⟩ := List.nodup_cons.mp nd
      have here := roots x (by simp)
      have shrunk : ∀ t ∈ xs, ev (divided P x) t = 0 := by
        intro t ht
        have ne : t ≠ x := fun eq => fresh (eq ▸ ht)
        apply cancel_product (show t-x ≠ 0 by grind)
        rw [← divided_ev, here, roots t (List.mem_cons_of_mem _ ht)]
        grind
      have h := ih (below_divided x bd) (by simpa using enough) tail shrunk
      have h' := divided_ev P x z
      rw [here,h] at h'
      grind

/-- No distributional or independence hypothesis is needed for this
    finite-list count. The same polynomial must be used at every point. -/
theorem failed_endpoint {P : Polynomial K} {d : Nat} {u v : K}
    (bd : below P (d+1)) (huv : u ≠ v) (failed : ev P u ≠ 0 ∨ ev P v ≠ 0)
    (xs : List K) (nd : xs.Nodup)
    (ok : ∀ s ∈ xs, ev P (tau u v s) = 0) : xs.length ≤ d := by
  have unique : (xs.map (tau u v)).Nodup :=
    List.pairwise_map.mpr (List.Pairwise.imp (fun hne eq => hne (injective huv eq)) nd)
  have good : ∀ t ∈ xs.map (tau u v), ev P t = 0 := by
    intro t ht
    obtain ⟨s,hs,rfl⟩ := List.mem_map.mp ht
    exact ok s hs
  apply Nat.le_of_not_lt
  intro many
  have vanish := vanish_at bd (by simpa using many) unique good
  exact failed.elim (fun h => h (vanish u)) (fun h => h (vanish v))

/-- Apply the endpoint count to the direct masked split. -/
theorem direct_count (l x r w : Nat → K) (n : Nat) (a b : Polynomial K) (y u v : K)
    (hn : 4 ≤ n) (ha : below a n) (hb : below b n) (huv : u ≠ v)
    (failed : ¬ Direct.passes l x r w n a b y u ∨ ¬ Direct.passes l x r w n a b y v)
    (xs : List K) (nd : xs.Nodup)
    (ok : ∀ s ∈ xs, Direct.passes l x r w n a b y (tau u v s)) :
    xs.length ≤ 2*n := by
  apply failed_endpoint (Direct.degree l x r w n a b y hn ha hb) huv _ xs nd
  · exact fun s hs => (Direct.test _ _ _ _ _ _ _ _ _).mp (ok s hs)
  · rw [Direct.test,Direct.test] at failed
    exact failed

/-- A wrong claimed pivot is bounded even if both original checks pass.
    The additional point must come from a fresh choice of s. -/
theorem wrong20 (l x r point : Nat → K) (a b : Polynomial K) (y u v : K)
    (ha : below a (2^20)) (hb : below b (2^20)) (huv : u ≠ v) (wrong : y ≠ mle point 20 x)
    (xs : List K) (nd : xs.Nodup)
    (ok : ∀ s ∈ xs, Direct.passes l x r (chi point 20) (2^20) a b y (tau u v s)) :
    xs.length ≤ 2097152 := by
  obtain ⟨bd,ne⟩ := Direct.wrong20 l x r point a b y ha hb wrong
  have unique : (xs.map (tau u v)).Nodup :=
    List.pairwise_map.mpr (List.Pairwise.imp (fun hne eq => hne (injective huv eq)) nd)
  have h := roots_bound bd ne unique (by
    intro t ht
    obtain ⟨s,hs,rfl⟩ := List.mem_map.mp ht
    exact (Direct.test _ _ _ _ _ _ _ _ _).mp (ok s hs))
  rw [List.length_map] at h
  exact h

def prime : Nat := 18446744069414584321

/-- The comparison includes the option of excluding up to n−1 further
    choices for roots of the reversed weight polynomial. -/
theorem budget (success total : Nat) (hs : success ≤ 2097152)
    (ht : prime^4 - prime^2 - (2^20-1) ≤ total) :
    success * 2^234 < total := by
  have h : 2097152 * 2^234 < prime^4 - prime^2 - (2^20-1) := by decide
  exact Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ hs) (Nat.lt_of_lt_of_le h ht)

end Gap.Quartic

#print axioms Gap.Quartic.endpoints
#print axioms Gap.Quartic.injective
#print axioms Gap.Quartic.outside
#print axioms Gap.Quartic.unique_parameter
#print axioms Gap.Quartic.vanish_at
#print axioms Gap.Quartic.failed_endpoint
#print axioms Gap.Quartic.direct_count
#print axioms Gap.Quartic.wrong20
#print axioms Gap.Quartic.budget
