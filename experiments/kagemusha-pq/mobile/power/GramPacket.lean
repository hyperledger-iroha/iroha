import GramFold

/-!
A block of n challenges on an arbitrary suffix of m variables. The
identity also covers the dedicated last cell, whose first factors the
prover allocates only after the ten early challenges.
-/
namespace GramFold
open Setup Lean.Grind PowerFold PadRounds
open scoped Classical
variable {K : Type} [Field K]

def run (m : Nat) : (n : Nat) → Matrix K n → Vec K n → Vec (K × K) n → K → Vec (K × K) n
  | 0, _, _, _, _ => ()
  | n+1, g, (r,rs), (p,ps), a =>
    (addPad (raw n g) p (2^(m+n)) a, run m n (shrink n r g) rs ps (PadRounds.next a r p))

def advance (m : Nat) : (n : Nat) → Vec K n → Table K (m+n) → Table K m
  | 0, _, f => f
  | n+1, (r,rs), f => advance m n rs (fold (m+n) r f)

/-- The masked Gram messages are exactly the first n messages of the
    direct packet. The rest uses the ordinary rows after n folds. -/
theorem cut (k m n : Nat) (u v : Lanes K k (m+n)) (z : Table K (m+n))
    (r : Vec K n) (rs : Vec K m) (p : Vec (K × K) n) (ps : Vec (K × K) m) (a : K) :
    packet k (m+n) u v z (plus m n r rs) (plus m n p ps) a =
    plus m n (run m n (gram k m n u v z) r p a)
      (packet k m (fun i => advance m n r (u i)) (fun i => advance m n r (v i))
        (advance m n r z) rs ps (carry n r p a)) := by
  induction n generalizing a with
  | zero => rfl
  | succ n ih =>
    obtain ⟨x,xs⟩ := r
    obtain ⟨y,ys⟩ := p
    simp only [plus,Nat.add_succ,packet,run,advance,carry,coefficients,transition]
    exact congrArg (Prod.mk _) (ih (down k (m+n) x u) (down k (m+n) x v)
      (fold (m+n) x z) xs ys (PadRounds.next a x y))

def ones : (n : Nat) → Bits n
  | 0 => ()
  | n+1 => (true,ones n)

def mass : (n : Nat) → Vec K n → K
  | 0, _ => 1
  | n+1, (x,xs) => x * mass n xs

noncomputable def last (n : Nat) (a : K) (f : Table K n) : Table K n :=
  fun i => if i = ones n then f i + a else f i

theorem suffix (m n : Nat) (i : Bits n) (s : Bits m) (h : plus m n i s = ones (m+n)) :
    s = ones m := by
  induction n with
  | zero => exact h
  | succ n ih =>
    obtain ⟨x,xs⟩ := i
    exact ih xs (congrArg Prod.snd h)

/-- If V is zero on the last suffix for all prefix addresses then a
    pad in U at the very last row changes no early Gram entry. -/
theorem invisible (k m n : Nat) (u v : Lanes K k (m+n)) (z : Table K (m+n))
    (a : Table K k) (hv : ∀ l i, v l (plus m n i (ones m)) = 0) :
    gram k m n (fun l => last (m+n) (a l) (u l)) v z = gram k m n u v z := by
  funext i j
  unfold gram
  congr 1
  congr 1
  funext l
  congr 1
  funext s
  simp only [last]
  split
  · next h => rw [suffix m n i s h,hv,Semiring.mul_zero,Semiring.mul_zero]
  · rfl

theorem foldLast (m : Nat) (a r : K) (f : Table K (m+1)) :
    fold m r (last (m+1) a f) = last m (a*r) (fold m r f) := by
  funext s
  have left : (false,s) ≠ ones (m+1) := fun h => Bool.false_ne_true (congrArg Prod.fst h)
  have right : (true,s) = ones (m+1) ↔ s = ones m :=
    ⟨fun h => congrArg Prod.snd h, fun h => by rw [h]; rfl⟩
  simp only [fold,last]
  split <;> grind

theorem delayed (m n : Nat) (r : Vec K n) (a : K) (f : Table K (m+n)) :
    advance m n r (last (m+n) a f) = last m (a * mass n r) (advance m n r f) := by
  induction n generalizing a with
  | zero => rw [mass,Semiring.mul_one]; rfl
  | succ n ih =>
    obtain ⟨x,xs⟩ := r
    change advance m n xs (fold (m+n) x (last ((m+n)+1) a f)) =
      last m (a*(x*mass n xs)) (advance m n xs (fold (m+n) x f))
    rw [foldLast,ih,Semiring.mul_assoc]

/-- The formula for the late table agrees with folding the padded rows
    from round one. Instantiating m=23 and n=10 gives the wallet split. -/
theorem deferLast (k m n : Nat) (u v : Lanes K k (m+n)) (z : Table K (m+n))
    (r : Vec K n) (rs : Vec K m) (p : Vec (K × K) n) (ps : Vec (K × K) m)
    (a : K) (pad : Table K k) (hv : ∀ l i, v l (plus m n i (ones m)) = 0) :
    packet k (m+n) (fun l => last (m+n) (pad l) (u l)) v z (plus m n r rs) (plus m n p ps) a =
    plus m n (run m n (gram k m n u v z) r p a)
      (packet k m (fun i => last m (pad i * mass n r) (advance m n r (u i)))
        (fun i => advance m n r (v i)) (advance m n r z) rs ps (carry n r p a)) := by
  rw [cut, invisible k m n u v z pad hv]
  simp only [delayed]

#print axioms cut
#print axioms invisible
#print axioms delayed
#print axioms deferLast
end GramFold
