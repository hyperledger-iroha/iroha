import Kotodama.Semantics

/-!
# Polynomial arithmetic is right
-/

namespace Kotodama

/-! ## Integers -/

theorem isub_eq (m n : Nat) : isub m n = (m : Int) - (n : Int) := by
  unfold isub
  cases h : Nat.ble n m with
  | true =>
    have := Nat.le_of_ble_eq_true h
    show Int.ofNat (m - n) = _
    simp only [Int.ofNat_eq_natCast]
    omega
  | false =>
    have : ¬ n ≤ m := fun hh => by simp [Nat.ble_eq_true_of_le hh] at h
    show Int.negSucc (n - (m + 1)) = _
    rw [Int.negSucc_eq]
    omega

theorem inegNat_eq (n : Nat) : inegNat n = -(n : Int) := by
  rw [inegNat, isub_eq]; simp

theorem iadd_eq (a b : Int) : iadd a b = a + b := by
  cases a with
  | ofNat m =>
    cases b with
    | ofNat n => rfl
    | negSucc n => show isub m (n + 1) = _; rw [isub_eq, Int.negSucc_eq]; simp; omega
  | negSucc m =>
    cases b with
    | ofNat n => show isub n (m + 1) = _; rw [isub_eq, Int.negSucc_eq]; simp; omega
    | negSucc n => show Int.negSucc (m + n + 1) = _; simp only [Int.negSucc_eq]; omega

theorem imul_eq (a b : Int) : imul a b = a * b := by
  cases a with
  | ofNat m =>
    cases b with
    | ofNat n => rfl
    | negSucc n =>
      show inegNat (m * (n + 1)) = _
      rw [inegNat_eq, Int.negSucc_eq]
      simp [Int.mul_neg]
  | negSucc m =>
    cases b with
    | ofNat n =>
      show inegNat ((m + 1) * n) = _
      rw [inegNat_eq, Int.negSucc_eq]
      simp [Int.neg_mul]
    | negSucc n =>
      show Int.ofNat ((m + 1) * (n + 1)) = _
      simp only [Int.negSucc_eq, Int.neg_mul_neg]
      simp

theorem ineg_eq (a : Int) : ineg a = -a := by
  cases a with
  | ofNat m => show inegNat m = _; rw [inegNat_eq]; simp
  | negSucc m => show Int.ofNat (m + 1) = _; simp [Int.negSucc_eq]

theorem isZero_iff (c : Int) : isZero c = true ↔ c = 0 := by
  cases c with
  | ofNat n => show Nat.beq n 0 = true ↔ _; simp
  | negSucc n => show false = true ↔ _; simp

theorem isNonneg_iff (c : Int) : isNonneg c = true ↔ 0 ≤ c := by
  cases c with
  | ofNat n => show true = true ↔ _; simp
  | negSucc n => show false = true ↔ _; simp only [Int.negSucc_eq]; simp

theorem isPos_iff (c : Int) : isPos c = true ↔ 0 < c := by
  cases c with
  | ofNat n => show Nat.ble 1 n = true ↔ _; simp; omega
  | negSucc n => show false = true ↔ _; simp only [Int.negSucc_eq]; simp; omega

theorem iabs_eq (c : Int) : iabs c = c.natAbs := by
  cases c with
  | ofNat n => show n = _; simp
  | negSucc n => show n + 1 = _; simp [Int.natAbs_negSucc]

/-! ## Booleans -/

theorem ite_and {b x : Bool} : @Bool.rec (fun _ => Bool) false x b = true ↔ b = true ∧ x = true := by
  cases b <;> simp

theorem ite_or {b x : Bool} : @Bool.rec (fun _ => Bool) x true b = true ↔ b = true ∨ x = true := by
  cases b <;> simp

theorem cond_and {b x : Bool} : (bif b then x else false) = true ↔ b = true ∧ x = true := by
  cases b <;> simp

theorem beq_iff {a b : Nat} : Nat.beq a b = true ↔ a = b := by
  simp

theorem ble_iff {a b : Nat} : Nat.ble a b = true ↔ a ≤ b := by
  simp

theorem blt_iff {a b : Nat} : Nat.blt a b = true ↔ a < b := by
  simp [Nat.blt]; omega

theorem allB_iff {α : Type} (p : α → Bool) (as : List α) :
    allB p as = true ↔ ∀ a ∈ as, p a = true := by
  induction as with
  | nil => exact ⟨fun _ => by simp, fun _ => rfl⟩
  | cons a as ih =>
    show @Bool.rec (fun _ => Bool) false (allB p as) (p a) = true ↔ _
    rw [ite_and, ih]; simp

theorem anyB_iff {α : Type} (p : α → Bool) (as : List α) :
    anyB p as = true ↔ ∃ a ∈ as, p a = true := by
  induction as with
  | nil => exact ⟨fun h => by exact absurd h Bool.false_ne_true, fun h => by simp at h⟩
  | cons a as ih =>
    show @Bool.rec (fun _ => Bool) (anyB p as) true (p a) = true ↔ _
    rw [ite_or, ih]; simp

theorem force_eq (n : Nat) (k : Nat → Bool) : force n k = k n := by
  cases n <;> rfl

theorem eqNats_eq {as bs : List Nat} (h : eqNats as bs = true) : as = bs := by
  induction as generalizing bs with
  | nil => cases bs with
    | nil => rfl
    | cons b bs => simp [eqNats] at h
  | cons a as ih => cases bs with
    | nil => simp [eqNats] at h
    | cons b bs =>
      rw [eqNats, cond_and] at h
      rw [beq_iff.1 h.1, ih h.2]

/-! ## Bit sets -/

theorem mem_eq (s i : Nat) : mem s i = s.testBit i := by
  show Nat.beq ((s >>> i) &&& 1) 1 = s.testBit i
  rw [Nat.testBit, Nat.and_comm]
  have h : 1 &&& (s >>> i) = (s >>> i) % 2 := Nat.one_and_eq_mod_two _
  rw [h]
  rcases Nat.mod_two_eq_zero_or_one (s >>> i) with h | h <;> rw [h] <;> rfl

theorem mem_insert (s a i : Nat) : mem (insert s a) i = true ↔ mem s i = true ∨ i = a := by
  simp only [mem_eq]
  show (s ||| 1 <<< a).testBit i = true ↔ _
  rw [Nat.testBit_or, Nat.one_shiftLeft, Nat.testBit_two_pow]
  simp
  constructor <;> (rintro (h | h) <;> simp [h])

theorem has_put (s a i : Nat) : has (put s a) i = true ↔ has s i = true ∨ i = a := by
  simp only [has, mem_eq]
  show ((s ||| 1 <<< (a + 64)) ^^^ ((a + 1) * 11400714819323198485 % 18446744073709551616)).testBit
    (i + 64) = true ↔ s.testBit (i + 64) = true ∨ i = a
  have hlow : ((a + 1) * 11400714819323198485 % 18446744073709551616).testBit (i + 64) = false := by
    apply Nat.testBit_lt_two_pow
    refine Nat.lt_of_lt_of_le (Nat.mod_lt _ (by decide)) ?_
    rw [Nat.pow_add, Nat.mul_comm]
    exact Nat.le_mul_of_pos_right (2 ^ 64) (Nat.two_pow_pos i)
  rw [Nat.testBit_xor, hlow, Nat.testBit_or, Nat.one_shiftLeft, Nat.testBit_two_pow]
  simp
  constructor <;> (rintro (h | h) <;> simp [h])

theorem mem_zero (i : Nat) : mem 0 i = false := by simp [mem_eq]

theorem mem_mask (as : List Nat) (i : Nat) : mem (mask as) i = true ↔ i ∈ as := by
  induction as with
  | nil => show mem 0 i = true ↔ _; simp [mem_zero]
  | cons a as ih =>
    show mem (insert (mask as) a) i = true ↔ _
    rw [mem_insert, ih]; simp
    constructor <;> (rintro (h | h) <;> simp [h])

theorem mem_lor (a b i : Nat) : mem (Nat.lor a b) i = true ↔ mem a i = true ∨ mem b i = true := by
  simp only [mem_eq]
  show (a ||| b).testBit i = true ↔ _
  simp

theorem mem_land (a b i : Nat) : mem (Nat.land a b) i = true ↔ mem a i = true ∧ mem b i = true := by
  simp only [mem_eq]
  show (a &&& b).testBit i = true ↔ _
  simp

theorem subset_mem {a b i : Nat} (h : subset a b = true) (hi : mem a i = true) : mem b i = true := by
  rw [subset, beq_iff] at h
  rw [← h, mem_lor]; exact .inl hi

theorem has_zero (i : Nat) : has 0 i = false := mem_zero _

/-! ## Rationals -/

namespace Q

theorem pos_of_nat (n : Nat) : (0 : Rat) < (n : Rat) + 1 := by
  have : (0 : Rat) ≤ (n : Rat) := Rat.natCast_nonneg
  grind

theorem mul_nonpos_left {a x : Rat} (ha : 0 < a) : a * x ≤ 0 ↔ x ≤ 0 := by
  constructor
  · intro h
    refine Rat.le_of_mul_le_mul_left (c := a) ?_ ha
    rw [Rat.mul_zero]; exact h
  · intro h
    have := Rat.mul_le_mul_of_nonneg_left h (Rat.le_of_lt ha)
    rwa [Rat.mul_zero] at this

theorem mul_neg_left {a x : Rat} (ha : 0 < a) : a * x < 0 ↔ x < 0 := by
  rw [Rat.mul_neg_iff_of_pos_left ha]

theorem mul_eq_zero_left {a x : Rat} (ha : 0 < a) : a * x = 0 ↔ x = 0 := by
  rw [Rat.mul_eq_zero]
  constructor
  · rintro (h | h)
    · rw [h] at ha; exact absurd ha Rat.lt_irrefl
    · exact h
  · exact .inr

theorem natCast_pos {n : Nat} (h : 1 ≤ n) : (0 : Rat) < (n : Rat) :=
  Rat.natCast_pos.2 h

end Q

/-! ## Integers among the rationals -/

namespace IsInt

theorem int (z : Int) : IsInt (z : Rat) := ⟨z, rfl⟩

theorem zero : IsInt 0 := ⟨0, rfl⟩

theorem add {a b : Rat} (ha : IsInt a) (hb : IsInt b) : IsInt (a + b) := by
  obtain ⟨x, rfl⟩ := ha
  obtain ⟨y, rfl⟩ := hb
  exact ⟨x + y, by push_cast; rfl⟩

theorem neg {a : Rat} (ha : IsInt a) : IsInt (-a) := by
  obtain ⟨x, rfl⟩ := ha
  exact ⟨-x, by push_cast; rfl⟩

theorem sub {a b : Rat} (ha : IsInt a) (hb : IsInt b) : IsInt (a - b) := by
  rw [Rat.sub_eq_add_neg]; exact ha.add hb.neg

theorem mul {a b : Rat} (ha : IsInt a) (hb : IsInt b) : IsInt (a * b) := by
  obtain ⟨x, rfl⟩ := ha
  obtain ⟨y, rfl⟩ := hb
  exact ⟨x * y, by push_cast; rfl⟩

end IsInt

/-! ## Monomials -/

theorem cmpMono_eq {m n : List Nat} (h : cmpMono m n = .eq) : m = n := by
  induction m generalizing n with
  | nil => cases n with
    | nil => rfl
    | cons b bs => exact absurd h (by intro h; cases h)
  | cons a as ih => cases n with
    | nil => exact absurd h (by intro h; cases h)
    | cons b bs =>
      have h' : @Bool.rec (fun _ => Ordering)
          (@Bool.rec (fun _ => Ordering) .gt .lt (Nat.ble a b)) (cmpMono as bs) (Nat.beq a b)
          = .eq := h
      cases hb : Nat.beq a b with
      | true =>
        rw [hb] at h'
        rw [beq_iff.1 hb, ih h']
      | false =>
        rw [hb] at h'
        cases hl : Nat.ble a b <;> rw [hl] at h' <;> exact absurd h' (by intro h; cases h)

theorem evalMono_ins (v : Nat → Rat) (a : Nat) (as : List Nat) :
    evalMono v (insMono a as) = v a * evalMono v as := by
  induction as with
  | nil => rfl
  | cons b bs ih =>
    show evalMono v (@Bool.rec (fun _ => List Nat) (b :: insMono a bs) (a :: b :: bs) (Nat.ble a b)) = _
    cases Nat.ble a b with
    | true => rfl
    | false => show v b * evalMono v (insMono a bs) = v a * (v b * evalMono v bs); rw [ih]; grind

theorem evalMono_mul (v : Nat → Rat) (m n : List Nat) :
    evalMono v (mulMono m n) = evalMono v m * evalMono v n := by
  induction m with
  | nil => show evalMono v n = 1 * evalMono v n; grind
  | cons a as ih =>
    show evalMono v (insMono a (mulMono as n)) = v a * evalMono v as * evalMono v n
    rw [evalMono_ins, ih]; grind

theorem evalMono_int {v : Nat → Rat} {m : List Nat} (h : ∀ t ∈ m, IsInt (v t)) :
    IsInt (evalMono v m) := by
  induction m with
  | nil => exact ⟨1, rfl⟩
  | cons a as ih =>
    exact (h a (by simp)).mul (ih fun t ht => h t (by simp [ht]))

theorem evalMono_congr {v w : Nat → Rat} {m : List Nat} (h : ∀ t ∈ m, v t = w t) :
    evalMono v m = evalMono w m := by
  induction m with
  | nil => rfl
  | cons a as ih =>
    show v a * evalMono v as = w a * evalMono w as
    rw [h a (by simp), ih fun t ht => h t (by simp [ht])]

/-! ## Polynomials -/

namespace IPoly

theorem eval_addConst (v : Nat → Rat) (k : Int) (p : IPoly) :
    (p.addConst k).eval v = (k : Rat) + p.eval v := by
  induction p with
  | const c => show ((iadd k c : Int) : Rat) = (k : Rat) + (c : Rat); rw [iadd_eq]; push_cast; rfl
  | cons c m r ih =>
    show (c : Rat) * evalMono v m + (r.addConst k).eval v = k + (c * evalMono v m + r.eval v)
    rw [ih]; grind

theorem eval_addMono (v : Nat → Rat) (c : Int) (m : List Nat) (add : IPoly → IPoly) (x : Rat)
    (h : ∀ q, (add q).eval v = x + q.eval v) (q : IPoly) :
    (addMono c m add q).eval v = (c : Rat) * evalMono v m + x + q.eval v := by
  induction q with
  | const k =>
    show (c : Rat) * evalMono v m + (add (.const k)).eval v = _
    rw [h]; grind
  | cons d n s ih =>
    show (@Ordering.rec (fun _ => IPoly) (.cons c m (add (.cons d n s)))
      (.cons (iadd c d) m (add s)) (.cons d n (addMono c m add s)) (cmpMono m n)).eval v = _
    cases hc : cmpMono m n with
    | lt =>
      show (c : Rat) * evalMono v m + (add (.cons d n s)).eval v = _
      rw [h]; grind
    | eq =>
      show ((iadd c d : Int) : Rat) * evalMono v m + (add s).eval v = _
      rw [h, iadd_eq, cmpMono_eq hc]
      show _ = (c : Rat) * evalMono v n + x + (d * evalMono v n + s.eval v)
      push_cast; grind
    | gt =>
      show (d : Rat) * evalMono v n + (addMono c m add s).eval v = _
      rw [ih]
      show _ = (c : Rat) * evalMono v m + x + (d * evalMono v n + s.eval v)
      grind

theorem eval_add (v : Nat → Rat) (p q : IPoly) : (p.add q).eval v = p.eval v + q.eval v := by
  induction p generalizing q with
  | const k => exact eval_addConst v k q
  | cons c m r ih => exact eval_addMono v c m r.add (r.eval v) ih q

theorem eval_smul (v : Nat → Rat) (k : Int) (p : IPoly) :
    (p.smul k).eval v = (k : Rat) * p.eval v := by
  induction p with
  | const c => show ((imul k c : Int) : Rat) = (k : Rat) * (c : Rat); rw [imul_eq]; push_cast; rfl
  | cons c m r ih =>
    show ((imul k c : Int) : Rat) * evalMono v m + (r.smul k).eval v
      = k * (c * evalMono v m + r.eval v)
    rw [ih, imul_eq]; push_cast; grind

theorem eval_neg (v : Nat → Rat) (p : IPoly) : p.neg.eval v = - p.eval v := by
  induction p with
  | const c => show ((ineg c : Int) : Rat) = -(c : Rat); rw [ineg_eq]; push_cast; rfl
  | cons c m r ih =>
    show ((ineg c : Int) : Rat) * evalMono v m + r.neg.eval v = -(c * evalMono v m + r.eval v)
    rw [ih, ineg_eq]; push_cast; grind

theorem eval_mulTerm (v : Nat → Rat) (c : Int) (m : List Nat) (p : IPoly) :
    (p.mulTerm c m).eval v = (c : Rat) * evalMono v m * p.eval v := by
  induction p with
  | const k =>
    show ((imul c k : Int) : Rat) * evalMono v m + ((0 : Int) : Rat) = c * evalMono v m * (k : Rat)
    rw [imul_eq]; push_cast; grind
  | cons d n s ih =>
    show (IPoly.add (.cons (imul c d) (mulMono m n) (.const 0)) (s.mulTerm c m)).eval v = _
    rw [eval_add, ih]
    show ((imul c d : Int) : Rat) * evalMono v (mulMono m n) + ((0 : Int) : Rat) + _
      = c * evalMono v m * (d * evalMono v n + s.eval v)
    rw [imul_eq, evalMono_mul]; push_cast; grind

theorem eval_mul (v : Nat → Rat) (p q : IPoly) : (p.mul q).eval v = p.eval v * q.eval v := by
  induction p with
  | const k => exact eval_smul v k q
  | cons c m r ih =>
    show ((q.mulTerm c m).add (r.mul q)).eval v = (c * evalMono v m + r.eval v) * q.eval v
    rw [eval_add, eval_mulTerm, ih]; grind

theorem eval_asConst (v : Nat → Rat) {p : IPoly} {k : Int} (h : p.asConst = some k) :
    p.eval v = (k : Rat) := by
  induction p with
  | const c => cases h; rfl
  | cons c m r ih =>
    have h' : @Bool.rec (fun _ => Option Int) none r.asConst (isZero c) = some k := h
    cases hc : isZero c with
    | true =>
      rw [hc] at h'
      show (c : Rat) * evalMono v m + r.eval v = k
      rw [ih h', (isZero_iff c).1 hc]; push_cast; grind
    | false => rw [hc] at h'; cases h'

theorem eval_isNull (v : Nat → Rat) {p : IPoly} (h : p.isNull = true) : p.eval v = 0 := by
  induction p with
  | const c => show (c : Rat) = 0; rw [(isZero_iff c).1 h]; rfl
  | cons c m r ih =>
    have h' : @Bool.rec (fun _ => Bool) false r.isNull (isZero c) = true := h
    rw [ite_and] at h'
    show (c : Rat) * evalMono v m + r.eval v = 0
    rw [ih h'.2, (isZero_iff c).1 h'.1]; push_cast; grind

theorem eval_term (v : Nat → Rat) (i : Nat) : (IPoly.term i).eval v = v i := by
  show ((1 : Int) : Rat) * (v i * 1) + ((0 : Int) : Rat) = v i
  push_cast; grind

theorem eval_int {v : Nat → Rat} {s : Nat} (hs : ∀ i, mem s i = true → IsInt (v i)) {p : IPoly}
    (h : p.allIn s = true) : IsInt (p.eval v) := by
  induction p with
  | const c => exact .int c
  | cons c m r ih =>
    have h' : @Bool.rec (fun _ => Bool) false (r.allIn s) (allB (mem s) m) = true := h
    rw [ite_and, allB_iff] at h'
    exact ((IsInt.int c).mul (evalMono_int fun t ht => hs t (h'.1 t ht))).add (ih h'.2)

/-- The value is the constant plus a multiple of the common divisor. -/
theorem eval_gcd {v : Nat → Rat} {s : Nat} (hs : ∀ i, mem s i = true → IsInt (v i)) {p : IPoly}
    (h : p.allIn s = true) : ∃ z : Int, p.eval v = ((p.gcd : Int) * z + p.cst : Int) := by
  induction p with
  | const c => exact ⟨0, by show (c : Rat) = (((0 : Nat) : Int) * 0 + c : Int); simp⟩
  | cons c m r ih =>
    have h' : @Bool.rec (fun _ => Bool) false (r.allIn s) (allB (mem s) m) = true := h
    rw [ite_and, allB_iff] at h'
    obtain ⟨z, hz⟩ := ih h'.2
    obtain ⟨y, hy⟩ := evalMono_int fun t ht => hs t (h'.1 t ht)
    have d1 : ((Nat.gcd (iabs c) r.gcd : Nat) : Int) ∣ c := by
      rw [iabs_eq, Int.ofNat_dvd_left]; exact Nat.gcd_dvd_left _ _
    have d2 : ((Nat.gcd (iabs c) r.gcd : Nat) : Int) ∣ (r.gcd : Int) :=
      Int.natCast_dvd_natCast.2 (Nat.gcd_dvd_right _ _)
    obtain ⟨a, ha⟩ := d1
    obtain ⟨b, hb⟩ := d2
    refine ⟨a * y + b * z, ?_⟩
    show (c : Rat) * evalMono v m + r.eval v
      = ((((Nat.gcd (iabs c) r.gcd : Nat) : Int) * (a * y + b * z) + r.cst : Int) : Rat)
    rw [hz, hy, ← Rat.intCast_mul, ← Rat.intCast_add]
    congr 1
    generalize ((Nat.gcd (iabs c) r.gcd : Nat) : Int) = g at ha hb
    rw [ha, hb]
    grind

theorem eval_congr {v w : Nat → Rat} (p : IPoly)
    (h : ∀ i, v i = w i) : p.eval v = p.eval w := by
  rw [show v = w from funext h]

end IPoly

namespace Poly

theorem eval_term (v : Nat → Rat) (i : Nat) : (Poly.term i).eval v = v i := by
  show (IPoly.term i).eval v / (((0 : Nat) : Rat) + 1) = v i
  rw [IPoly.eval_term]
  rw [Rat.div_def]
  push_cast
  grind

theorem eval_zero (v : Nat → Rat) : Poly.zero.eval v = 0 := by
  show ((0 : Int) : Rat) / _ = 0
  rw [Rat.div_def]; push_cast; grind

theorem num_eq (v : Nat → Rat) (p : Poly) : p.num.eval v = ((p.dm : Rat) + 1) * p.eval v := by
  have h := Q.pos_of_nat p.dm
  have h' : (p.dm : Rat) + 1 ≠ 0 := by grind
  rw [Poly.eval, Rat.mul_comm, Rat.div_mul_cancel h']

theorem eval_of_num {v : Nat → Rat} {p : Poly} {x : Rat}
    (h : p.num.eval v = ((p.dm : Rat) + 1) * x) : p.eval v = x := by
  have hp := Q.pos_of_nat p.dm
  have h' : (p.dm : Rat) + 1 ≠ 0 := by grind
  rw [num_eq] at h
  have := congrArg (fun y => ((p.dm : Rat) + 1)⁻¹ * y) h
  simp only [← Rat.mul_assoc, Rat.inv_mul_cancel _ h', Rat.one_mul] at this
  exact this

/-- The difference is a positive multiple of the difference of values. -/
theorem eval_diff (v : Nat → Rat) (p q : Poly) :
    ∃ k : Rat, 0 < k ∧ (p.diff q).eval v = k * (p.eval v - q.eval v) := by
  unfold diff
  have hp := Q.pos_of_nat p.dm
  have hq := Q.pos_of_nat q.dm
  cases h : Nat.beq p.dm q.dm with
  | true =>
    refine ⟨(p.dm : Rat) + 1, hp, ?_⟩
    show (p.num.add q.num.neg).eval v = _
    rw [IPoly.eval_add, IPoly.eval_neg, num_eq, num_eq, beq_iff.1 h]; grind
  | false =>
    refine ⟨((p.dm : Rat) + 1) * ((q.dm : Rat) + 1), Rat.mul_pos hp hq, ?_⟩
    show ((p.num.smul (Int.ofNat (q.dm + 1))).add (q.num.smul (Int.negSucc p.dm))).eval v = _
    rw [IPoly.eval_add, IPoly.eval_smul, IPoly.eval_smul, num_eq, num_eq, Int.negSucc_eq]
    simp only [Int.ofNat_eq_natCast]
    push_cast
    grind

theorem eval_same {v : Nat → Rat} {p q : Poly} (h : p.same q = true) : p.eval v = q.eval v := by
  obtain ⟨k, hk, he⟩ := eval_diff v p q
  rw [IPoly.eval_isNull v h] at he
  have := (Q.mul_eq_zero_left hk).1 he.symm
  grind

theorem mulDm_cast (m n : Nat) :
    ((mulDm m n : Nat) : Rat) + 1 = ((m : Rat) + 1) * ((n : Rat) + 1) := by
  show ((m * (n + 1) + n : Nat) : Rat) + 1 = _
  push_cast; grind

theorem eval_add (v : Nat → Rat) (p q : Poly) : (p.add q).eval v = p.eval v + q.eval v := by
  unfold add
  cases h : Nat.beq p.dm q.dm with
  | true =>
    apply eval_of_num
    show (p.num.add q.num).eval v = ((p.dm : Rat) + 1) * _
    rw [IPoly.eval_add, num_eq, num_eq, beq_iff.1 h]; grind
  | false =>
    apply eval_of_num
    show ((p.num.smul (Int.ofNat (q.dm + 1))).add (q.num.smul (Int.ofNat (p.dm + 1)))).eval v
      = (((mulDm p.dm q.dm : Nat) : Rat) + 1) * _
    rw [IPoly.eval_add, IPoly.eval_smul, IPoly.eval_smul, num_eq, num_eq, mulDm_cast]
    simp only [Int.ofNat_eq_natCast]
    push_cast
    grind

theorem eval_mul (v : Nat → Rat) (p q : Poly) : (p.mul q).eval v = p.eval v * q.eval v := by
  apply eval_of_num
  show (p.num.mul q.num).eval v = (((mulDm p.dm q.dm : Nat) : Rat) + 1) * _
  rw [IPoly.eval_mul, num_eq, num_eq, mulDm_cast]; grind

theorem eval_smul (v : Nat → Rat) (k : Int) (p : Poly) :
    (p.smul k).eval v = (k : Rat) * p.eval v := by
  apply eval_of_num
  show (p.num.smul k).eval v = ((p.dm : Rat) + 1) * _
  rw [IPoly.eval_smul, num_eq]; grind

/-- With integer coefficients, the numerator is the polynomial. -/
theorem num_of_allIn {s : Nat} {p : Poly} (h : p.allIn s = true) (v : Nat → Rat) :
    p.num.eval v = p.eval v ∧ p.num.allIn s = true := by
  have h' : @Bool.rec (fun _ => Bool) false (p.num.allIn s) (Nat.beq p.dm 0) = true := h
  rw [ite_and, beq_iff] at h'
  refine ⟨?_, h'.2⟩
  rw [num_eq, h'.1]
  push_cast
  grind

theorem eval_int {v : Nat → Rat} {s : Nat} (hs : ∀ i, mem s i = true → IsInt (v i)) {p : Poly}
    (h : p.allIn s = true) : IsInt (p.eval v) := by
  obtain ⟨h1, h2⟩ := num_of_allIn h v
  rw [← h1]; exact IPoly.eval_int hs h2

end Poly

theorem eval_sameAll {v : Nat → Rat} {ps qs : List Poly} (h : sameAll ps qs = true) :
    evalPolys v ps = evalPolys v qs := by
  induction ps generalizing qs with
  | nil => cases qs with
    | nil => exact (rfl : ([] : List Rat) = [])
    | cons q qs => simp [sameAll] at h
  | cons p ps ih => cases qs with
    | nil => simp [sameAll] at h
    | cons q qs =>
      rw [sameAll, cond_and] at h
      show p.eval v :: evalPolys v ps = q.eval v :: evalPolys v qs
      rw [Poly.eval_same h.1, ih h.2]

end Kotodama
