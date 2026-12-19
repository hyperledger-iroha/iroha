import Kotodama.TableSound

/-!
# Axiom instances are valid
-/

namespace Kotodama

/-- Values of the terms in an environment. -/
def vals (d : Nat → Sem) (ρ : Env) : Nat → Rat := fun i => (d i).num ρ

/-- Truth of a literal. -/
def Lit.holds (d : Nat → Sem) (ρ : Env) : Lit → Prop
  | .top => True
  | .bot => False
  | .pos i => (d i).prop ρ
  | .neg i => ¬ (d i).prop ρ

theorem Lit.holds_not (d : Nat → Sem) (ρ : Env) (l : Lit) : l.not.holds d ρ ↔ ¬ l.holds d ρ := by
  cases l with
  | top => exact ⟨fun h => h.elim, fun h => h trivial⟩
  | bot => exact ⟨fun _ h => h, fun _ => trivial⟩
  | pos i => exact Iff.rfl
  | neg i => exact ⟨fun h h' => h' h, fun h => Classical.byContradiction h⟩

/-! ## Atoms -/

theorem align_sound {neg : Bool} {x r : IPoly} {k : Int} (h : align neg x r = some k)
    (v : Nat → Rat) : ∃ a : Rat, 0 < a ∧ 1 ≤ x.lead ∧
      a * x.eval v = (if neg then (x.lead : Rat) else -(x.lead : Rat)) * r.eval v + (k : Rat) := by
  unfold align at h
  cases hr : Nat.ble 1 r.lead with
  | false => rw [hr] at h; simp at h
  | true =>
    cases hx : Nat.ble 1 x.lead with
    | false => rw [hr, hx] at h; simp at h
    | true =>
      rw [hr, hx] at h
      have h' := IPoly.eval_asConst v h
      rw [IPoly.eval_add, IPoly.eval_smul, IPoly.eval_smul] at h'
      refine ⟨(r.lead : Rat), Q.natCast_pos (ble_iff.1 hr), ble_iff.1 hx, ?_⟩
      simp only [Int.ofNat_eq_natCast] at h'
      push_cast at h'
      cases neg with
      | true =>
        simp only [cond_true, if_true, inegNat_eq] at h' ⊢
        push_cast at h'
        grind
      | false =>
        simp only [cond_false, Bool.false_eq_true, if_false] at h' ⊢
        push_cast at h'
        grind

/-- An integer is at most zero or at least one. -/
theorem IsInt.cases {z : Rat} (h : IsInt z) : z ≤ 0 ∨ 1 ≤ z := by
  obtain ⟨n, rfl⟩ := h
  by_cases hn : n ≤ 0
  · left; exact Rat.intCast_nonpos.2 hn
  · right
    have : (1 : Int) ≤ n := by omega
    exact Rat.intCast_le_intCast.2 this

theorem mul_le_of_nonpos {b z : Rat} (hb : 0 < b) (hz : z ≤ 0) : b * z ≤ 0 :=
  (Q.mul_nonpos_left hb).2 hz

theorem le_mul_of_one_le {b z : Rat} (hb : 0 < b) (hz : 1 ≤ z) : b ≤ b * z := by
  have := Rat.mul_le_mul_of_nonneg_left hz (Rat.le_of_lt hb)
  grind

section
variable {M : Model} {T : Tree Node} {d : Nat → Sem} {s : Nat}

theorem leMatch_sound (hs : IntRight s d) {x r : IPoly} (h : leMatch s x r = true) (ρ : Env) :
    r.eval (vals d ρ) ≤ 0 ↔ x.eval (vals d ρ) ≤ 0 := by
  unfold leMatch at h
  split at h
  · rename_i k hk
    obtain ⟨a, ha, hx, e⟩ := align_sound hk (vals d ρ)
    have hk0 : k = 0 := beq_iff.1 h
    subst hk0
    have hb := Q.natCast_pos hx
    rw [← Q.mul_nonpos_left (x := x.eval _) ha, ← Q.mul_nonpos_left (x := r.eval _) hb, e]
    simp only [if_true, Int.ofNat_eq_natCast]
    push_cast
    grind
  · rename_i k hk
    obtain ⟨a, ha, hx, e⟩ := align_sound hk (vals d ρ)
    rw [cond_and, ble_iff] at h
    have hb := Q.natCast_pos hx
    have hr : IsInt (r.eval (vals d ρ)) :=
      IPoly.eval_int (fun i hi => (hs i hi ρ).1) h.2
    rw [← Q.mul_nonpos_left (x := x.eval (vals d ρ)) ha, e]
    have hbk : ((k : Rat) + 1 + 1) ≤ (x.lead : Rat) := by
      have := Rat.natCast_le_natCast.2 h.1
      simp only [Nat.succ_eq_add_one] at this
      push_cast at this
      exact this
    have hk' : (0 : Rat) ≤ (k : Rat) := Rat.natCast_nonneg
    simp only [if_true, Int.negSucc_eq]
    push_cast
    rcases hr.cases with hz | hz
    · have := mul_le_of_nonpos hb hz
      grind
    · have := le_mul_of_one_le hb hz
      grind
  · simp at h

theorem ltMatch_sound (hs : IntRight s d) {x r : IPoly} (h : ltMatch s x r = true) (ρ : Env) :
    r.eval (vals d ρ) ≤ 0 ↔ x.eval (vals d ρ) < 0 := by
  unfold ltMatch at h
  split at h
  · rename_i k hk
    obtain ⟨a, ha, hx, e⟩ := align_sound hk (vals d ρ)
    rw [cond_and, ble_iff] at h
    have hb := Q.natCast_pos hx
    have hr : IsInt (r.eval (vals d ρ)) :=
      IPoly.eval_int (fun i hi => (hs i hi ρ).1) h.2
    rw [← Q.mul_neg_left (x := x.eval (vals d ρ)) ha, e]
    have hbk : ((k : Rat) + 1) ≤ (x.lead : Rat) := by
      have := Rat.natCast_le_natCast.2 h.1
      simp only [Nat.succ_eq_add_one] at this
      push_cast at this
      exact this
    have hk' : (0 : Rat) ≤ (k : Rat) := Rat.natCast_nonneg
    simp only [if_true, Int.negSucc_eq]
    push_cast
    rcases hr.cases with hz | hz
    · have := mul_le_of_nonpos hb hz
      grind
    · have := le_mul_of_one_le hb hz
      grind
  · simp at h

theorem gtMatch_sound {x r : IPoly} (h : gtMatch x r = true) (v : Nat → Rat) :
    (¬ r.eval v ≤ 0 ↔ x.eval v < 0) ∧ (r.eval v = 0 ↔ x.eval v = 0) := by
  unfold gtMatch at h
  split at h
  · rename_i k hk
    obtain ⟨a, ha, hx, e⟩ := align_sound hk v
    have hk0 := (isZero_iff k).1 h
    subst hk0
    have hb := Q.natCast_pos hx
    simp only [Bool.false_eq_true, if_false] at e
    have e' : a * x.eval v = -((x.lead : Rat) * r.eval v) := by push_cast at e; grind
    constructor
    · rw [← Q.mul_neg_left (x := x.eval v) ha, e', Rat.not_le, ← Rat.mul_pos_iff_of_pos_left hb]
      grind
    · rw [← Q.mul_eq_zero_left (x := x.eval v) ha, e', ← Q.mul_eq_zero_left (x := r.eval v) hb]
      grind
  · simp at h

theorem eqMatch_sound {x r : IPoly} (h : eqMatch x r = true) (v : Nat → Rat) :
    r.eval v = 0 ↔ x.eval v = 0 := by
  unfold eqMatch at h
  split at h
  · rename_i k hk
    cases hz : isZero k with
    | false => rw [hz] at h; exact (gtMatch_sound h v).2
    | true =>
      obtain ⟨a, ha, hx, e⟩ := align_sound hk v
      have hk0 := (isZero_iff k).1 hz
      subst hk0
      have hb := Q.natCast_pos hx
      simp only [if_true] at e
      rw [← Q.mul_eq_zero_left (x := x.eval v) ha, e, ← Q.mul_eq_zero_left (x := r.eval v) hb]
      push_cast
      grind
  · exact (gtMatch_sound h v).2

theorem const_pos {x : IPoly} {b : Bool} (f : Int → Bool) (h : (match x.asConst with
    | some k => f k
    | none => false) = b) (hb : b = true) (v : Nat → Rat) :
    ∃ k : Int, x.eval v = (k : Rat) ∧ f k = true := by
  subst hb
  split at h
  · rename_i k hk; exact ⟨k, IPoly.eval_asConst v hk, h⟩
  · simp at h

theorem not_isPos {k : Int} (h : (!isPos k) = true) : (k : Rat) ≤ 0 := by
  have : ¬ (0 < k) := fun hk => by rw [(isPos_iff k).2 hk] at h; simp at h
  exact Rat.intCast_nonpos.2 (by omega)

theorem isPos_cast {k : Int} (h : isPos k = true) : ¬ (k : Rat) ≤ 0 := by
  have := (isPos_iff k).1 h
  rw [Rat.intCast_nonpos]; omega

theorem leLit_sound (hT : Fits M T d) (hs : IntRight s d) {x : IPoly} {l : Lit}
    (h : leLit T s x l = true) (ρ : Env) : l.holds d ρ ↔ x.eval (vals d ρ) ≤ 0 := by
  cases l with
  | top =>
    obtain ⟨k, hk, h⟩ := const_pos (fun k => !isPos k) h rfl (vals d ρ)
    rw [hk]
    exact ⟨fun _ => not_isPos h, fun _ => trivial⟩
  | bot =>
    obtain ⟨k, hk, h⟩ := const_pos isPos h rfl (vals d ρ)
    rw [hk]
    exact ⟨fun hf => hf.elim, fun hf => (isPos_cast h hf).elim⟩
  | neg i => simp [leLit] at h
  | pos j =>
    simp only [leLit] at h
    show (d j).prop ρ ↔ _
    rw [hT j]
    split at h
    · rename_i r hr; rw [hr]; exact leMatch_sound hs h ρ
    · rename_i hr
      rw [hr]
      obtain ⟨k, hk, h⟩ := const_pos (fun k => !isPos k) h rfl (vals d ρ)
      rw [hk]
      exact ⟨fun _ => not_isPos h, fun _ => trivial⟩
    · rename_i hr
      rw [hr]
      obtain ⟨k, hk, h⟩ := const_pos isPos h rfl (vals d ρ)
      rw [hk]
      exact ⟨fun hf => hf.elim, fun hf => (isPos_cast h hf).elim⟩
    · simp at h

theorem ltLit_sound (hT : Fits M T d) (hs : IntRight s d) {x : IPoly} {l : Lit}
    (h : ltLit T s x l = true) (ρ : Env) : l.holds d ρ ↔ x.eval (vals d ρ) < 0 := by
  cases l with
  | top =>
    obtain ⟨k, hk, h⟩ := const_pos (fun k => !isNonneg k) h rfl (vals d ρ)
    rw [hk]
    refine ⟨fun _ => ?_, fun _ => trivial⟩
    have : ¬ (0 ≤ k) := fun hk => by rw [(isNonneg_iff k).2 hk] at h; simp at h
    exact Rat.intCast_neg_iff.2 (by omega)
  | bot =>
    obtain ⟨k, hk, h⟩ := const_pos isNonneg h rfl (vals d ρ)
    rw [hk]
    refine ⟨fun hf => hf.elim, fun hf => ?_⟩
    have h1 := (isNonneg_iff k).1 h
    have h2 := Rat.intCast_neg_iff.1 hf
    exact (by omega : False)
  | pos j =>
    simp only [ltLit] at h
    show (d j).prop ρ ↔ _
    rw [hT j]
    split at h
    · rename_i r hr; rw [hr]; exact ltMatch_sound hs h ρ
    · simp at h
  | neg j =>
    simp only [ltLit] at h
    show ¬ (d j).prop ρ ↔ _
    rw [hT j]
    split at h
    · rename_i r hr; rw [hr]; exact (gtMatch_sound h (vals d ρ)).1
    · simp at h

theorem neverZero_sound (hs : IntRight s d) {x : IPoly} (h : neverZero s x = true) (ρ : Env) :
    x.eval (vals d ρ) ≠ 0 := by
  unfold neverZero at h
  cases hx : x.allIn s with
  | true =>
    rw [hx] at h
    obtain ⟨z, hz⟩ := IPoly.eval_gcd (v := vals d ρ) (fun i hi => (hs i hi ρ).1) hx
    intro h0
    rw [hz] at h0
    have h1 : (x.gcd : Int) * z + x.cst = 0 := by
      have : (((x.gcd : Int) * z + x.cst : Int) : Rat) = ((0 : Int) : Rat) := h0
      exact Rat.intCast_inj.1 this
    have hd : (x.gcd : Int) ∣ x.cst := ⟨-z, by grind⟩
    have hd' : x.gcd ∣ x.cst.natAbs := Int.ofNat_dvd_left.1 hd
    have hm : x.cst.natAbs % x.gcd = 0 := Nat.mod_eq_zero_of_dvd hd'
    simp only [cond_true, iabs_eq] at h
    have : Nat.beq (Nat.mod x.cst.natAbs x.gcd) 0 = true := beq_iff.2 hm
    rw [this] at h
    simp at h
  | false =>
    rw [hx] at h
    obtain ⟨k, hk, h⟩ := const_pos (fun k => !isZero k) h rfl (vals d ρ)
    rw [hk]
    intro h0
    have : k = 0 := Rat.intCast_inj.1 h0
    rw [(isZero_iff k).2 this] at h
    simp at h

theorem eqLit_sound (hT : Fits M T d) (hs : IntRight s d) {x : IPoly} {l : Lit}
    (h : eqLit T s x l = true) (ρ : Env) : l.holds d ρ ↔ x.eval (vals d ρ) = 0 := by
  cases l with
  | top => exact ⟨fun _ => IPoly.eval_isNull _ h, fun _ => trivial⟩
  | bot => exact ⟨fun hf => hf.elim, fun hf => neverZero_sound hs h ρ hf⟩
  | neg i => simp [eqLit] at h
  | pos j =>
    simp only [eqLit] at h
    show (d j).prop ρ ↔ _
    rw [hT j]
    split at h
    · rename_i r hr; rw [hr]; exact eqMatch_sound h (vals d ρ)
    · rename_i hr; rw [hr]; exact ⟨fun _ => IPoly.eval_isNull _ h, fun _ => trivial⟩
    · rename_i hr; rw [hr]; exact ⟨fun hf => hf.elim, fun hf => neverZero_sound hs h ρ hf⟩
    · simp at h

/-- The literal states an equation of polynomials. -/
theorem eqLit_diff (hT : Fits M T d) (hs : IntRight s d) {p q : Poly} {l : Lit}
    (h : eqLit T s (p.diff q) l = true) (ρ : Env) :
    l.holds d ρ ↔ p.eval (vals d ρ) = q.eval (vals d ρ) := by
  rw [eqLit_sound hT hs h ρ]
  obtain ⟨k, hk, he⟩ := Poly.eval_diff (vals d ρ) p q
  rw [he, Q.mul_eq_zero_left hk]
  constructor <;> intro h <;> grind

theorem eqTuple_sound (hT : Fits M T d) (hs : IntRight s d) {ps qs : List Poly} {ls : List Lit}
    (h : eqTuple T s ps qs ls = true) (ρ : Env) :
    (∀ l ∈ ls, l.holds d ρ) ↔ evalPolys (vals d ρ) ps = evalPolys (vals d ρ) qs := by
  induction ps generalizing qs ls with
  | nil =>
    cases qs <;> cases ls <;> simp [eqTuple] at h
    simp
  | cons p ps ih =>
    cases qs with
    | nil => simp [eqTuple] at h
    | cons q qs =>
      cases ls with
      | nil => simp [eqTuple] at h
      | cons l ls =>
        rw [eqTuple, cond_and] at h
        have h1 := eqLit_diff hT hs h.1 ρ
        have h2 := ih h.2
        show _ ↔ p.eval (vals d ρ) :: evalPolys _ ps = q.eval (vals d ρ) :: evalPolys _ qs
        rw [List.cons_eq_cons, ← h1, ← h2]
        simp

/-! ## Forms -/

/-- Truth of a form. -/
def Form.holds (d : Nat → Sem) (ρ : Env) : Form → Prop
  | .lit l => l.holds d ρ
  | .and a b => a.holds d ρ ∧ b.holds d ρ
  | .or a b => a.holds d ρ ∨ b.holds d ρ
  | .iff i j => (d i).prop ρ ↔ (d j).prop ρ

theorem Form.holds_unless (d : Nat → Sem) (ρ : Env) (ls : List Lit) (f : Form) :
    (Form.unless ls f).holds d ρ ↔ ((∀ l ∈ ls, l.holds d ρ) → f.holds d ρ) := by
  induction ls with
  | nil => simp [Form.unless]
  | cons l ls ih =>
    show l.not.holds d ρ ∨ (Form.unless ls f).holds d ρ ↔ _
    rw [Lit.holds_not, ih]
    simp only [List.mem_cons, forall_eq_or_imp]
    by_cases hl : l.holds d ρ <;> simp [hl]

theorem Form.holds_conj (d : Nat → Sem) (ρ : Env) (ls : List Lit) :
    (Form.conj ls).holds d ρ ↔ ∀ l ∈ ls, l.holds d ρ := by
  induction ls with
  | nil => simp [Form.conj, Form.holds, Lit.holds]
  | cons l ls ih =>
    show l.holds d ρ ∧ (Form.conj ls).holds d ρ ↔ _
    rw [ih]; simp

theorem Form.holds_cases (d : Nat → Sem) (ρ : Env) (lss : List (List Lit)) (f : Form) :
    (Form.cases lss f).holds d ρ ↔
      ((∀ ls ∈ lss, ¬ ∀ l ∈ ls, l.holds d ρ) → f.holds d ρ) := by
  induction lss with
  | nil => simp [Form.cases]
  | cons ls lss ih =>
    show (Form.conj ls).holds d ρ ∨ (Form.cases lss f).holds d ρ ↔ _
    rw [Form.holds_conj, ih]
    simp only [List.mem_cons, forall_eq_or_imp]
    by_cases hl : ∀ l ∈ ls, l.holds d ρ
    · exact ⟨fun _ h => (h.1 hl).elim, fun _ => .inl hl⟩
    · exact ⟨fun h h' => (h.resolve_left hl) h'.2, fun h => .inr fun h' => h ⟨hl, h'⟩⟩

end
end Kotodama
