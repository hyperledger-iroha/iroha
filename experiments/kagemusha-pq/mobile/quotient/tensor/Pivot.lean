import Roots
import Weights

/-!
A four-block reduction. The shifted public multiplier has degree at most
W−4. Neither the high source block nor the high response can affect the
coefficient at W.
-/
namespace Gap.Tensor
open Lean.Grind
variable {E : Type} [Field E]

def width (n : Nat) := 2*n
def delta (n : Nat) := width n - (n+3)

def multiplier (w : Nat → E) (n : Nat) := shift (delta n) (weights w n)

def errorPoly (p x q w : Nat → E) (n : Nat) (c a b : Polynomial E) (y : E) :=
  let W := width n
  shift (delta n) (product (padded p x q n) (weights w n)) ++
    shift (W+1) (product c (multiplier w n)) ++
    neg a ++ neg (shift (W+1) b) ++ [(W,-y)]

def check (p x q w : Nat → E) (n : Nat) (c a b : Polynomial E) (y t : E) :=
  let W := width n
  ev (multiplier w n) t * (ev (padded p x q n) t + t^(W+1)*ev c t) -
    ev a t - t^(W+1)*ev b t = t^W*y

theorem error_eval (p x q w : Nat → E) (n : Nat) (c a b : Polynomial E) (y t : E) :
    ev (errorPoly p x q w n c a b y) t =
      ev (multiplier w n) t * (ev (padded p x q n) t + t^(width n+1)*ev c t) -
      ev a t - t^(width n+1)*ev b t - t^(width n)*y := by
  simp only [errorPoly,multiplier,ev_append,ev_shift,ev_neg,ev_product,ev]
  grind

theorem coeff_shifted (s : Nat) (f : Polynomial E) (j : Nat) :
    coeff (shift s f) (s+j) = coeff f j := by
  induction f with
  | nil => rfl
  | cons t ts ih =>
    simp only [shift,List.map_cons,coeff,Nat.add_left_cancel_iff] at *
    rw [ih]

theorem align (n : Nat) (hn : 3 ≤ n) : delta n + (n+3) = width n := by
  unfold delta width
  omega

theorem pivot (p x q w : Nat → E) (n : Nat) (hn : 3 ≤ n)
    (c a b : Polynomial E) (ha : below a (width n)) (y : E) :
    coeff (errorPoly p x q w n c a b y) (width n) =
      coeff (product (padded p x q n) (weights w n)) (n+3) - y := by
  have hc : coeff (shift (delta n) (product (padded p x q n) (weights w n))) (width n) =
      coeff (product (padded p x q n) (weights w n)) (n+3) := by
    rw [←align n hn,coeff_shifted]
  simp only [errorPoly,coeff_append,coeff_neg,coeff_shift (Nat.lt_succ_self (width n)),
    coeff_absent ha,hc,coeff,if_true]
  grind

theorem pivot_mle (p x q r : Nat → E) (c a b : Polynomial E)
    (ha : below a (2^21)) (y : E) :
    coeff (errorPoly p x q (chi r 20) (2^20) c a b y) (2^21) = mle r 20 x - y := by
  rw [show (2:Nat)^21=width (2^20) by decide] at ha ⊢
  exact Eq.trans (pivot p x q (chi r 20) (2^20) (by decide) c a b ha y)
    (congrArg (fun v => v-y) (extract_mle p x q r 20))

omit [Field E] in
theorem multiplier_degree (w : Nat → E) (n : Nat) (hn : 3 ≤ n) :
    below (multiplier w n) (width n - 3) := by
  have := align n hn
  exact below_shift (below_weights w n) (by omega)

omit [Field E] in
theorem padded_fits (p x q : Nat → E) (n : Nat) (hn : 8 ≤ n) :
    below (padded p x q n) (width n) := by
  unfold width
  exact below_append (below_append (below_mono (below_words p 4) (by omega))
    (below_shift (below_words x n) (by omega))) (below_shift (below_words q 4) (by omega))

theorem neg_bound {f : Polynomial E} {d : Nat} (hf : below f d) : below (neg f) d := by
  intro t ht
  obtain ⟨s,hs,rfl⟩ := List.mem_map.mp ht
  exact hf s hs

theorem error_bound (p x q w : Nat → E) (n : Nat) (hn : 3 ≤ n)
    (c a b : Polynomial E) (hc : below c (width n)) (ha : below a (width n))
    (hb : below b (width n)) (y : E) :
    below (errorPoly p x q w n c a b y) (3*width n-4+1) := by
  have h := align n hn
  have hw : width n = 2*n := rfl
  have hh := multiplier_degree w n hn
  have hprod := below_product hc hh (k := 2*width n-4) (by omega)
  apply below_append
  · apply below_append
    · apply below_append
      · exact below_append (below_shift (below_padded_product p x q w n) (by omega))
          (below_shift hprod (by omega))
      · exact neg_bound (below_mono ha (by omega))
    · exact neg_bound (below_shift hb (by omega))
  · simp [below]
    omega

/-- A cubic in the spare block fits because H has degree at most W−4. -/
theorem honest_cubic (p x q w : Nat → E) (n : Nat) (hn : 8 ≤ n)
    (c : Polynomial E) (hc : below c 4) :
    let a := shift (delta n) (leftPart p x w n)
    let b := rightPart q x w n ++ product c (multiplier w n)
    below (padded p x q n) (width n) ∧ below c (width n) ∧
      below a (width n) ∧ below b (width n) ∧
      ∀ t, check p x q w n c a b (dot x w n) t := by
  obtain ⟨ha,hb,he⟩ := correct p x q w n
  have hd := align n (by omega)
  have hh := multiplier_degree w n (by omega)
  have hw : width n = 2*n := rfl
  refine ⟨padded_fits p x q n hn,below_mono hc (by omega),below_shift ha (by omega),
    below_append (below_mono hb (by omega)) (below_product hc hh (by omega)),?_⟩
  intro t
  have hp : t^(width n) = t^(delta n)*t^(n+3) := by rw [←Semiring.pow_add,hd]
  have hs : t^(width n+1) = t^(delta n)*t^(n+3+1) := by
    rw [←Semiring.pow_add,←Nat.add_assoc,hd]
  have eq := he t
  simp only [check,multiplier,ev_append,ev_product,ev_shift,hp,hs]
  grind

theorem honest (p x q w : Nat → E) (n : Nat) (hn : 8 ≤ n) :
    below (padded p x q n) (width n) ∧ below (shift (delta n) (leftPart p x w n)) (width n) ∧
      below (rightPart q x w n) (width n) ∧
      ∀ t, check p x q w n [] (shift (delta n) (leftPart p x w n))
        (rightPart q x w n) (dot x w n) t := by
  obtain ⟨hf,_,ha,hb,he⟩ := honest_cubic p x q w n hn [] (by simp [below])
  simp only [product,List.flatMap_nil,List.append_nil] at hb he
  exact ⟨hf,ha,hb,he⟩

theorem two_points (p x q w : Nat → E) (n : Nat) (hn : 3 ≤ n)
    (c a b : Polynomial E) (hc : below c (width n)) (ha : below a (width n))
    (hb : below b (width n)) (y : E) (hy : y ≠ dot x w n)
    (xs : List E) (ys : E → List E) (hd : xs.Nodup)
    (hx : ∀ t ∈ xs, check p x q w n c a b y t)
    (hs : ∀ u ∈ xs, u ∉ ys u ∧ (ys u).Nodup ∧ ∀ v ∈ ys u, check p x q w n c a b y v) :
    (pairs xs ys).length ≤ (3*width n-4)*(3*width n-4-1) := by
  have hp : coeff (errorPoly p x q w n c a b y) (width n) ≠ 0 := by
    rw [pivot p x q w n hn c a b ha y,extracted]
    grind
  have hz (t : E) (h : check p x q w n c a b y t) :
      ev (errorPoly p x q w n c a b y) t = 0 := by
    unfold check at h
    rw [error_eval,h]
    grind
  apply two_tests (error_bound p x q w n hn c a b hc ha hb y) hp hd
    (fun t ht => hz t (hx t ht))
  intro u hu
  obtain ⟨h1,h2,h3⟩ := hs u hu
  exact ⟨h1,h2,fun v hv => hz v (h3 v hv)⟩

end Gap.Tensor
