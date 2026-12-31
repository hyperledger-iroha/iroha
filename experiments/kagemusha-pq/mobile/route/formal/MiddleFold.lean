import Direct

/-!
Recombine two middle-product splits in the same field. The reversed
weight polynomial takes the *upper* branch at its constant term.
The proof works at zero and at arbitrary powers of the query point.
It proves a polynomial identity and strict support bounds. It makes no
assumption about how a verifier authenticates the inputs to a merge.
-/
namespace Gap.MiddleFold
open Lean.Grind
variable {E : Type} [Field E]

/-- A split for a length m block. D = X G, and T D has middle
    coefficient y, low part L and high part H. -/
structure Split (E : Type) where
  d : Polynomial E
  l : Polynomial E
  y : E
  h : Polynomial E

/-- No division by the query point or either branch weight is used. -/
theorem recombine (t w r q a b g da db la lb ya yb ha hb : E)
    (hda : da = g*a) (hdb : db = g*b)
    (sa : t*da = la + w*ya + w*t*ha)
    (sb : t*db = lb + w*yb + w*t*hb) :
    t*(g*(r+q*w))*(a+w*b) =
      (r*t*da + w*(q*la+r*lb)) + (w*w)*(q*ya+r*yb) +
        (w*w)*t*(q*db + q*ha+r*hb) := by
  have mid : q*(t*da) + r*(t*db) =
      q*la+r*lb + w*(q*ya+r*yb) + w*t*(q*ha+r*hb) := by
    rw [sa,sb]
    grind
  have expand : t*(g*(r+q*w))*(a+w*b) =
      r*t*da + w*(q*(t*da) + r*(t*db)) + w*w*t*(q*db) := by
    rw [hda,hdb]
    grind
  rw [expand,mid]
  grind

def merge (m : Nat) (r : E) (a b : Split E) : Split E where
  d := row (0,r) a.d ++ row (m,1-r) a.d ++ row (m,r) b.d ++ row (m+m,1-r) b.d
  l := row (1,r) a.d ++ row (m,1-r) a.l ++ row (m,r) b.l
  y := (1-r)*a.y + r*b.y
  h := row (0,1-r) b.d ++ row (0,1-r) a.h ++ row (0,r) b.h

def Supported (s : Split E) (m : Nat) : Prop :=
  below s.d (2*m-1) ∧ below s.l m ∧ below s.h (m-1)

private theorem belowRow {p : Polynomial E} {k i d : Nat} (r : E)
    (h : below p d) (bound : i+d ≤ k) : below (row (i,r) p) k := by
  intro t ht
  obtain ⟨a,ha,rfl⟩ := List.mem_map.mp ht
  have := h a ha
  dsimp
  omega

theorem support (m : Nat) (r : E) (a b : Split E) (pos : 0 < m)
    (ha : Supported a m) (hb : Supported b m) :
    Supported (merge m r a b) (m+m) := by
  obtain ⟨ad,al,ah⟩ := ha
  obtain ⟨bd,bl,bh⟩ := hb
  exact ⟨below_append (below_append (below_append (belowRow _ ad (by omega))
    (belowRow _ ad (by omega))) (belowRow _ bd (by omega))) (belowRow _ bd (by omega)),
    below_append (below_append (belowRow _ ad (by omega)) (belowRow _ al (by omega)))
      (belowRow _ bl (by omega)),
    below_append (below_append (belowRow _ bd (by omega)) (belowRow _ ah (by omega)))
      (belowRow _ bh (by omega))⟩

def Matches (s : Split E) (x w : Nat → E) (m : Nat) : Prop :=
  Supported s m ∧ s.y = dot x w m ∧
  ∀ t, ev s.d t = ev (weights w m) t * ev (words x m) t ∧
    t * ev s.d t = ev s.l t + t^m * s.y + t^m*t * ev s.h t

private theorem halves (x : Nat → E) (m n : Nat) (t : E) :
    ev (words x (m+n)) t = ev (words x m) t +
      t^m * ev (words (fun i => x (m+i)) n) t := by
  induction n with
  | zero => simp only [Nat.add_zero,words,ev]; grind
  | succ n ih =>
    rw [Nat.add_succ,words,ev,ih,words,ev,Semiring.pow_add]
    grind

theorem merge_matches (x w : Nat → E) (m : Nat) (r : E) (a b : Split E) (pos : 0 < m)
    (ha : Matches a x w m) (hb : Matches b (fun i => x (m+i)) w m) :
    Matches (merge m r a b) x (extend w m r) (m+m) := by
  obtain ⟨sa,ya,ea⟩ := ha
  obtain ⟨sb,yb,eb⟩ := hb
  refine ⟨support m r a b pos sa sb, ?_, ?_⟩
  · simp only [merge,ya,yb,extend_dot]
  · intro t
    obtain ⟨ad,al⟩ := ea t
    obtain ⟨bd,bl⟩ := eb t
    have d : ev (merge m r a b).d t =
        ev (weights (extend w m r) (m+m)) t * ev (words x (m+m)) t := by
      rw [extend_reverse,halves x m m]
      simp only [merge,ev_append,ev_row,Semiring.pow_zero,Semiring.pow_add,ad,bd]
      grind
    refine ⟨d,?_⟩
    rw [d,extend_reverse,halves x m m]
    have id := recombine t (t^m) r (1-r) _ _ _ _ _ _ _ _ _ _ _ ad bd al bl
    simp only [merge,ev_append,ev_row,Semiring.pow_zero,Semiring.pow_add]
    grind

/-- Recursive description of the formal polynomials. This is an
    algebraic specification. Evaluation can merge scalar states. -/
def fold (point : Nat → E) : Nat → (Nat → E) → Split E
  | 0, x => ⟨[(0,x 0)], [], x 0, []⟩
  | k+1, x => merge (2^k) (point k) (fold point k x)
      (fold point k (fun i => x (2^k+i)))

theorem fold_matches (point x : Nat → E) (k : Nat) :
    Matches (fold point k x) x (chi point k) (2^k) := by
  induction k generalizing x with
  | zero =>
    refine ⟨?_,?_,?_⟩
    · simp [Supported,fold,below]
    · simp only [fold,chi,dot]
      grind
    · intro t
      simp only [fold,chi,words,weights,reversePrefix,ev,Semiring.pow_zero]
      grind
  | succ k ih =>
    rw [chi,Nat.pow_succ,Nat.mul_two,fold]
    exact merge_matches x (chi point k) (2^k) (point k) _ _ (Nat.pow_pos (by decide))
      (ih x) (ih _)

/-- Adding the two private cubics after the recursion gives precisely
    the masked identity used by the direct verifier. -/
theorem masked (point x l h : Nat → E) (k : Nat) (t : E) :
    Direct.passes l x h (chi point k) (2^k)
      ((fold point k x).l ++ words l 4) ((fold point k x).h ++ words h 4)
      (mle point k x) t := by
  obtain ⟨_,y,check⟩ := fold_matches point x k
  obtain ⟨d,s⟩ := check t
  rw [y,mle_eq,d] at s
  unfold Direct.passes
  rw [ev_append,ev_append,Semiring.pow_succ]
  grind

/-- Both padded sides fit in the original vectors when 4 ≤ 2^k. -/
theorem masked_support (point x l h : Nat → E) (k : Nat) (hm : 4 ≤ 2^k) :
    below ((fold point k x).l ++ words l 4) (2^k) ∧
    below ((fold point k x).h ++ words h 4) (2^k) := by
  obtain ⟨⟨_,lo,hi⟩,_,_⟩ := fold_matches point x k
  exact ⟨below_append lo (below_mono (below_words _ _) hm),
    below_append (below_mono hi (Nat.sub_le _ _)) (below_mono (below_words _ _) hm)⟩

end Gap.MiddleFold
#print axioms Gap.MiddleFold.recombine
#print axioms Gap.MiddleFold.support
#print axioms Gap.MiddleFold.merge_matches
#print axioms Gap.MiddleFold.fold_matches
#print axioms Gap.MiddleFold.masked
#print axioms Gap.MiddleFold.masked_support
