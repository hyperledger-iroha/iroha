import TerminalLinear

/-!
A fixed prefix and verifier random tape determine a challenge policy.
The policy may condition all future draws on every packet already seen.
A public filter may reject paths, including those with deficient rank.
The result assumes uniform base masks conditional on that fixed prefix.
It is a statement about the transmitted field words alone.
-/
namespace Terminal
open Setup Lean.Grind RankTwo.Transpose.DegreeCount
open scoped Classical
variable {F E : Type} [Field F] [Field E]

/-- The final challenge may depend on the final scalar too. -/
inductive Coins (E : Type) : Nat → Type
  | close (last : E → E) : Coins E 0
  | draw {n : Nat} (coin : E × E → E) (more : E × E → Coins E n) : Coins E (n+1)

def point : (n : Nat) → Coins E n → Tape E n → Vec E n
  | 0, .close _, _ => PUnit.unit
  | n+1, .draw coin more, (p,t) => (coin p,point n (more p) t)

def lastCoin : (n : Nat) → Coins E n → Tape E n → E
  | 0, .close last, u => last u
  | n+1, .draw _ more, (p,t) => lastCoin n (more p) t

def play : (n : Nat) → Coins E n → Table E (1+n) → Table E (1+n) → Tape E n
  | 0, .close _, f, _ => f low
  | n+1, .draw coin more, f, g =>
    let p := packet (1+n) f g
    (p,play n (more p) (fold (1+n) (coin p) f) (fold (1+n) (coin p) g))

theorem consistent (n : Nat) (c : Coins E n) (f g : Table E (1+n)) (m : Tape E n) :
    play n c f g = m ↔ emit n f g (point n c m) = m := by
  induction n with
  | zero => cases c; exact Iff.rfl
  | succ n ih =>
    obtain ⟨p,m⟩ := m
    cases c with
    | draw coin more =>
      rw [play,point,emit]
      constructor
      · intro e
        obtain ⟨e,h⟩ := Prod.mk.inj e
        subst p
        exact Prod.ext rfl ((ih _ _ _ _).mp h)
      · intro e
        obtain ⟨e,h⟩ := Prod.mk.inj e
        subst p
        exact Prod.ext rfl ((ih _ _ _ _).mpr h)

theorem publicAnswer (n : Nat) (c : Coins E n) (f g : Table E (1+n)) (m : Tape E n)
    (sent : play n c f g = m) (ok : admissible n g (point n c m)) :
    reader n g (dot (1+n) f g) m (point n c m) (lastCoin n c m) =
      mle (1+n) f (plus 1 n (point n c m) (lastCoin n c m,PUnit.unit)) := by
  have e := complete n f g (point n c m) (lastCoin n c m) ok
  rw [(consistent _ _ _ _ _).mp sent] at e
  exact e

variable (d : Alphabet F) (B : Coordinates F E)

noncomputable def hits (n k : Nat) (s : Vec (Slot (1+n)) k)
    (c : Coins E n) (f g : Table E (1+n)) (m : Tape E n) :=
  (grid d k).countP (fun z => decide (play n c (encoded B.up (1+n) k s f z) g = m))

/-- No claim of independence between a path and earlier messages is
    needed. A candidate transcript fixes the path for its own fiber. -/
theorem countPath (n k : Nat) (s : Vec (Slot (1+n)) k)
    (c : Coins E n) (f g : Table E (1+n)) (m : Tape E n) (small : width n ≤ k)
    (onto : RightInverse (matrix B n k s g (point n c m))) :
    hits d B n k s c f g m = q d ^ (k-width n) := by
  let r := point n c m
  have eq (z : Vec F k) :
      decide (play n c (encoded B.up (1+n) k s f z) g = m) =
      decide (addV (width n) (matrix B n k s g r z) (raw B n f g r) = flatten B n m) := by
    apply Bool.eq_iff_iff.mpr
    simp only [decide_eq_true_eq]
    rw [consistent,←affine]
    exact (inject B n _ _).symm
  simp only [hits,eq]
  exact shifted d _ (additive B n k s g r) onto _ _ small

/-- The decision to release is public after the transcript is fixed. -/
noncomputable def released (n k : Nat) (s : Vec (Slot (1+n)) k)
    (c : Coins E n) (f g : Table E (1+n)) (keep : Tape E n → Prop) (m : Tape E n) :=
  if keep m then hits d B n k s c f g m else 0

theorem exact78 (s : Vec (Slot 20) 92) (c : Coins E 19)
    (f g : Table E 20) (keep : Tape E 19 → Prop)
    (onto : ∀ m, keep m → RightInverse (matrix B 19 92 s g (point 19 c m))) (m : Tape E 19) :
    released d B 19 92 s c f g keep m = if keep m then q d^14 else 0 := by
  by_cases h : keep m
  · rw [released,if_pos h,if_pos h]
    exact countPath d B _ _ _ _ _ _ m (by decide) (onto m h)
  · rw [released,if_neg h,if_neg h]

theorem identical (s : Vec (Slot 20) 92) (c : Coins E 19)
    (f h g : Table E 20) (keep : Tape E 19 → Prop)
    (onto : ∀ m, keep m → RightInverse (matrix B 19 92 s g (point 19 c m))) (m : Tape E 19) :
    released d B 19 92 s c f g keep m = released d B 19 92 s c h g keep m := by
  rw [exact78 d B s c f g keep onto m,exact78 d B s c h g keep onto m]

#print axioms consistent
#print axioms publicAnswer
#print axioms countPath
#print axioms exact78
#print axioms identical
end Terminal
