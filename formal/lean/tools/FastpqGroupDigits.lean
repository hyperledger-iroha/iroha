import FastpqGroupBuild

/-! Graviola scans the signed digits from the top down. The signature
equation scans scalar bits from the bottom up. The two schedules agree
in any commutative group. This proof uses the actual scalar slots and
the table recurrence, and tracks both signed coefficients at every turn. -/
namespace Fastpq.Security.GroupDigits
open GroupLookup (Stack index negative)
open GroupRecode (Stream digit loop rebuild signed)
open SignatureInput (order)
set_option maxRecDepth 8192
set_option maxHeartbeats 900000

variable {A : Type}

structure Laws (zero : A) (add : A → A → A) (neg : A → A) : Prop where
  assoc : ∀ x y z, add (add x y) z = add x (add y z)
  comm : ∀ x y, add x y = add y x
  left : ∀ x, add zero x = x
  cancel : ∀ x, add x (neg x) = zero

def times (zero : A) (add : A → A → A) (p : A) : Nat → A
  | 0 => zero
  | n+1 => add p (times zero add p n)

def integer (zero : A) (add : A → A → A) (neg : A → A) (p : A) (n : Int) :=
  add (times zero add p n.toNat) (neg (times zero add p (-n).toNat))

/-- The branch and argument order of SignatureInput.scaleBits. -/
def scaleBits (add : A → A → A) : Nat → Nat → A → A → A
  | 0,_,_,acc => acc
  | n+1,s,p,acc => scaleBits add n (s/2) (add p p) (if s%2 = 1 then add acc p else acc)

def scale (zero : A) (add : A → A → A) (s : Nat) (p : A) := scaleBits add 253 s p zero

def double (add : A → A → A) (x : A) := add x x

def four (add : A → A → A) (p : A) :=
  let f := double add
  f (f (f (f p)))

def table (zero : A) (add : A → A → A) (p : A) (k : Nat) :=
  if k = 0 then zero else GroupBuild.sequence (double add) add p (k-1)

def sign (neg : A → A) (flip : Bool) (p : A) := if flip then neg p else p

def variablePoint (zero : A) (add : A → A → A) (neg : A → A) (s : Stack) (p : A) (i : Nat) :=
  let d := digit s false i
  sign neg (negative (loop i) d) (table zero add p (index (loop i) d))

def fixedPoint (zero : A) (add : A → A → A) (neg : A → A) (s : Stack) (b : A) (i : Nat) :=
  let d := digit s true i
  sign neg (negative (loop i) d) (scale zero add (index (loop i) d) b)

def summand (zero : A) (add : A → A → A) (neg : A → A) (s : Stack) (p b : A) (i : Nat) :=
  add (variablePoint zero add neg s p i) (fixedPoint zero add neg s b i)

/-- Same initialization, doubling count, entry order and digit positions
as GroupWindows.acc. -/
def acc (zero : A) (add : A → A → A) (neg : A → A) (s : Stack) (p b : A) : Nat → A
  | 0 => summand zero add neg s p b 63
  | n+1 => add (four add (acc zero add neg s p b n)) (summand zero add neg s p b (62-n))

variable {zero : A} {add : A → A → A} {neg : A → A}

private theorem right (h : Laws zero add neg) (x : A) : add x zero = x :=
  (h.comm ..).trans (h.left x)

private theorem regroup (h : Laws zero add neg) (x y u v : A) :
    add (add x y) (add u v) = add (add x u) (add y v) := by
  rw [h.assoc,← h.assoc y,h.comm y u,h.assoc u,← h.assoc]

private theorem remove (h : Laws zero add neg) {x y z : A}
    (eq : add x z = add y z) : x = y := by
  have t := congrArg (fun u => add u (neg z)) eq
  simpa only [h.assoc,h.cancel,right h] using t

private theorem neg_zero (h : Laws zero add neg) : neg zero = zero :=
  (h.left _).symm.trans (h.cancel zero)

private theorem neg_add (h : Laws zero add neg) (x y : A) :
    neg (add x y) = add (neg x) (neg y) := by
  apply remove h (z := add x y)
  rw [h.comm,h.cancel,h.comm (add (neg x) _),regroup h,h.cancel,h.cancel,h.left]

theorem sum (h : Laws zero add neg) (p : A) (m n : Nat) :
    times zero add p (m+n) = add (times zero add p m) (times zero add p n) := by
  induction m with
  | zero => rw [Nat.zero_add,times,h.left]
  | succ m ih => rw [Nat.succ_add,times,times,ih,h.assoc]

/-- A coefficient can be written as a difference of any two counts.
Adding the same number of positive and negative copies cancels. -/
theorem difference (h : Laws zero add neg) (p : A) (n : Int) (u v : Nat)
    (e : n = (u : Int) - v) :
    integer zero add neg p n = add (times zero add p u) (neg (times zero add p v)) := by
  let f := times zero add p
  have restore (a b c : A) : add (add a (neg b)) (add b c) = add a c := by
    rw [h.assoc,← h.assoc (neg b),h.comm (neg b),h.cancel,h.left]
  apply remove h (z := add (f (-n).toNat) (f v))
  change add (add (f n.toNat) (neg (f (-n).toNat))) _ = add (add (f u) (neg (f v))) _
  rw [restore,h.comm (f (-n).toNat) (f v),restore]
  exact (sum h p n.toNat v).symm.trans
    ((congrArg f (show n.toNat+v = u+(-n).toNat by omega)).trans (sum h p _ _))

theorem natural (h : Laws zero add neg) (p : A) (n : Nat) :
    integer zero add neg p n = times zero add p n := by
  rw [difference h _ _ n 0 (by omega),times,neg_zero h,right h]

theorem signed_sum (h : Laws zero add neg) (p : A) (m n : Int) :
    integer zero add neg p (m+n) =
      add (integer zero add neg p m) (integer zero add neg p n) := by
  rw [difference h _ _ (m.toNat+n.toNat) ((-m).toNat+(-n).toNat) (by omega),
    sum h,sum h,neg_add h,regroup h]
  rfl

theorem signed_times (h : Laws zero add neg) (p : A) (flip : Bool) (k : Nat) :
    sign neg flip (times zero add p k) =
      integer zero add neg p (if flip then -(k : Int) else k) := by
  cases flip
  · exact (natural h p k).symm
  · simp only [sign,↓reduceIte]
    rw [difference h _ _ 0 k (by omega),times,h.left]

private theorem copies (h : Laws zero add neg) (p : A) (n : Nat) :
    times zero add (add p p) n = times zero add p (n+n) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [times,ih,show n.succ+n.succ = (n+n).succ.succ by omega,times,times,h.assoc]

theorem binary (h : Laws zero add neg) (n s : Nat) (p a : A) (limit : s < 2^n) :
    scaleBits add n s p a = add a (times zero add p s) := by
  induction n generalizing s p a with
  | zero =>
    rw [Nat.pow_zero] at limit
    rw [scaleBits,show s = 0 by omega,times,right h]
  | succ n ih =>
    rw [Nat.pow_succ] at limit
    rw [scaleBits,ih _ _ _ (by omega),copies h]
    split
    · rw [h.assoc,← times.eq_2 zero add p,show (s/2+s/2).succ = s by omega]
    · rw [show s/2+s/2 = s by omega]

theorem scale_eq (h : Laws zero add neg) (s : Nat) (p : A) (limit : s < 2^253) :
    scale zero add s p = times zero add p s := by
  rw [scale,binary h _ _ _ _ limit,h.left]

theorem sequence (h : Laws zero add neg) (p : A) (i : Nat) :
    GroupBuild.sequence (double add) add p i = times zero add p (i+1) := by
  induction i using Nat.strongRecOn with
  | ind i ih =>
    cases i with
    | zero => rw [GroupBuild.sequence,times,times,right h]
    | succ j =>
      rw [GroupBuild.sequence.eq_2]
      split
      · rw [ih (j/2) (by omega),double,← sum h,
          show j/2+1+(j/2+1) = j.succ+1 by omega]
      · rw [ih j (by omega)]; rfl

theorem table_eq (h : Laws zero add neg) (p : A) (k : Nat) :
    table zero add p k = times zero add p k := by
  cases k
  · rfl
  · simp only [table,Nat.succ_ne_zero,↓reduceIte,sequence h,Nat.succ_sub_one]

theorem variable_eq (h : Laws zero add neg) (s : Stack) (p : A) (i : Nat) :
    variablePoint zero add neg s p i =
      integer zero add neg p (signed i (digit s false i)) := by
  simp only [variablePoint,table_eq h,signed_times h,signed]

theorem fixed_eq (h : Laws zero add neg) (s : Stack) (b : A) (i : Nat)
    (ok : GroupLookup.Valid (loop i) (digit s true i)) :
    fixedPoint zero add neg s b i =
      integer zero add neg b (signed i (digit s true i)) := by
  have small := Nat.lt_trans (GroupLookup.magnitude _ _ ok) (by decide : 9 < 2^253)
  simp only [fixedPoint,scale_eq h _ _ small,signed_times h,signed]

theorem four_eq (h : Laws zero add neg) (p b : A) (m n : Int) :
    four add (add (integer zero add neg p m) (integer zero add neg b n)) =
      add (integer zero add neg p (16*m)) (integer zero add neg b (16*n)) := by
  have step (u v : Int) :
      double add (add (integer zero add neg p u) (integer zero add neg b v)) =
        add (integer zero add neg p (u+u)) (integer zero add neg b (v+v)) := by
    rw [double,regroup h,← signed_sum h,← signed_sum h]
  simp only [four,step]
  congr 2 <;> omega

/-- After n lower windows the two coefficients are exactly the signed
prefixes of the challenge and signature scalar streams. -/
theorem prefixes (h : Laws zero add neg) (s : Stack) (p b : A) (t : Nat)
    (st : Stream s true t) (n : Nat) (hn : n ≤ 63) :
    acc zero add neg s p b n =
      add (integer zero add neg p (rebuild (digit s false) n))
        (integer zero add neg b (rebuild (digit s true) n)) := by
  induction n with
  | zero =>
    simp only [acc,summand,variable_eq h,fixed_eq h _ _ _ (st.2 63 (by decide)),rebuild]
  | succ n ih =>
    rw [acc,ih (by omega),four_eq h]
    simp only [summand,variable_eq h,fixed_eq h _ _ _ (st.2 (62-n) (by omega)),rebuild]
    rw [regroup h,← signed_sum h,← signed_sum h]

theorem total (h : Laws zero add neg) (s : Stack) (p b : A) (k t : Nat)
    (sk : Stream s false k) (st : Stream s true t) :
    acc zero add neg s p b 63 = add (times zero add p k) (times zero add b t) := by
  rw [prefixes h s p b t st 63 (by decide),sk.1,st.1,natural h,natural h]

theorem equivalent (h : Laws zero add neg) (s : Stack) (p b : A) (k t : Nat)
    (hk : k < order) (ht : t < order) (sk : Stream s false k) (st : Stream s true t) :
    acc zero add neg s p b 63 = add (scale zero add k p) (scale zero add t b) := by
  have limit : order < 2^253 := by decide
  rw [scale_eq h _ _ (Nat.lt_trans hk limit),scale_eq h _ _ (Nat.lt_trans ht limit)]
  exact total h s p b k t sk st

/-- The actual bias, spills, digit reads and signed reconstruction establish
both stream premises for any two canonical scalar arguments. -/
theorem packed (h : Laws zero add neg) (s : Stack) (p b : A) (k t : Nat)
    (hk : k < order) (ht : t < order) :
    acc zero add neg (GroupRecode.packed s k t) p b 63 =
      add (scale zero add k p) (scale zero add t b) :=
  equivalent h _ _ _ _ _ hk ht (GroupRecode.stream s k t hk ht false)
    (GroupRecode.stream s k t hk ht true)

/-- A relation permits many projective representatives of one group element.
Preservation by addition suffices for both the binary loop and table builder. -/
theorem binary_map (add : A → A → A) (R : SignatureInput.Point → A → Prop)
    (plus : ∀ p q a b, R p a → R q b → R (SignatureInput.add p q) (add a b))
    (n s : Nat) {p q : SignatureInput.Point} {a b : A} (hp : R p a) (hq : R q b) :
    R (SignatureInput.scaleBits n s p q) (scaleBits add n s a b) := by
  induction n generalizing s p q a b with
  | zero => exact hq
  | succ n ih =>
    rw [SignatureInput.scaleBits,scaleBits]
    apply ih _ (plus _ _ _ _ hp hp)
    split
    · exact plus _ _ _ _ hq hp
    · exact hq

theorem scale_map (zero : A) (add : A → A → A) (R : SignatureInput.Point → A → Prop)
    (unit : R (SignatureInput.affine 0 1) zero)
    (plus : ∀ p q a b, R p a → R q b → R (SignatureInput.add p q) (add a b))
    (s : Nat) {p : SignatureInput.Point} {a : A} (hp : R p a) :
    R (SignatureInput.scale s p) (scale zero add s a) :=
  binary_map add R plus 253 s hp unit

theorem sequence_map (add : A → A → A) (R : SignatureInput.Point → A → Prop)
    (plus : ∀ p q a b, R p a → R q b → R (SignatureInput.add p q) (add a b))
    (i : Nat) {p : SignatureInput.Point} {a : A} (hp : R p a) :
    R (GroupBuild.reference p i) (GroupBuild.sequence (double add) add a i) := by
  unfold GroupBuild.reference
  induction i using Nat.strongRecOn with
  | ind i ih =>
    cases i with
    | zero => rw [GroupBuild.sequence,GroupBuild.sequence]; exact hp
    | succ j =>
      rw [GroupBuild.sequence.eq_2,GroupBuild.sequence.eq_2]
      split
      · have prev := ih (j/2) (by omega)
        exact plus _ _ _ _ prev prev
      · exact plus _ _ _ _ hp (ih j (by omega))

def Checked : Prop :=
  ∀ {A : Type} {zero : A} {add : A → A → A} {neg : A → A}, Laws zero add neg →
  (∀ n s p a, s < 2^n →
    scaleBits add n s p a = add a (times zero add p s)) ∧
  (∀ p k, table zero add p k = times zero add p k) ∧
  (∀ s p b k t, Stream s false k → Stream s true t →
    acc zero add neg s p b 63 = add (times zero add p k) (times zero add b t)) ∧
  (∀ s p b k t, k < order → t < order → Stream s false k → Stream s true t →
    acc zero add neg s p b 63 = add (scale zero add k p) (scale zero add t b)) ∧
  (∀ s p b k t, k < order → t < order →
    acc zero add neg (GroupRecode.packed s k t) p b 63 =
      add (scale zero add k p) (scale zero add t b))

theorem checked : Checked := by
  intro A zero add neg h
  exact ⟨binary h,table_eq h,total h,equivalent h,packed h⟩

end Fastpq.Security.GroupDigits
