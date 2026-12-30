import Kotodama.LemmaSound

/-!
# Linear combinations

A combination is added up in one natural number per sign, with one slot of `w` bits per monomial.
When no slot can overflow, the packed sum determines the combination.
-/

namespace Kotodama

/-- Coefficients with their slots. -/
abbrev Items := List (Int × Nat)

namespace Items

/-- Packed value. -/
def enc (w : Nat) : Items → Int
  | [] => 0
  | (c, k) :: rest => c * (2 ^ (w * k) : Nat) + enc w rest

/-- Sum of absolute values. -/
def norm : Items → Nat
  | [] => 0
  | (c, _) :: rest => c.natAbs + norm rest

/-- Value, given the values of the slots. -/
def ev (u : Nat → Rat) : Items → Rat
  | [] => 0
  | (c, k) :: rest => (c : Rat) * u k + ev u rest

/-- Sum of the coefficients in slot zero. -/
def head : Items → Int
  | [] => 0
  | (c, 0) :: rest => c + head rest
  | (_, _ + 1) :: rest => head rest

/-- The other slots, moved down by one. -/
def tail : Items → Items
  | [] => []
  | (_, 0) :: rest => tail rest
  | (c, k + 1) :: rest => (c, k) :: tail rest

theorem enc_split (w : Nat) (l : Items) : enc w l = head l + (2 ^ w : Nat) * enc w (tail l) := by
  induction l with
  | nil => simp [enc, head, tail]
  | cons e l ih =>
    obtain ⟨c, k⟩ := e
    cases k with
    | zero => simp only [enc, head, tail, ih, Nat.mul_zero, Nat.pow_zero]; grind
    | succ k =>
      simp only [enc, head, tail, ih]
      have : 2 ^ (w * (k + 1)) = 2 ^ w * 2 ^ (w * k) := by
        rw [Nat.mul_add, Nat.mul_one, Nat.add_comm, Nat.pow_add]
      rw [this]
      push_cast
      grind

theorem ev_split (u : Nat → Rat) (l : Items) :
    ev u l = (head l : Rat) * u 0 + ev (fun k => u (k + 1)) (tail l) := by
  induction l with
  | nil => simp [ev, head, tail]; grind
  | cons e l ih =>
    obtain ⟨c, k⟩ := e
    cases k with
    | zero => simp only [ev, head, tail, ih]; push_cast; grind
    | succ k => simp only [ev, head, tail, ih]; grind

theorem norm_split (l : Items) : (head l).natAbs + norm (tail l) ≤ norm l := by
  induction l with
  | nil => simp [norm, head, tail]
  | cons e l ih =>
    obtain ⟨c, k⟩ := e
    cases k with
    | zero => simp only [norm, head, tail]; omega
    | succ k => simp only [norm, head, tail]; omega

/-- A bound for the slots. -/
def slotBound : Items → Nat
  | [] => 0
  | (_, k) :: rest => max (k + 1) (slotBound rest)

theorem slotBound_tail (l : Items) (n : Nat) (h : slotBound l ≤ n + 1) : slotBound (tail l) ≤ n := by
  induction l with
  | nil => simp [slotBound, tail]
  | cons e l ih =>
    obtain ⟨c, k⟩ := e
    cases k with
    | zero => simp only [slotBound, tail] at h ⊢; exact ih (by omega)
    | succ k =>
      simp only [slotBound, tail] at h ⊢
      have := ih (by omega)
      omega

theorem ev_of_enc {w : Nat} {l : Items} {k : Int} (h : enc w l = k)
    (hb : norm l + k.natAbs < 2 ^ w) (u : Nat → Rat) : ev u l = (k : Rat) * u 0 := by
  suffices H : ∀ n, ∀ (l : Items) (k : Int) (u : Nat → Rat), slotBound l ≤ n → enc w l = k →
      norm l + k.natAbs < 2 ^ w → ev u l = (k : Rat) * u 0 from
    H _ l k u (Nat.le_refl _) h hb
  intro n
  induction n with
  | zero =>
    intro l k u hl h _
    cases l with
    | nil =>
      simp only [enc] at h
      subst h
      show (0 : Rat) = ((0 : Int) : Rat) * u 0
      push_cast; grind
    | cons e l => simp only [slotBound] at hl; omega
  | succ n ih =>
    intro l k u hl h hb
    have h1 := enc_split w l
    have h2 := norm_split l
    rw [h] at h1
    have hzero : enc w (tail l) = 0 := by
      apply Classical.byContradiction
      intro hne
      have hd : ((2 ^ w : Nat) : Int) ∣ k - head l := ⟨enc w (tail l), by grind⟩
      have h3 : k - head l ≠ 0 := by
        intro h0
        have : ((2 ^ w : Nat) : Int) * enc w (tail l) = 0 := by grind
        rcases Int.mul_eq_zero.1 this with h | h
        · have : 0 < 2 ^ w := Nat.two_pow_pos w
          omega
        · exact hne h
      have h4 : 2 ^ w ≤ (k - head l).natAbs :=
        Nat.le_of_dvd (by omega) (Int.ofNat_dvd_left.1 hd)
      omega
    rw [hzero] at h1
    have hk : k = head l := by grind
    rw [ev_split, ih (tail l) 0 (fun k => u (k + 1)) (slotBound_tail l n hl) hzero (by omega), ← hk]
    push_cast; grind

/-- Multiplication by an integer. -/
def scale (m : Int) : Items → Items
  | [] => []
  | (c, k) :: rest => (m * c, k) :: scale m rest

theorem enc_scale (w : Nat) (m : Int) (l : Items) : enc w (scale m l) = m * enc w l := by
  induction l with
  | nil => simp [enc, scale]
  | cons e l ih => simp only [enc, scale, ih]; grind

theorem norm_scale (m : Int) (l : Items) : norm (scale m l) = m.natAbs * norm l := by
  induction l with
  | nil => simp [norm, scale]
  | cons e l ih => simp only [norm, scale, ih, Int.natAbs_mul]; grind

theorem ev_scale (u : Nat → Rat) (m : Int) (l : Items) : ev u (scale m l) = (m : Rat) * ev u l := by
  induction l with
  | nil => simp [ev, scale]
  | cons e l ih => simp only [ev, scale, ih]; push_cast; grind

theorem enc_append (w : Nat) (a b : Items) : enc w (a ++ b) = enc w a + enc w b := by
  induction a with
  | nil => simp [enc]
  | cons e a ih => simp only [List.cons_append, enc, ih]; grind

theorem norm_append (a b : Items) : norm (a ++ b) = norm a + norm b := by
  induction a with
  | nil => simp [norm]
  | cons e a ih => simp only [List.cons_append, norm, ih]; omega

theorem ev_append (u : Nat → Rat) (a b : Items) : ev u (a ++ b) = ev u a + ev u b := by
  induction a with
  | nil => show ev u b = 0 + ev u b; grind
  | cons e a ih => simp only [List.cons_append, ev, ih]; grind

end Items

/-- Values of the slots. -/
noncomputable def slotVals (slots : Tree (List Nat)) (v : Nat → Rat) (k : Nat) : Rat :=
  if k = 0 then 1 else evalMono v (slots.get k)

theorem packs_sound {w : Nat} {slots : Tree (List Nat)} {k : Nat → Nat → Nat → Bool} {r : IPoly}
    {ss : List Nat} {p n s : Nat} (h : packs w slots k r ss p n s = true) :
    ∃ (l : Items) (p' n' : Nat), k p' n' (s + l.norm) = true ∧
      (p' : Int) - n' = (p : Int) - n + l.enc w ∧
      ∀ v, l.ev (slotVals slots v) = r.eval v := by
  induction r generalizing ss p n s with
  | const c =>
    cases c with
    | ofNat a =>
      refine ⟨[(a, 0)], p + a, n, ?_, ?_, ?_⟩
      · simpa [Items.norm] using h
      · simp only [Items.enc, Nat.mul_zero, Nat.pow_zero]; push_cast; omega
      · intro v
        show ((a : Int) : Rat) * slotVals slots v 0 + 0 = ((Int.ofNat a : Int) : Rat)
        rw [slotVals, if_pos rfl]
        simp only [Int.ofNat_eq_natCast]
        grind
    | negSucc a =>
      refine ⟨[(Int.negSucc a, 0)], p, n + (a + 1), ?_, ?_, ?_⟩
      · simpa [Items.norm, Int.natAbs_negSucc] using h
      · simp only [Items.enc, Nat.mul_zero, Nat.pow_zero, Int.negSucc_eq]; push_cast; omega
      · intro v
        show ((Int.negSucc a : Int) : Rat) * slotVals slots v 0 + 0 = ((Int.negSucc a : Int) : Rat)
        rw [slotVals, if_pos rfl]
        grind
  | cons c m r ih =>
    cases ss with
    | nil => exact absurd h Bool.false_ne_true
    | cons x xs =>
      have h' : @Bool.rec (fun _ => Bool) false
          (@Bool.rec (fun _ => Bool) false
            (@Int.rec (fun _ => Bool)
                (fun a => packs w slots k r xs (Nat.add p (Nat.shiftLeft a (Nat.mul w x))) n (Nat.add s a))
                (fun a => packs w slots k r xs p (Nat.add n (Nat.shiftLeft (Nat.succ a) (Nat.mul w x)))
                  (Nat.add s (Nat.succ a))) c)
            (eqNats m (slots.get x)))
          (Nat.ble 1 x) = true := h
      rw [ite_and, ite_and, ble_iff] at h'
      obtain ⟨hx, hm, h'⟩ := h'
      have hm := eqNats_eq hm
      have hsv : ∀ v, slotVals slots v x = evalMono v m := by
        intro v
        rw [slotVals, if_neg (by omega), hm]
      cases c with
      | ofNat a =>
        obtain ⟨l, p', n', hk, he, hv⟩ := ih h'
        refine ⟨((a : Int), x) :: l, p', n', ?_, ?_, ?_⟩
        · simp only [Items.norm, Int.natAbs_natCast]
          rw [← Nat.add_assoc]; exact hk
        · rw [he]
          simp only [Items.enc]
          show ((p + a <<< (w * x) : Nat) : Int) - n + _ = _
          rw [Nat.shiftLeft_eq]
          push_cast
          omega
        · intro v
          simp only [Items.ev, hv v, hsv v]
          rfl
      | negSucc a =>
        obtain ⟨l, p', n', hk, he, hv⟩ := ih h'
        refine ⟨(Int.negSucc a, x) :: l, p', n', ?_, ?_, ?_⟩
        · simp only [Items.norm, Int.natAbs_negSucc]
          rw [← Nat.add_assoc]; exact hk
        · rw [he]
          simp only [Items.enc]
          show (p : Int) - ((n + (a + 1) <<< (w * x) : Nat) : Int) + _ = _
          rw [Nat.shiftLeft_eq, Int.negSucc_eq]
          push_cast
          generalize (2 ^ (w * x) : Int) = y
          grind
        · intro v
          simp only [Items.ev, hv v, hsv v]
          rfl

section
variable {M : Model} {T : Tree Node} {d : Nat → Sem} {s w : Nat} {slots : Tree (List Nat)}

/-- The row is the packed form of a polynomial. -/
def Packed (w : Nat) (slots : Tree (List Nat)) (d : Nat → Sem) (p n norm : Nat) (r : IPoly) : Prop :=
  ∃ l : Items, l.norm = norm ∧ l.enc w = (p : Int) - n ∧
    ∀ ρ, l.ev (slotVals slots (vals d ρ)) = r.eval (vals d ρ)

/-- A row is right. -/
def Row.Right (w : Nat) (slots : Tree (List Nat)) (d : Nat → Sem) : Row → Prop
  | .none => True
  | .eq j _ p n norm => ∃ r : IPoly, (∀ ρ, (d j).prop ρ ↔ r.eval (vals d ρ) = 0) ∧
      Packed w slots d p n norm r
  | .le int j _ p n norm => ∃ r : IPoly, (∀ ρ, (d j).prop ρ ↔ r.eval (vals d ρ) ≤ 0) ∧
      (int = true → ∀ ρ, IsInt (r.eval (vals d ρ))) ∧ Packed w slots d p n norm r

theorem packed_of {p n norm : Nat} {r : IPoly} {ss : List Nat}
    (h : packs w slots (fun p' n' s' => @Bool.rec (fun _ => Bool) false
      (@Bool.rec (fun _ => Bool) false (Nat.beq s' norm) (Nat.beq n' n)) (Nat.beq p' p)) r ss 0 0 0
      = true) : Packed w slots d p n norm r := by
  obtain ⟨l, p', n', hk, he, hv⟩ := packs_sound h
  rw [ite_and, ite_and, beq_iff, beq_iff, beq_iff] at hk
  obtain ⟨rfl, rfl, hn⟩ := hk
  exact ⟨l, by omega, by rw [he]; omega, fun ρ => hv _⟩

theorem rowOk_sound (hT : Fits M T d) (hs : IntRight s d) {r : Row}
    (h : rowOk T s w slots r = true) : r.Right w slots d := by
  cases r with
  | none => trivial
  | eq j ss p n norm =>
    simp only [rowOk] at h
    split at h
    · rename_i r hr
      refine ⟨r, fun ρ => ?_, packed_of h⟩
      rw [hT j, hr]; exact Iff.rfl
    · simp at h
  | le int j ss p n norm =>
    simp only [rowOk] at h
    split at h
    · rename_i r hr
      rw [ite_and] at h
      refine ⟨r, fun ρ => ?_, fun hi ρ => ?_, packed_of h.2⟩
      · rw [hT j, hr]; exact Iff.rfl
      · subst hi
        have := (hs j h.1 ρ).1
        rw [hT j, hr] at this
        exact this
    · simp at h

theorem rowsOk_sound (hT : Fits M T d) (hs : IntRight s d) {rows : Tree Row}
    (h : rowsOk T s w slots rows = true) (k : Nat) : (rows.get k).Right w slots d := by
  induction rows with
  | leaf r => exact rowOk_sound hT hs h
  | node mid l r ihl ihr =>
    rw [rowsOk, ite_and] at h
    show (@Bool.rec (fun _ => Row) (l.get k) (r.get k) (Nat.ble mid k)).Right w slots d
    cases Nat.ble mid k with
    | true => exact ihr h.2
    | false => exact ihl h.1

/-- The decisions hold. -/
structure Decided (d : Nat → Sem) (ρ : Env) (yes no : Nat) : Prop where
  yes : ∀ i, has yes i = true → (d i).prop ρ
  no : ∀ i, has no i = true → ¬ (d i).prop ρ

/-- What is known of the sum of the rows so far. -/
def Acc (w : Nat) (slots : Tree (List Nat)) (d : Nat → Sem) (ρ : Env) (p n s : Nat) (strict : Bool) :
    Prop :=
  ∃ l : Items, l.norm ≤ s ∧ l.enc w = (p : Int) - n ∧
    l.ev (slotVals slots (vals d ρ)) ≤ 0 ∧
    (strict = true → l.ev (slotVals slots (vals d ρ)) < 0)

theorem Acc.add {ρ : Env} {p n s : Nat} {strict : Bool} (h : Acc w slots d ρ p n s strict)
    {q m t : Nat} {l : Items} (hn : l.norm ≤ t) (he : l.enc w = (q : Int) - m)
    (hv : l.ev (slotVals slots (vals d ρ)) ≤ 0) : Acc w slots d ρ (p + q) (n + m) (s + t) strict := by
  obtain ⟨l', hn', he', hv', hs'⟩ := h
  refine ⟨l ++ l', ?_, ?_, ?_, ?_⟩
  · rw [Items.norm_append]; omega
  · rw [Items.enc_append, he, he']; push_cast; omega
  · rw [Items.ev_append]; grind
  · intro hst
    have := hs' hst
    rw [Items.ev_append]; grind

theorem Acc.addStrict {ρ : Env} {p n s : Nat} {strict : Bool} (h : Acc w slots d ρ p n s strict)
    {q m t : Nat} {l : Items} (hn : l.norm ≤ t) (he : l.enc w = (q : Int) - m)
    (hv : l.ev (slotVals slots (vals d ρ)) < 0) : Acc w slots d ρ (p + q) (n + m) (s + t) true := by
  obtain ⟨l', hn', he', hv', hs'⟩ := h
  refine ⟨l ++ l', ?_, ?_, ?_, ?_⟩
  · rw [Items.norm_append]; omega
  · rw [Items.enc_append, he, he']; push_cast; omega
  · rw [Items.ev_append]; grind
  · intro _
    rw [Items.ev_append]; grind

theorem scaled_le {x : Rat} (m : Nat) (h : x ≤ 0) : ((m : Int) : Rat) * x ≤ 0 := by
  have hm : (0 : Rat) ≤ ((m : Int) : Rat) := Rat.intCast_nonneg.2 (Int.natCast_nonneg m)
  have := Rat.mul_le_mul_of_nonneg_left h hm
  grind

/-- A multiple of a row. -/
theorem Packed.scaled {p n norm : Nat} {r : IPoly} (h : Packed w slots d p n norm r) (m : Nat) :
    ∃ l : Items, l.norm ≤ m * norm ∧ l.enc w = ((m * p : Nat) : Int) - ((m * n : Nat) : Int) ∧
      ∀ ρ, l.ev (slotVals slots (vals d ρ)) = ((m : Int) : Rat) * r.eval (vals d ρ) := by
  obtain ⟨l, hn, he, hv⟩ := h
  refine ⟨l.scale (m : Int), ?_, ?_, ?_⟩
  · rw [Items.norm_scale, hn]; simp
  · rw [Items.enc_scale, he]; push_cast; grind
  · intro ρ; rw [Items.ev_scale, hv ρ]

/-- A multiple of the negation of a row. -/
theorem Packed.negated {p n norm : Nat} {r : IPoly} (h : Packed w slots d p n norm r) (m : Nat) :
    ∃ l : Items, l.norm ≤ m * norm ∧ l.enc w = ((m * n : Nat) : Int) - ((m * p : Nat) : Int) ∧
      ∀ ρ, l.ev (slotVals slots (vals d ρ)) = -(((m : Int) : Rat) * r.eval (vals d ρ)) := by
  obtain ⟨l, hn, he, hv⟩ := h
  refine ⟨l.scale (-(m : Int)), ?_, ?_, ?_⟩
  · rw [Items.norm_scale, hn]; simp
  · rw [Items.enc_scale, he]; push_cast; grind
  · intro ρ; rw [Items.ev_scale, hv ρ]; push_cast; grind

theorem farkas_sound {rows : Tree Row} (hr : ∀ k, (rows.get k).Right w slots d) {ρ : Env}
    {yes no : Nat} (hd : Decided d ρ yes no) {c : Comb} {p n s : Nat} {strict : Bool}
    (ha : Acc w slots d ρ p n s strict) (h : farkas w rows yes no c p n s strict = true) : False := by
  induction c generalizing p n s strict with
  | nil =>
    have h' : @Bool.rec (fun _ => Bool) false
        (@Bool.rec (fun _ => Bool) false
          (@Bool.rec (fun _ => Bool) strict true (Nat.ble 1 (p - n)))
          (Nat.ble (s + (p - n) + 1) (1 <<< w))) (Nat.ble n p) = true := h
    rw [ite_and, ite_and, ite_or, ble_iff, ble_iff, ble_iff, Nat.one_shiftLeft] at h'
    obtain ⟨hnp, hb, hk⟩ := h'
    obtain ⟨l, hn, he, hv, hs⟩ := ha
    have := Items.ev_of_enc (k := ((p - n : Nat) : Int)) (by rw [he]; omega) (by omega)
      (slotVals slots (vals d ρ))
    rw [slotVals, if_pos rfl, Rat.mul_one] at this
    rw [this] at hv hs
    rcases hk with hk | hk
    · have h1 : (0 : Rat) < (((p - n : Nat) : Int) : Rat) := Rat.intCast_pos.2 (by omega)
      grind
    · have h1 : (0 : Rat) ≤ (((p - n : Nat) : Int) : Rat) := Rat.intCast_nonneg.2 (by omega)
      have := hs hk
      grind
  | pos row m rest ih =>
    have hrow := hr row
    replace h : farkasRow yes no (farkas w rows yes no rest) p n s strict m (rows.get row) = true := h
    cases hg : rows.get row with
    | none => rw [hg] at h; exact absurd h Bool.false_ne_true
    | eq j ss rp rn rs =>
      rw [hg] at h hrow
      obtain ⟨r, hj, hp⟩ := hrow
      replace h := ite_and.1 h
      obtain ⟨l, hn, he, hv⟩ := hp.scaled m
      refine ih (ha.add hn he ?_) h.2
      rw [hv ρ, (hj ρ).1 (hd.yes j h.1)]; grind
    | le int j ss rp rn rs =>
      rw [hg] at h hrow
      obtain ⟨r, hj, hi, hp⟩ := hrow
      replace h : @Bool.rec (fun _ => Bool)
        (@Bool.rec (fun _ => Bool) false
          (farkasNegated no (farkas w rows yes no rest) p n s strict int m rp rn rs) (has no j))
        (farkasAdd yes (farkas w rows yes no rest) p n s strict m rp rn rs) (has yes j) = true := h
      cases hy : has yes j with
      | true =>
        rw [hy] at h
        obtain ⟨l, hn, he, hv⟩ := hp.scaled m
        refine ih (ha.add hn he ?_) h
        rw [hv ρ]
        exact scaled_le m ((hj ρ).1 (hd.yes j hy))
      | false =>
        rw [hy] at h
        simp only at h
        rw [ite_and] at h
        have hneg : 0 < r.eval (vals d ρ) := by
          have := hd.no j h.1
          rw [hj ρ, Rat.not_le] at this
          exact this
        obtain ⟨l, hn, he, hv⟩ := hp.negated m
        cases int with
        | true =>
          have hone : 1 ≤ r.eval (vals d ρ) := by
            rcases (hi rfl ρ).cases with hc | hc
            · grind
            · exact hc
          have hstep : Acc w slots d ρ (p + (m + m * rn)) (n + m * rp) (s + (m + m * rs)) strict := by
            refine ha.add (l := ((m : Int), 0) :: l) ?_ ?_ ?_
            · simp only [Items.norm, Int.natAbs_natCast]; omega
            · simp only [Items.enc, he, Nat.mul_zero, Nat.pow_zero]; push_cast; omega
            · simp only [Items.ev, hv ρ]
              rw [slotVals, if_pos rfl]
              have := scaled_le m (x := 1 - r.eval (vals d ρ)) (by grind)
              grind
          refine ih ?_ h.2
          have e1 : p + (m + m * rn) = Nat.add (Nat.add p m) (Nat.mul m rn) := by
            show _ = p + m + m * rn; omega
          have e2 : s + (m + m * rs) = Nat.add (Nat.add s m) (Nat.mul m rs) := by
            show _ = s + m + m * rs; omega
          rw [e1, e2] at hstep
          exact hstep
        | false =>
          have hle : l.ev (slotVals slots (vals d ρ)) ≤ 0 := by
            rw [hv ρ]
            have := scaled_le m (x := - r.eval (vals d ρ)) (by grind)
            grind
          have h2 : farkasAdd no (farkas w rows yes no rest) p n s
            (@Bool.rec (fun _ => Bool) strict true (Nat.ble 1 m)) m rn rp rs = true := h.2
          cases hm : Nat.ble 1 m with
          | false =>
            rw [hm] at h2
            exact ih (ha.add hn he hle) h2
          | true =>
            rw [hm] at h2
            refine ih (ha.addStrict hn he ?_) h2
            rw [hv ρ]
            have hm' : (0 : Rat) < ((m : Int) : Rat) := by
              have := ble_iff.1 hm
              exact Rat.intCast_pos.2 (by omega)
            have := Rat.mul_pos hm' hneg
            grind
  | neg row m rest ih =>
    have hrow := hr row
    replace h : farkasSwapped yes (farkas w rows yes no rest) p n s strict m (rows.get row) = true := h
    cases hg : rows.get row with
    | none => rw [hg] at h; exact absurd h Bool.false_ne_true
    | eq j ss rp rn rs =>
      rw [hg] at h hrow
      obtain ⟨r, hj, hp⟩ := hrow
      replace h := ite_and.1 h
      obtain ⟨l, hn, he, hv⟩ := hp.negated m
      refine ih (ha.add hn he ?_) h.2
      rw [hv ρ, (hj ρ).1 (hd.yes j h.1)]; grind
    | le int j ss rp rn rs => rw [hg] at h; exact absurd h Bool.false_ne_true

theorem acc_zero (w : Nat) (slots : Tree (List Nat)) (d : Nat → Sem) (ρ : Env) :
    Acc w slots d ρ 0 0 0 false :=
  ⟨[], Nat.le_refl _, rfl, Rat.le_refl, fun h => absurd h Bool.false_ne_true⟩

end
end Kotodama
