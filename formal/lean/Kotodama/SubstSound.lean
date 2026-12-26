import Kotodama.LemmaSound

/-!
# Substitution

The claimed images of a substitution are right: the meaning of a node in the substituted
environment is the meaning of its image.
-/

namespace Kotodama

/-- The image of a node is right for a map of environments. -/
def Image.Right (d : Nat → Sem) (f : Env → Env) (n : Sem) : Image → Prop
  | .val p => ∀ ρ, n.num (f ρ) = p.eval (vals d ρ)
  | .term j => ∀ ρ, n.num (f ρ) = (d j).num ρ
  | .map j => ∀ ρ, n.map (f ρ) = (d j).map ρ
  | .prop j => ∀ ρ, n.prop (f ρ) ↔ (d j).prop ρ

/-- A substitution with right images. -/
structure Subst.Right (d : Nat → Sem) (free : Tree Nat) (f : Env → Env) (σ : Subst) : Prop where
  val : ∀ ρ v, (f ρ).val v =
    match lookupValue v σ.values with
    | some q => q.eval (vals d ρ)
    | none => ρ.val v
  vars : ∀ v q, lookupValue v σ.values = some q → mem σ.vars v = true
  closed : ∀ v q, lookupValue v σ.values = some q →
    ∀ ρ τ, q.eval (vals d ρ) = q.eval (vals d τ)
  images : ∀ i im, lookupImage i σ.images = some im → im.Right d f (d i)

section
variable {M : Model} {T : Tree Node} {d : Nat → Sem} {s : Nat} {free : Tree Nat}
  {f : Env → Env} {σ : Subst}

theorem untouched_same (hf : FreeRight free d) (hσ : σ.Right d free f) {i : Nat}
    (h : untouched free σ i = true) (ρ : Env) : (d i).Same (f ρ) ρ := by
  apply hf i
  intro v hv
  rw [hσ.val ρ v]
  split
  · rename_i q hq
    have h1 := hσ.vars v q hq
    have h2 : mem (Nat.land (free.get i) σ.vars) v = true := (mem_land _ _ _).2 ⟨hv, h1⟩
    rw [untouched, beq_iff] at h
    rw [h, mem_zero] at h2
    exact absurd h2 Bool.false_ne_true
  · rfl

theorem imageTerm_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {i : Nat} {p : Poly}
    (h : imageTerm free σ i = some p) (ρ : Env) : (d i).num (f ρ) = p.eval (vals d ρ) := by
  unfold imageTerm at h
  cases hu : untouched free σ i with
  | true =>
    rw [hu] at h
    cases h
    rw [Poly.eval_term]
    exact (untouched_same hf hσ hu ρ).1
  | false =>
    rw [hu] at h
    simp only [cond_false] at h
    split at h
    · rename_i q hq
      cases h
      exact hσ.images i _ hq ρ
    · rename_i j hj
      cases h
      rw [Poly.eval_term]
      exact hσ.images i _ hj ρ
    · cases h

theorem imageMap_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {i j : Nat}
    (h : imageMap free σ i = some j) (ρ : Env) : (d i).map (f ρ) = (d j).map ρ := by
  unfold imageMap at h
  cases hu : untouched free σ i with
  | true => rw [hu] at h; cases h; exact (untouched_same hf hσ hu ρ).2.1
  | false =>
    rw [hu] at h
    simp only [cond_false] at h
    split at h
    · rename_i k hk
      cases h
      exact hσ.images i _ hk ρ
    · cases h

theorem imageProp_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {i j : Nat}
    (h : imageProp free σ i = some j) (ρ : Env) : (d i).prop (f ρ) ↔ (d j).prop ρ := by
  unfold imageProp at h
  cases hu : untouched free σ i with
  | true => rw [hu] at h; cases h; rw [(untouched_same hf hσ hu ρ).2.2.1]
  | false =>
    rw [hu] at h
    simp only [cond_false] at h
    split at h
    · rename_i k hk
      cases h
      exact hσ.images i _ hk ρ
    · cases h

theorem imageMono_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {m : List Nat} {p : Poly}
    (h : imageMono free σ m = some p) (ρ : Env) :
    evalMono (vals d (f ρ)) m = p.eval (vals d ρ) := by
  induction m generalizing p with
  | nil =>
    cases h
    show (1 : Rat) = ((1 : Int) : Rat) / (((0 : Nat) : Rat) + 1)
    rw [Rat.div_def]
    push_cast
    grind
  | cons t ts ih =>
    rw [imageMono] at h
    split at h
    · rename_i p q hp hq
      cases h
      rw [Poly.eval_mul, ← ih hq, ← imageTerm_sound hf hσ hp ρ]
      rfl
    · cases h

theorem imageIPoly_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {p : IPoly} {q : Poly}
    (h : imageIPoly free σ p = some q) (ρ : Env) :
    p.eval (vals d (f ρ)) = q.eval (vals d ρ) := by
  induction p generalizing q with
  | const c =>
    cases h
    show (c : Rat) = (c : Rat) / (((0 : Nat) : Rat) + 1)
    rw [Rat.div_def]
    push_cast
    grind
  | cons c m r ih =>
    rw [imageIPoly] at h
    split at h
    · rename_i a b ha hb
      cases h
      rw [Poly.eval_add, Poly.eval_smul, ← ih hb, ← imageMono_sound hf hσ ha ρ]
      rfl
    · cases h

theorem eval_den (v : Nat → Rat) (q : Poly) (n : Nat) :
    Poly.eval v ⟨q.num, Poly.mulDm q.dm n⟩ = q.eval v / ((n : Rat) + 1) := by
  show q.num.eval v / (((Poly.mulDm q.dm n : Nat) : Rat) + 1) = q.num.eval v / _ / _
  rw [Poly.mulDm_cast, Rat.div_def, Rat.div_def, Rat.div_def, Rat.inv_mul_rev]
  grind

theorem imagePoly_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {p q : Poly}
    (h : imagePoly free σ p = some q) (ρ : Env) :
    p.eval (vals d (f ρ)) = q.eval (vals d ρ) := by
  rw [imagePoly] at h
  split at h
  · rename_i q' hq
    cases h
    rw [eval_den, ← imageIPoly_sound hf hσ hq ρ]
    rfl
  · cases h

theorem imagePolys_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {ps qs : List Poly}
    (h : imagePolys free σ ps = some qs) (ρ : Env) :
    evalPolys (vals d (f ρ)) ps = evalPolys (vals d ρ) qs := by
  induction ps generalizing qs with
  | nil => cases h; exact (rfl : ([] : List Rat) = [])
  | cons p ps ih =>
    rw [imagePolys] at h
    split at h
    · rename_i a b ha hb
      cases h
      exact List.cons_eq_cons.2 ⟨imagePoly_sound hf hσ ha ρ, ih hb⟩
    · cases h

theorem sameOpt_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {ps qs : List Poly}
    (h : sameOpt (imagePolys free σ ps) qs = true) (ρ : Env) :
    evalPolys (vals d (f ρ)) ps = evalPolys (vals d ρ) qs := by
  unfold sameOpt at h
  split at h
  · rename_i rs hr
    rw [imagePolys_sound hf hσ hr ρ, eval_sameAll h]
  · simp at h

theorem sameOpt1_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {p q : Poly}
    (h : sameOpt1 (imagePoly free σ p) q = true) (ρ : Env) :
    p.eval (vals d (f ρ)) = q.eval (vals d ρ) := by
  unfold sameOpt1 at h
  split at h
  · rename_i r hr
    rw [imagePoly_sound hf hσ hr ρ, Poly.eval_same h]
  · simp at h

theorem eqOpt_eq {i : Option Nat} {j : Nat} (h : eqOpt i j = true) : i = some j := by
  unfold eqOpt at h
  split at h
  · rw [beq_iff.1 h]
  · simp at h

theorem Srt.beq_eq {a b : Srt} (h : Srt.beq a b = true) : a = b := by
  cases a <;> cases b <;> first | rfl | simp [Srt.beq] at h

/-! ## Formulas -/

theorem opposite_sound (hT : Fits M T d) {i j : Nat} (h : opposite T i j = true) (ρ : Env) :
    (d i).prop ρ ↔ ¬ (d j).prop ρ := by
  unfold opposite at h
  have hi := hT i
  have hj := hT j
  split at h
  · rename_i h1 h2
    rw [h1] at hi; rw [h2] at hj
    rw [hi, hj]; simp [Node.sem]
  · rename_i h1 h2
    rw [h1] at hi; rw [h2] at hj
    rw [hi, hj]; simp [Node.sem]
  · rename_i k l h1 h2
    rw [h1] at hi; rw [h2] at hj
    cases hb : Nat.beq k j with
    | true => rw [hi, ← beq_iff.1 hb]; simp [Node.sem]
    | false =>
      rw [hb] at h
      rw [hj, beq_iff.1 (show Nat.beq l i = true from h)]
      exact ⟨fun h h' => h' h, fun h => Classical.byContradiction h⟩
  · rename_i k h1 _
    rw [h1] at hi
    rw [hi, ← beq_iff.1 h]; simp [Node.sem]
  · rename_i l h1 _
    rw [h1] at hj
    rw [hj, beq_iff.1 h]
    exact ⟨fun h h' => h' h, fun h => Classical.byContradiction h⟩
  · simp at h

theorem isTrue_sound (hT : Fits M T d) {i : Nat} (h : isTrue T i = true) (ρ : Env) :
    (d i).prop ρ := by
  unfold isTrue at h
  split at h
  · rename_i h1
    rw [hT i, h1]; exact trivial
  · simp at h

theorem isFalse_sound (hT : Fits M T d) {i : Nat} (h : isFalse T i = true) (ρ : Env) :
    ¬ (d i).prop ρ := by
  unfold isFalse at h
  split at h
  · rename_i h1
    rw [hT i, h1]; exact id
  · simp at h

theorem mem_single (i j : Nat) : mem (insert 0 i) j = true ↔ j = i := by
  rw [mem_insert, mem_zero]; simp

theorem conjuncts_sound (hT : Fits M T d) (i : Nat) (ρ : Env) :
    (d i).prop ρ ↔ ∀ j, mem (conjuncts T i) j = true → (d j).prop ρ := by
  unfold conjuncts
  split
  · rename_i h1
    rw [hT i, h1]
    exact ⟨fun _ j hj => by rw [mem_zero] at hj; exact absurd hj Bool.false_ne_true,
      fun _ => trivial⟩
  · rename_i as h1
    rw [hT i, h1]
    exact ⟨fun H j hj => H j ((mem_mask as j).1 hj), fun H j hj => H j ((mem_mask as j).2 hj)⟩
  · exact ⟨fun H j hj => by rw [(mem_single i j).1 hj]; exact H, fun H => H i ((mem_single i i).2 rfl)⟩

theorem disjuncts_sound (hT : Fits M T d) (i : Nat) (ρ : Env) :
    (d i).prop ρ ↔ ∃ j, mem (disjuncts T i) j = true ∧ (d j).prop ρ := by
  unfold disjuncts
  split
  · rename_i h1
    rw [hT i, h1]
    exact ⟨fun h => h.elim, fun ⟨j, hj, _⟩ => by
      rw [mem_zero] at hj; exact absurd hj Bool.false_ne_true⟩
  · rename_i as h1
    rw [hT i, h1]
    exact ⟨fun ⟨j, hj, H⟩ => ⟨j, (mem_mask as j).2 hj, H⟩,
      fun ⟨j, hj, H⟩ => ⟨j, (mem_mask as j).1 hj, H⟩⟩
  · exact ⟨fun H => ⟨i, (mem_single i i).2 rfl, H⟩,
      fun ⟨j, hj, H⟩ => by rw [(mem_single i j).1 hj] at H; exact H⟩

theorem mem_unions (f : Nat → Nat) (is : List Nat) (j : Nat) :
    mem (unions f is) j = true ↔ ∃ i ∈ is, mem (f i) j = true := by
  induction is with
  | nil => simp [unions, mem_zero]
  | cons i is ih => rw [unions, mem_lor, ih]; simp

theorem isAnd_sound (hT : Fits M T d) {js : List Nat} {j : Nat} (h : isAnd T js j = true)
    (ρ : Env) : (∀ i ∈ js, (d i).prop ρ) ↔ (d j).prop ρ := by
  unfold isAnd at h
  cases hj : isFalse T j with
  | true =>
    rw [hj] at h
    obtain ⟨i, hi, hfi⟩ := (anyB_iff _ _).1 h
    exact ⟨fun H => absurd (H i hi) (isFalse_sound hT hfi ρ),
      fun H => absurd H (isFalse_sound hT hj ρ)⟩
  | false =>
    rw [hj] at h
    have e := beq_iff.1 h
    rw [conjuncts_sound hT j ρ, ← e]
    simp only [mem_unions]
    constructor
    · rintro H k ⟨i, hi, hk⟩
      exact (conjuncts_sound hT i ρ).1 (H i hi) k hk
    · intro H i hi
      exact (conjuncts_sound hT i ρ).2 fun k hk => H k ⟨i, hi, hk⟩

theorem isOr_sound (hT : Fits M T d) {js : List Nat} {j : Nat} (h : isOr T js j = true)
    (ρ : Env) : (∃ i ∈ js, (d i).prop ρ) ↔ (d j).prop ρ := by
  unfold isOr at h
  cases hj : isTrue T j with
  | true =>
    rw [hj] at h
    obtain ⟨i, hi, hti⟩ := (anyB_iff _ _).1 h
    exact ⟨fun _ => isTrue_sound hT hj ρ, fun _ => ⟨i, hi, isTrue_sound hT hti ρ⟩⟩
  | false =>
    rw [hj] at h
    have e := beq_iff.1 h
    rw [disjuncts_sound hT j ρ, ← e]
    simp only [mem_unions]
    constructor
    · rintro ⟨i, hi, H⟩
      obtain ⟨k, hk, hp⟩ := (disjuncts_sound hT i ρ).1 H
      exact ⟨k, ⟨i, hi, hk⟩, hp⟩
    · rintro ⟨k, ⟨i, hi, hk⟩, hp⟩
      exact ⟨i, hi, (disjuncts_sound hT i ρ).2 ⟨k, hk, hp⟩⟩

theorem isIff_sound (hT : Fits M T d) {a b j : Nat} (h : isIff T a b j = true) (ρ : Env) :
    ((d a).prop ρ ↔ (d b).prop ρ) ↔ (d j).prop ρ := by
  unfold isIff at h
  cases ha : isTrue T a with
  | true =>
    rw [ha] at h
    rw [← beq_iff.1 (show Nat.beq b j = true from h)]
    have := isTrue_sound hT ha ρ
    simp [this]
  | false =>
  rw [ha] at h
  cases hb : isTrue T b with
  | true =>
    rw [hb] at h
    rw [← beq_iff.1 (show Nat.beq a j = true from h)]
    have := isTrue_sound hT hb ρ
    simp [this]
  | false =>
  rw [hb] at h
  cases ha' : isFalse T a with
  | true =>
    rw [ha'] at h
    have h1 := opposite_sound hT (show opposite T b j = true from h) ρ
    have h2 := isFalse_sound hT ha' ρ
    rw [h1]
    by_cases hp : (d j).prop ρ <;> simp [h2, hp]
  | false =>
  rw [ha'] at h
  cases hb' : isFalse T b with
  | true =>
    rw [hb'] at h
    have h1 := opposite_sound hT (show opposite T a j = true from h) ρ
    have h2 := isFalse_sound hT hb' ρ
    rw [h1]
    by_cases hp : (d j).prop ρ <;> simp [h2, hp]
  | false =>
  rw [hb'] at h
  simp only [cond_false] at h
  have hj := hT j
  split at h
  · rename_i h1
    rw [h1] at hj
    rw [beq_iff.1 h, hj]
    simp [Node.sem]
  · rename_i c e h1
    rw [h1] at hj
    rw [hj]
    cases hac : Nat.beq a c with
    | true =>
      rw [hac] at h
      rw [beq_iff.1 hac, beq_iff.1 (show Nat.beq b e = true from h)]
      exact Iff.rfl
    | false =>
      rw [hac] at h
      simp only [cond_false] at h
      rw [cond_and] at h
      rw [beq_iff.1 h.1, beq_iff.1 h.2]
      exact ⟨fun h => h.symm, fun h => h.symm⟩
  · simp at h

theorem imageProps_sound (hf : FreeRight free d) (hσ : σ.Right d free f) {is js : List Nat}
    (h : imageProps free σ is = some js) (ρ : Env) :
    ((∀ i ∈ is, (d i).prop (f ρ)) ↔ ∀ j ∈ js, (d j).prop ρ) ∧
      ((∃ i ∈ is, (d i).prop (f ρ)) ↔ ∃ j ∈ js, (d j).prop ρ) := by
  induction is generalizing js with
  | nil => cases h; simp
  | cons i is ih =>
    rw [imageProps] at h
    split at h
    · rename_i a b ha hb
      cases h
      have h1 := imageProp_sound hf hσ ha ρ
      have h2 := ih hb
      simp only [List.mem_cons, forall_eq_or_imp, exists_eq_or_imp]
      exact ⟨and_congr h1 h2.1, or_congr h1 h2.2⟩
    · cases h

theorem mapIteIs_eq {n : Node} {c t e : Nat} (h : mapIteIs n c t e = true) : n = .mapIte c t e := by
  unfold mapIteIs at h
  split at h
  · rw [cond_and, cond_and] at h
    rw [beq_iff.1 h.1, beq_iff.1 h.2.1, beq_iff.1 h.2.2]
  · simp at h

theorem Sem.num_mk (a : Env → Rat) : ({ num := a } : Sem).num = a := rfl

/-- Substituted variables are not captured by a quantifier over other variables. -/
theorem override_subst (hσ : σ.Right d free f) {vs : List Nat}
    (h : Nat.beq (Nat.land (mask vs) σ.vars) 0 = true) (ρ v : Env) :
    f (ρ.override vs v) = (f ρ).override vs v := by
  have key : ∀ x, (f (ρ.override vs v)).val x = ((f ρ).override vs v).val x := by
    intro x
    show _ = if x ∈ vs then v.val x else (f ρ).val x
    rw [hσ.val, hσ.val]
    split
    · rename_i q hq
      have h1 := hσ.vars x q hq
      have hx : x ∉ vs := by
        intro hx
        have h2 : mem (Nat.land (mask vs) σ.vars) x = true :=
          (mem_land _ _ _).2 ⟨(mem_mask vs x).2 hx, h1⟩
        rw [beq_iff.1 h, mem_zero] at h2
        exact absurd h2 Bool.false_ne_true
      rw [if_neg hx]
      exact hσ.closed x q hq _ _
    · rfl
  cases hA : f (ρ.override vs v) with
  | mk a ha =>
    cases hB : (f ρ).override vs v with
    | mk b hb =>
      have : a = b := by
        funext x
        have := key x
        rw [hA, hB] at this
        exact this
      subst this
      rfl

open Classical in
theorem imageOk_sound (hT : Fits M T d) (hs : IntRight s d) (hf : FreeRight free d)
    (hσ : σ.Right d free f) {n : Node} {im : Image} (h : imageOk T s free σ n im = true) :
    im.Right d f (n.sem M d) := by
  unfold imageOk at h
  split at h
  · -- bound variable
    rename_i v p
    split at h
    · rename_i q hq
      intro ρ
      show (f ρ).val v = _
      rw [hσ.val, hq, ← Poly.eval_same h]
    · simp at h
  · -- application
    rename_i t g args j
    split at h
    · rename_i t' g' args' hj
      rw [cond_and, cond_and] at h
      have e1 := Srt.beq_eq h.1
      have e2 := beq_iff.1 h.2.1
      subst e1; subst e2
      intro ρ
      have e3 := sameOpt_sound hf hσ h.2.2 ρ
      rw [hT j, hj]
      cases t
      · show ((M.intFun g (evalPolys (vals d (f ρ)) args) : Int) : Rat)
          = (M.intFun g (evalPolys (vals d ρ) args') : Int)
        rw [e3]
      · show M.ratFun g (evalPolys (vals d (f ρ)) args) = M.ratFun g (evalPolys (vals d ρ) args')
        rw [e3]
    · simp at h
  · -- lookup
    rename_i m key j
    split at h
    · rename_i m' key' hj
      rw [cond_and] at h
      intro ρ
      rw [hT j, hj]
      show ((d m).map (f ρ)).get (evalPolys (vals d (f ρ)) key)
        = ((d m').map ρ).get (evalPolys (vals d ρ) key')
      rw [imageMap_sound hf hσ (eqOpt_eq h.1) ρ, sameOpt_sound hf hσ h.2 ρ]
    · simp at h
  · -- lookup that simplifies
    rename_i m key p
    split at h
    · rename_i m' hm
      intro ρ
      show ((d m).map (f ρ)).get (evalPolys (vals d (f ρ)) key) = _
      rw [imageMap_sound hf hσ hm ρ, hT m']
      split at h
      · rename_i b key' v hj
        rw [cond_and] at h
        rw [hj, sameOpt_sound hf hσ h.1 ρ, ← Poly.eval_same h.2]
        exact FMap.get_store_same _ _ _
      · rename_i hj
        rw [hj, ← Poly.eval_same h, Poly.eval_zero]
        rfl
      · simp at h
    · simp at h
  · -- sum
    rename_i m j
    split at h
    · rename_i m' hj
      intro ρ
      rw [hT j, hj]
      show ((d m).map (f ρ)).sum = ((d m').map ρ).sum
      rw [imageMap_sound hf hσ (eqOpt_eq h) ρ]
    · simp at h
  · -- sum that simplifies
    rename_i m p
    split at h
    · rename_i m' hm
      intro ρ
      show ((d m).map (f ρ)).sum = _
      rw [imageMap_sound hf hσ hm ρ, hT m']
      split at h
      · rename_i hj
        rw [hj, ← Poly.eval_same h, Poly.eval_zero]
        rfl
      · simp at h
    · simp at h
  · -- conditional
    rename_i c t e j
    split at h
    · rename_i c' t' e' hj
      split at h
      · rename_i b hb
        intro ρ
        have hc := imageProp_sound hf hσ hb ρ
        rw [hT j, hj]
        show (if (d c).prop (f ρ) then t.eval (vals d (f ρ)) else e.eval (vals d (f ρ)))
          = if (d c').prop ρ then t'.eval (vals d ρ) else e'.eval (vals d ρ)
        cases hbc : Nat.beq b c' with
        | true =>
          rw [hbc] at h
          simp only [cond_true] at h
          rw [cond_and] at h
          rw [sameOpt1_sound hf hσ h.1 ρ, sameOpt1_sound hf hσ h.2 ρ]
          rw [beq_iff.1 hbc] at hc
          by_cases hp : (d c').prop ρ
          · rw [if_pos hp, if_pos (hc.2 hp)]
          · rw [if_neg hp, if_neg fun h => hp (hc.1 h)]
        | false =>
          rw [hbc] at h
          simp only [cond_false] at h
          rw [cond_and, cond_and] at h
          have ho := opposite_sound hT h.1 ρ
          rw [sameOpt1_sound hf hσ h.2.1 ρ, sameOpt1_sound hf hσ h.2.2 ρ]
          rw [ho] at hc
          by_cases hp : (d c').prop ρ
          · rw [if_pos hp, if_neg fun h => hc.1 h hp]
          · rw [if_neg hp, if_pos (hc.2 hp)]
      · simp at h
    · simp at h
  · -- conditional that simplifies
    rename_i c t e p
    split at h
    · rename_i b hb
      intro ρ
      have hc := imageProp_sound hf hσ hb ρ
      rw [cond_and] at h
      show (if (d c).prop (f ρ) then t.eval (vals d (f ρ)) else e.eval (vals d (f ρ))) = _
      by_cases hp : (d c).prop (f ρ)
      · rw [if_pos hp]
        cases hfb : isFalse T b with
        | true => exact absurd (hc.1 hp) (isFalse_sound hT hfb ρ)
        | false => rw [hfb] at h; exact sameOpt1_sound hf hσ h.1 ρ
      · rw [if_neg hp]
        cases htb : isTrue T b with
        | true => exact absurd (hc.2 (isTrue_sound hT htb ρ)) hp
        | false => rw [htb] at h; exact sameOpt1_sound hf hσ h.2 ρ
    · simp at h
  · -- quotient
    rename_i a b j
    split at h
    · rename_i a' b' hj
      rw [cond_and] at h
      intro ρ
      rw [hT j, hj]
      show ((M.div (a.eval (vals d (f ρ))) (b.eval (vals d (f ρ))) : Int) : Rat)
        = (M.div (a'.eval (vals d ρ)) (b'.eval (vals d ρ)) : Int)
      rw [sameOpt1_sound hf hσ h.1 ρ, sameOpt1_sound hf hσ h.2 ρ]
    · simp at h
  · -- remainder
    rename_i a b j
    split at h
    · rename_i a' b' hj
      rw [cond_and] at h
      intro ρ
      rw [hT j, hj]
      show ((M.rem (a.eval (vals d (f ρ))) (b.eval (vals d (f ρ))) : Int) : Rat)
        = (M.rem (a'.eval (vals d ρ)) (b'.eval (vals d ρ)) : Int)
      rw [sameOpt1_sound hf hσ h.1 ρ, sameOpt1_sound hf hσ h.2 ρ]
    · simp at h
  · -- update
    rename_i m key v j
    split at h
    · rename_i m' key' v' hj
      rw [cond_and, cond_and] at h
      intro ρ
      rw [hT j, hj]
      show ((d m).map (f ρ)).store (evalPolys (vals d (f ρ)) key) (v.eval (vals d (f ρ)))
        = ((d m').map ρ).store (evalPolys (vals d ρ) key') (v'.eval (vals d ρ))
      rw [imageMap_sound hf hσ (eqOpt_eq h.1) ρ, sameOpt_sound hf hσ h.2.1 ρ,
        sameOpt1_sound hf hσ h.2.2 ρ]
    · simp at h
  · -- conditional map
    rename_i c t e j
    split at h
    · rename_i b t' e' hb ht he
      intro ρ
      have hc := imageProp_sound hf hσ hb ρ
      show (if (d c).prop (f ρ) then (d t).map (f ρ) else (d e).map (f ρ)) = _
      rw [imageMap_sound hf hσ ht ρ, imageMap_sound hf hσ he ρ]
      have hite : mapIteIs (T.get j) b t' e' = true →
          (if (d c).prop (f ρ) then (d t').map ρ else (d e').map ρ) = (d j).map ρ := by
        intro h
        rw [hT j, mapIteIs_eq h]
        show _ = if (d b).prop ρ then (d t').map ρ else (d e').map ρ
        by_cases hp : (d c).prop (f ρ)
        · rw [if_pos hp, if_pos (hc.1 hp)]
        · rw [if_neg hp, if_neg fun h => hp (hc.2 h)]
      cases h1 : (bif isFalse T b then true else Nat.beq t' j) with
      | false => rw [h1] at h; exact hite h
      | true =>
        cases h2 : (bif isTrue T b then true else Nat.beq e' j) with
        | false => rw [h1, h2] at h; exact hite h
        | true =>
          by_cases hp : (d c).prop (f ρ)
          · rw [if_pos hp]
            cases hfb : isFalse T b with
            | true => exact absurd (hc.1 hp) (isFalse_sound hT hfb ρ)
            | false => rw [hfb] at h1; rw [beq_iff.1 (show Nat.beq t' j = true from h1)]
          · rw [if_neg hp]
            cases htb : isTrue T b with
            | true => exact absurd (hc.2 (isTrue_sound hT htb ρ)) hp
            | false => rw [htb] at h2; rw [beq_iff.1 (show Nat.beq e' j = true from h2)]
    · simp at h
  · -- p ≤ 0
    rename_i p j
    split at h
    · rename_i q hq
      intro ρ
      have h1 := leLit_sound hT hs h ρ
      have hk := Q.pos_of_nat q.dm
      rw [Poly.num_eq, Q.mul_nonpos_left hk, ← imageIPoly_sound hf hσ hq ρ] at h1
      exact h1.symm
    · simp at h
  · -- p = 0
    rename_i p j
    split at h
    · rename_i q hq
      intro ρ
      have h1 := eqLit_sound hT hs h ρ
      have hk := Q.pos_of_nat q.dm
      rw [Poly.num_eq, Q.mul_eq_zero_left hk, ← imageIPoly_sound hf hσ hq ρ] at h1
      exact h1.symm
    · simp at h
  · -- predicate
    rename_i p args j
    split at h
    · rename_i p' args' hj
      rw [cond_and] at h
      have e := beq_iff.1 h.1
      subst e
      intro ρ
      rw [hT j, hj]
      show M.pred p (evalPolys (vals d (f ρ)) args) ↔ M.pred p (evalPolys (vals d ρ) args')
      rw [sameOpt_sound hf hσ h.2 ρ]
    · simp at h
  · -- negation
    rename_i a j
    split at h
    · rename_i b hb
      intro ρ
      have h1 := imageProp_sound hf hσ hb ρ
      have h2 := opposite_sound hT h ρ
      show ¬ (d a).prop (f ρ) ↔ _
      rw [h1, h2]
      exact ⟨fun h => Classical.byContradiction h, fun h h' => h' h⟩
    · simp at h
  · -- conjunction
    rename_i as j
    split at h
    · rename_i js hjs
      intro ρ
      show (∀ a ∈ as, (d a).prop (f ρ)) ↔ _
      rw [(imageProps_sound hf hσ hjs ρ).1, isAnd_sound hT h ρ]
    · simp at h
  · -- disjunction
    rename_i as j
    split at h
    · rename_i js hjs
      intro ρ
      show (∃ a ∈ as, (d a).prop (f ρ)) ↔ _
      rw [(imageProps_sound hf hσ hjs ρ).2, isOr_sound hT h ρ]
    · simp at h
  · -- equivalence
    rename_i a b j
    split at h
    · rename_i x y hx hy
      intro ρ
      show ((d a).prop (f ρ) ↔ (d b).prop (f ρ)) ↔ _
      rw [imageProp_sound hf hσ hx ρ, imageProp_sound hf hσ hy ρ, isIff_sound hT h ρ]
    · simp at h
  · -- quantifier
    rename_i vs body j
    rw [cond_and] at h
    have hov := fun ρ v => override_subst hσ h.1 ρ v
    replace h := h.2
    split at h
    · rename_i b hb
      intro ρ
      have hbody : ∀ v, (d body).prop ((f ρ).override vs v) ↔ (d b).prop (ρ.override vs v) := by
        intro v
        rw [← hov ρ v]
        exact imageProp_sound hf hσ hb _
      show (∀ v : Env, (d body).prop ((f ρ).override vs v)) ↔ _
      rw [hT j]
      split at h
      · rename_i vs' body' hj
        rw [cond_and] at h
        rw [hj, ← eqNats_eq h.1, ← beq_iff.1 h.2]
        exact forall_congr' hbody
      · rename_i hj
        rw [hj]
        have hb' : ∀ τ, (d b).prop τ := fun τ => by rw [beq_iff.1 h, hT j, hj]; exact trivial
        exact ⟨fun _ => trivial, fun _ v => (hbody v).2 (hb' _)⟩
      · rename_i hj
        rw [hj]
        have hb' : ∀ τ, ¬ (d b).prop τ := fun τ => by rw [beq_iff.1 h, hT j, hj]; exact id
        exact ⟨fun H => hb' _ ((hbody Env.zero).1 (H Env.zero)), fun H => H.elim⟩
      · simp at h
    · simp at h
  · simp at h

theorem runSteps_sound (hT : Fits M T d) (hs : IntRight s d) (hf : FreeRight free d)
    (steps : List Step) (hσ : σ.Right d free f) {τ : Subst}
    (h : runSteps T s free steps σ = some τ) : τ.Right d free f := by
  induction steps generalizing σ with
  | nil => cases h; exact hσ
  | cons st rest ih =>
    rw [runSteps] at h
    cases ho : imageOk T s free σ (T.get st.i) st.image with
    | false => rw [ho] at h; cases h
    | true =>
      rw [ho] at h
      refine ih (σ := ⟨σ.values, σ.vars, st :: σ.images⟩)
        ⟨hσ.val, hσ.vars, hσ.closed, fun i im hi => ?_⟩ h
      obtain ⟨k, imk⟩ := st
      rw [show lookupImage i (⟨k, imk⟩ :: σ.images)
        = bif Nat.beq i k then some imk else lookupImage i σ.images from rfl] at hi
      cases hik : Nat.beq i k with
      | true =>
        rw [hik] at hi
        cases hi
        rw [beq_iff.1 hik, hT k]
        exact imageOk_sound hT hs hf hσ ho
      | false => rw [hik] at hi; exact hσ.images i im hi

theorem substitutes_sound (hT : Fits M T d) (hs : IntRight s d) (hf : FreeRight free d)
    (hσ : σ.Right d free f) {steps : List Step} {body g : Nat}
    (h : substitutes T s free σ steps body g = true) (ρ : Env) :
    (d body).prop (f ρ) ↔ (d g).prop ρ := by
  unfold substitutes at h
  split at h
  · rename_i τ hτ
    exact imageProp_sound hf (runSteps_sound hT hs hf steps hσ hτ) (eqOpt_eq h) ρ
  · simp at h

end
end Kotodama
