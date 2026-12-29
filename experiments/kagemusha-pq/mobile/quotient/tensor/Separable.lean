import Pivot

/-!
One separable tensor. Its first 21 factors are (1,t^(2^j)), followed
by (1,t^(W+1)) and (H(t),−1). The four contiguous blocks are ordered
F, C, A', B' and the first coordinate selects the least significant bit.
-/
namespace Gap.Tensor
open Lean.Grind
variable {E : Type} [Field E]

theorem total_add (f g : Nat → E) (n : Nat) :
    total (fun i => f i + g i) n = total f n + total g n := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih => simp only [total,ih]; grind

theorem total_single (k n : Nat) (u : E) :
    total (fun i => if k=i then u else 0) n = if k<n then u else 0 := by
  induction n with
  | zero => simp [total]
  | succ n ih =>
    rw [total,ih]
    by_cases h : k=n
    · subst k
      rw [if_pos rfl,if_neg (by omega),if_pos (by omega)]
      grind
    · rw [if_neg h]
      split <;> split <;> first | omega | grind

theorem eval_total (t : E) (p : Polynomial E) (n : Nat) (hp : below p n) :
    total (fun i => coeff p i * t^i) n = ev p t := by
  induction p with
  | nil =>
    have he : total (fun i => coeff ([] : Polynomial E) i * t^i) n =
        total (fun i => if n=i then (0:E) else 0) n := by
      apply total_congr
      intro i hi
      simp only [coeff,if_neg (by omega : n≠i)]
      grind
    rw [he,total_single,if_neg (by omega),ev]
  | cons a p ih =>
    have ha := hp a (by simp)
    have hb : below p n := fun b h => hp b (List.mem_cons_of_mem _ h)
    have he : total (fun i => coeff (a::p) i * t^i) n =
        total (fun i => (if a.1=i then a.2*t^a.1 else 0) + coeff p i * t^i) n := by
      apply total_congr
      intro i _
      rw [coeff]
      split
      · subst i; grind
      · grind
    rw [he,total_add,total_single,if_pos ha,ih hb,ev]

def pair (weights : E × E) (lo hi : E) := weights.1 * lo + weights.2 * hi

def lowBits (t : E) : Nat → (Nat → E) → E
  | 0, f => f 0
  | k+1, f => pair (1,t^(2^k:Nat)) (lowBits t k f)
      (lowBits t k (fun i => f (2^k+i)))

theorem low_total (t : E) (k : Nat) (f : Nat → E) :
    lowBits t k f = total (fun i => f i * t^i) (2^k) := by
  induction k generalizing f with
  | zero =>
    change f 0 = f 0 * t^(0:Nat) + 0
    rw [Semiring.pow_zero]
    grind
  | succ k ih =>
    rw [lowBits,ih,ih,Nat.pow_succ,Nat.mul_two,total_split,pair]
    have he : total (fun i => f (2^k+i) * t^(2^k+i:Nat)) (2^k) =
        t^(2^k:Nat)*total (fun i => f (2^k+i) * t^i) (2^k) := by
      rw [←total_scaled]
      apply total_congr
      intro i _
      rw [Semiring.pow_add]
      grind
    rw [he]
    dsimp
    grind

theorem low_eval (t : E) (k : Nat) (p : Polynomial E) (f : Nat → E)
    (hp : below p (2^k)) (hf : ∀ i, i < 2^k → f i = coeff p i) :
    lowBits t k f = ev p t := by
  rw [low_total,←eval_total t p (2^k) hp]
  apply total_congr
  intro i hi
  rw [hf i hi]

def pack (W : Nat) (f c a b : Polynomial E) (i : Nat) : E :=
  if i < W then coeff f i
  else if i < 2*W then coeff c (i-W)
  else if i < 3*W then coeff a (i-2*W)
  else coeff b (i-3*W)

def read (k : Nat) (t h : E) (data : Nat → E) :=
  let W := (2:Nat)^k
  let v := (1,t^(W+1))
  let lo := pair v (lowBits t k data) (lowBits t k (fun i => data (W+i)))
  let hi := pair v (lowBits t k (fun i => data (2*W+i)))
    (lowBits t k (fun i => data (3*W+i)))
  pair (h,-1) lo hi

theorem read_eval (k : Nat) (t h : E) (f c a b : Polynomial E)
    (hf : below f (2^k)) (hc : below c (2^k)) (ha : below a (2^k)) (hb : below b (2^k)) :
    read k t h (pack (2^k) f c a b) =
    h * (ev f t + t^(2^k+1:Nat)*ev c t) - ev a t - t^(2^k+1:Nat)*ev b t := by
  let W := (2:Nat)^k
  let data := pack W f c a b
  have e1 : lowBits t k data = ev f t := by
    apply low_eval _ _ _ _ hf
    intro i hi
    exact if_pos hi
  have e2 : lowBits t k (fun i => data (W+i)) = ev c t := by
    apply low_eval _ _ _ _ hc
    intro i hi
    change i < W at hi
    unfold data pack
    rw [if_neg (by omega),if_pos (by omega),show W+i-W=i by omega]
  have e3 : lowBits t k (fun i => data (2*W+i)) = ev a t := by
    apply low_eval _ _ _ _ ha
    intro i hi
    change i < W at hi
    unfold data pack
    rw [if_neg (by omega),if_neg (by omega),if_pos (by omega),show 2*W+i-2*W=i by omega]
  have e4 : lowBits t k (fun i => data (3*W+i)) = ev b t := by
    apply low_eval _ _ _ _ hb
    intro i hi
    change i < W at hi
    unfold data pack
    rw [if_neg (by omega),if_neg (by omega),if_neg (by omega),show 3*W+i-3*W=i by omega]
  unfold data W at *
  simp only [read,pair,e1,e2,e3,e4]
  grind

theorem one_tensor (p x q r : Nat → E) (c a b : Polynomial E) (y t : E)
    (hc : below c (2^21)) (ha : below a (2^21)) (hb : below b (2^21)) :
    check p x q (chi r 20) (2^20) c a b y t ↔
    read 21 t (t^(1048573:Nat)*sparse r t 20)
      (pack (2^21) (padded p x q (2^20)) c a b) = t^(2^21:Nat)*y := by
  have hw : width (2^20) = 2^21 := by decide
  have hd : delta (2^20) = 1048573 := by decide
  have hf := padded_fits p x q (2^20) (by decide)
  rw [hw] at hf
  simp only [check,multiplier,ev_shift,hw,hd,sparse_eq,read_eval 21 t _ _ _ _ _ hf hc ha hb]

/-- Out of all ordered draws, count those passing both reads at distinct points.
Any further per-point restrictions may be included in accept. -/
theorem read_count (p x q r : Nat → E) (c a b : Polynomial E) (y : E)
    (hc : below c (2^21)) (ha : below a (2^21)) (hb : below b (2^21))
    (hy : y ≠ mle r 20 x)
    (s : List E) (hn : s.Nodup) (accept : E → Bool)
    (h : ∀ t ∈ s, accept t = true →
      read 21 t (t^(1048573:Nat)*sparse r t 20)
        (pack (2^21) (padded p x q (2^20)) c a b) = t^(2^21:Nat)*y)
    [DecidableEq E] :
    (pairs (s.filter accept) (fun u => s.filter fun v => accept v && decide (u ≠ v))).length
      ≤ 6291452 * 6291451 := by
  have hcheck (t : E) (ht : t ∈ s) (ht' : accept t = true) :=
    (one_tensor p x q r c a b y t hc ha hb).mpr (h t ht ht')
  have hw : width (2^20) = 2^21 := by decide
  have hd : 6291452 = 3*width (2^20)-4 := by decide
  have hd' : 6291451 = 3*width (2^20)-4-1 := by decide
  rw [hd,hd']
  rw [←hw] at ha hb hc
  rw [←mle_eq] at hy
  apply two_points p x q (chi r 20) (2^20) (by decide) c a b hc ha hb y hy
  · exact hn.sublist List.filter_sublist
  · intro t ht
    obtain ⟨ht1,ht2⟩ := List.mem_filter.mp ht
    exact hcheck t ht1 ht2
  · intro u _
    refine ⟨by simp,hn.sublist List.filter_sublist,?_⟩
    intro v hv
    obtain ⟨hv1,hv2⟩ := List.mem_filter.mp hv
    simp at hv2
    exact hcheck v hv1 hv2.1

end Gap.Tensor
