import Compress

/-!
The four separable weights in the monetary setup. A fresh power row
and an inherited equality row occur separately for each predecessor.
-/
namespace Setup.Stream
open Lean.Grind
variable {K : Type u} [Field K] {m n : Nat}

def split {α : Type u} (m : Nat) : (n : Nat) → Vec α (m+n) → Vec α n × Vec α m
  | 0, v => (PUnit.unit,v)
  | n+1, (x,xs) => let p := split m n xs; ((x,p.1),p.2)

omit [Field K] in
theorem split_plus (m n : Nat) (r : Vec K (m+n)) :
    plus m n (split m n r).1 (split m n r).2 = r := by
  induction n with
  | zero => rfl
  | succ n ih =>
    obtain ⟨x,xs⟩ := r
    exact congrArg (fun ys => (x,ys)) (ih xs)

theorem block_add (m n : Nat) (a b : Rows K n m) :
    (fun x => block m n a x + block m n b x) =
    block m n (fun d i => a d i + b d i) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    funext ⟨x,xs⟩
    exact congrFun (ih (fun d => a (x,d)) (fun d => b (x,d))) xs

theorem block_scale (m n : Nat) (a : Rows K n m) (s : K) :
    (fun x => s * block m n a x) = block m n (fun d i => s * a d i) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    funext ⟨x,xs⟩
    exact congrFun (ih (fun d => a (x,d))) xs

/-- Split the equality polynomial on a parent endpoint into low and
    high tables. There is no truncation on the high equality table. -/
theorem chi_split (m n : Nat) (r : Vec K (m+n)) :
    chi (m+n) r = block m n (fun d i =>
      chi n (split m n r).1 d * chi m (split m n r).2 i) := by
  induction n with
  | zero =>
    funext i
    change chi m r i = 1 * chi m r i
    grind
  | succ n ih =>
    obtain ⟨x,xs⟩ := r
    funext ⟨b,w⟩
    let s : K := if b then x else 1-x
    let low := chi n (split m n xs).1
    let high := chi m (split m n xs).2
    change s * chi (m+n) xs w =
      block m n (fun d i => (s * low d) * high i) w
    rw [ih]
    have h : (fun d i => (s*low d)*high i) = (fun d i => s*(low d*high i)) := by
      funext d i
      grind
    rw [h, ← block_scale]

def power (p : Parent K m n) : Table K n := fun d => p.z ^ number n d

def fresh (width : Nat) (p : Parent K m n) : Table K (1+m) :=
  block 1 m (fun j r => coin width p j * gate p.active r)

def oldLow (p : Parent K m n) : Table K n :=
  chi n (split (1+m) n p.old).1

def oldHigh (p : Parent K m n) : Table K (1+m) :=
  fun i => carry p * chi (1+m) (split (1+m) n p.old).2 i

theorem power_terms (width : Nat) (p : Parent K m n) :
    raw width p = block (1+m) n (fun d i => power p d * fresh width p i) := by
  unfold raw fresh power
  congr 1
  funext d
  rw [block_scale]
  congr 1
  funext j r
  grind

theorem inherited_terms (p : Parent K m n) :
    (fun x => carry p * chi (1+m+n) p.old x) =
    block (1+m) n (fun d i => oldLow p d * oldHigh p i) := by
  rw [chi_split (1+m) n p.old, block_scale]
  unfold oldLow oldHigh
  congr 1
  funext d i
  grind

theorem parent_terms (width : Nat) (p : Parent K m n) :
    weight width p = block (1+m) n (fun d i =>
      power p d * fresh width p i + oldLow p d * oldHigh p i) := by
  rw [← block_add (1+m) n (fun d i => power p d * fresh width p i)
      (fun d i => oldLow p d * oldHigh p i), ← power_terms, ← inherited_terms]
  rfl

/-- Index 2*p is fresh. Index 2*p+1 is inherited. -/
def four {α : Type u} (a b c d : α) : Bits 2 → α :=
  fun (hi0,hi1,_) => if hi1 then (if hi0 then d else c) else (if hi0 then b else a)

def lows (p q : Parent K m n) : Terms K 2 n :=
  four (power p) (oldLow p) (power q) (oldLow q)

def highs (width : Nat) (p q : Parent K m n) : Terms K 2 (1+m) :=
  four (fresh width p) (oldHigh p) (fresh width q) (oldHigh q)

theorem separated (width : Nat) (p q : Parent K m n) :
    pair width p q = block (1+m) n (mix (lows p q) (highs width p q)) := by
  unfold pair
  rw [parent_terms, parent_terms, block_add]
  congr 1
  funext d i
  simp only [mix,total,lows,highs,four,Bool.false_eq_true,if_false,if_true]
  grind

def panelRows (a : Panel K m n) : Rows K n (1+m) :=
  fun d => block 1 m (fun j r => a r.1 j d)

/-- All 22 two-coefficient messages agree, including the last seven
    which recompute the table and use the four folded weights. -/
theorem monetary_tape (a : Panel K 6 15) (p q : Parent K 6 15)
    (x : Vec K 15) (y : Vec K 7) :
    streamed (panelRows (pad 47 a)) (lows p q) (highs 47 p q) x y =
    messages 22 (array (pad 47 a)) (pair 47 p q) (plus 7 15 x y) := by
  rw [separated]
  exact combine _ _ _ _ _

theorem monetary_output (a : Panel K 6 15) (x : Vec K 15) (y : Vec K 7) :
    collapse 7 (collapseRows (panelRows (pad 47 a)) x) y =
    mle 22 (array (pad 47 a)) (plus 7 15 x y) :=
  output (panelRows (pad 47 a)) x y

theorem monetary_weight (p q : Parent K 6 15) (x : Vec K 15) (y : Vec K 7) :
    collapse 7 (restore (lows p q) (highs 47 p q) x) y =
    mle 22 (pair 47 p q) (plus 7 15 x y) := by
  rw [separated]
  exact final_weight _ _ _ _

/-- Replaying the projected tape agrees with replaying the dense tape
    for any initial claim, regardless of validity. -/
theorem replay_same (a : Panel K 6 15) (p q : Parent K 6 15)
    (x : Vec K 15) (y : Vec K 7) (s : K) :
    replay 22 s (streamed (panelRows (pad 47 a)) (lows p q) (highs 47 p q) x y)
      (plus 7 15 x y) =
    replay 22 s (messages 22 (array (pad 47 a)) (pair 47 p q) (plus 7 15 x y))
      (plus 7 15 x y) := by
  rw [monetary_tape]

/-- The projected reduction with direct public decision. -/
theorem projected_decision (a : Panel K 6 15) (p q : Parent K 6 15)
    (x : Vec K 15) (j : Vec K 6) (t : K) :
    let a' := pad 47 a
    let y := plus 1 6 j (t,PUnit.unit)
    replay 22 (trueRhs 47 a' p + trueRhs 47 a' q)
      (streamed (panelRows a') (lows p q) (highs 47 p q) x y)
      (plus 7 15 x y) =
      direct a' x j t * (atParent 47 p x j t + atParent 47 q x j t) :=
  Eq.trans (replay_same a p q x (plus 1 6 j (t,PUnit.unit)) _) (public_decision a p q x j t)

#print axioms replay_same
#print axioms projected_decision
#print axioms chi_split
#print axioms parent_terms
#print axioms separated
#print axioms monetary_tape
#print axioms monetary_output
#print axioms monetary_weight
end Setup.Stream
