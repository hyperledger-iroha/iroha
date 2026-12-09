import Kotodama.SubstSound
import Kotodama.FarkasSound

/-!
# A checked certificate proves the obligation
-/

namespace Kotodama

section
variable {M : Model} {T : Tree Node} {d : Nat → Sem} {s : Nat} {free : Tree Nat}

/-! ## Lookups and sums -/

theorem findSelect_sound (hT : Fits M T d) {m : Nat} {key : List Poly} {c : Found} {p : Poly}
    (h : findSelect T m key c = some p) (ρ : Env) :
    p.eval (vals d ρ) = ((d m).map ρ).get (evalPolys (vals d ρ) key) := by
  unfold findSelect at h
  split at h
  · rename_i j
    split at h
    · rename_i m' key' hj
      cases hm : Nat.beq m m' with
      | false => rw [hm] at h; cases h
      | true =>
        rw [hm] at h
        cases hk : sameAll key key' with
        | false => rw [hk] at h; cases h
        | true =>
          rw [hk] at h
          cases h
          rw [Poly.eval_term]
          show (d j).num ρ = _
          rw [hT j, hj, beq_iff.1 hm, eval_sameAll hk]
          rfl
    · cases h
  · split at h
    · rename_i b key' v hm
      cases hk : sameAll key key' with
      | false => rw [hk] at h; cases h
      | true =>
        rw [hk] at h
        cases h
        rw [hT m, hm, eval_sameAll hk]
        exact (FMap.get_store_same _ _ _).symm
    · cases h
  · split at h
    · rename_i hm
      cases h
      rw [hT m, hm, Poly.eval_zero]
      rfl
    · cases h

theorem findSum_sound (hT : Fits M T d) {m : Nat} {c : Found} {p : Poly}
    (h : findSum T m c = some p) (ρ : Env) : p.eval (vals d ρ) = ((d m).map ρ).sum := by
  unfold findSum at h
  split at h
  · rename_i j
    split at h
    · rename_i m' hj
      cases hm : Nat.beq m m' with
      | false => rw [hm] at h; cases h
      | true =>
        rw [hm] at h
        cases h
        rw [Poly.eval_term]
        show (d j).num ρ = _
        rw [hT j, hj, beq_iff.1 hm]
        rfl
    · cases h
  · split at h
    · rename_i hm
      cases h
      rw [hT m, hm, Poly.eval_zero]
      rfl
    · cases h
  · cases h

/-! ## Sum bounds -/

/-- The key of a lookup. -/
noncomputable def keyOf (T : Tree Node) (t : Nat) : List Poly :=
  match T.get t with
  | .select _ key => key
  | _ => []

theorem pairsWith_sound (hT : Fits M T d) (hs : IntRight s d) {key : List Poly} {ts : List Nat}
    {lits rest : List (List Lit)} (h : pairsWith T s key ts lits = some rest) (ρ : Env) :
    (∀ ls ∈ rest, ls ∈ lits) ∧
      ((∀ ls ∈ lits, ¬ ∀ l ∈ ls, l.holds d ρ) →
        ∀ t ∈ ts, evalPolys (vals d ρ) key ≠ evalPolys (vals d ρ) (keyOf T t)) := by
  induction ts generalizing lits with
  | nil => cases h; exact ⟨fun _ h => h, fun _ t ht => by simp at ht⟩
  | cons t ts ih =>
    cases lits with
    | nil => cases h
    | cons ls lits =>
      rw [pairsWith] at h
      split at h
      · rename_i m' key' ht
        cases he : eqTuple T s key key' ls with
        | false => rw [he] at h; cases h
        | true =>
          rw [he] at h
          obtain ⟨h1, h2⟩ := ih h
          refine ⟨fun x hx => List.mem_cons_of_mem _ (h1 x hx), fun H => ?_⟩
          have hk : keyOf T t = key' := by rw [keyOf, ht]
          intro u hu
          rcases List.mem_cons.1 hu with rfl | hu
          · rw [hk]
            intro heq
            exact H ls (by simp) ((eqTuple_sound hT hs he ρ).2 heq)
          · exact h2 (fun x hx => H x (List.mem_cons_of_mem _ hx)) u hu
      · cases h

theorem pairs_sound (hT : Fits M T d) (hs : IntRight s d) {ts : List Nat}
    {lits : List (List Lit)} (h : pairs T s ts lits = true) (ρ : Env)
    (H : ∀ ls ∈ lits, ¬ ∀ l ∈ ls, l.holds d ρ) :
    (ts.map fun t => evalPolys (vals d ρ) (keyOf T t)).Pairwise (· ≠ ·) := by
  induction ts generalizing lits with
  | nil => exact List.Pairwise.nil
  | cons t ts ih =>
    rw [pairs] at h
    split at h
    · rename_i m key ht
      split at h
      · rename_i rest hr
        obtain ⟨h1, h2⟩ := pairsWith_sound hT hs hr ρ
        have hk : keyOf T t = key := by rw [keyOf, ht]
        rw [List.map_cons, List.pairwise_cons]
        refine ⟨?_, ih h fun ls hls => H ls (h1 ls hls)⟩
        intro k hk'
        obtain ⟨u, hu, rfl⟩ := List.mem_map.1 hk'
        rw [hk]
        exact h2 H u hu
      · simp at h
    · simp at h

theorem sumTerms_eval (hT : Fits M T d) {m : Nat} {ts : List Nat}
    (h : ∀ t ∈ ts, isSelectOf T m t = true) (ρ : Env) :
    (sumTerms ts).eval (vals d ρ)
      = FMap.total ((d m).map ρ).get (ts.map fun t => evalPolys (vals d ρ) (keyOf T t)) := by
  induction ts with
  | nil => show ((0 : Int) : Rat) = 0; rfl
  | cons t ts ih =>
    rw [sumTerms, IPoly.eval_add, IPoly.eval_term, ih fun u hu => h u (by simp [hu])]
    rw [List.map_cons, FMap.total]
    congr 1
    have ht := h t (by simp)
    unfold isSelectOf at ht
    split at ht
    · rename_i m' key hk
      show (d t).num ρ = _
      rw [keyOf, hk, hT t, hk, beq_iff.1 ht]
      rfl
    · simp at ht

/-! ## Values of instances -/

theorem eval_closed (hf : FreeRight free d) {p : IPoly} (h : p.closed free = true) (ρ τ : Env) :
    p.eval (vals d ρ) = p.eval (vals d τ) :=
  IPoly.eval_refs (IPoly.refs_of_closed h) fun i hi =>
    (hf i ρ τ fun v hv => by rw [hi, mem_zero] at hv; exact absurd hv Bool.false_ne_true).1

theorem mem_valueVars {v : Nat} {q : Poly} {values : List (Nat × Poly)}
    (h : lookupValue v values = some q) : v ∈ valueVars values := by
  induction values with
  | nil => cases h
  | cons e rest ih =>
    obtain ⟨w, p⟩ := e
    rw [lookupValue] at h
    cases hb : Nat.beq v w with
    | true => rw [beq_iff.1 hb]; simp [valueVars]
    | false => rw [hb] at h; simp [valueVars, ih h]

theorem lookupValue_ne {v : Nat} {values : List (Nat × Poly)} (h : v ∈ valueVars values) :
    lookupValue v values ≠ none := by
  induction values with
  | nil => simp [valueVars] at h
  | cons e rest ih =>
    obtain ⟨w, p⟩ := e
    rw [lookupValue]
    cases hb : Nat.beq v w with
    | true => simp
    | false =>
      refine ih ?_
      rcases List.mem_cons.1 h with rfl | h
      · rw [beq_iff.2 rfl] at hb; cases hb
      · exact h

theorem valuesOk_sound (hs : IntRight s d) (hf : FreeRight free d) {values : List (Nat × Poly)}
    (h : valuesOk s free values = true) {v : Nat} {q : Poly}
    (hv : lookupValue v values = some q) :
    (∀ ρ τ, q.eval (vals d ρ) = q.eval (vals d τ)) ∧
      (v % 2 = 0 → ∀ ρ, IsInt (q.eval (vals d ρ))) := by
  induction values with
  | nil => cases hv
  | cons e rest ih =>
    obtain ⟨w, p⟩ := e
    rw [valuesOk, cond_and, cond_and] at h
    rw [lookupValue] at hv
    cases hb : Nat.beq v w with
    | false => rw [hb] at hv; exact ih h.2.2 hv
    | true =>
      rw [hb] at hv
      cases hv
      refine ⟨fun ρ τ => ?_, fun he ρ => ?_⟩
      · rw [Poly.eval, Poly.eval, eval_closed hf h.1 ρ τ]
      · have h2 := h.2.1
        have he' : Nat.beq (Nat.mod w 2) 0 = true := by
          rw [← beq_iff.1 hb]; exact beq_iff.2 he
        rw [he'] at h2
        exact Poly.eval_int (fun i hi => (hs i hi ρ).1) h2

/-- The substituted environment. -/
noncomputable def substEnv (d : Nat → Sem) (values : List (Nat × Poly))
    (hi : ∀ v q, lookupValue v values = some q → v % 2 = 0 → ∀ ρ, IsInt (q.eval (vals d ρ)))
    (ρ : Env) : Env where
  val v := match lookupValue v values with
    | some q => q.eval (vals d ρ)
    | none => ρ.val v
  int v hv := by
    show IsInt (match lookupValue v values with
      | some q => q.eval (vals d ρ)
      | none => ρ.val v)
    split
    · rename_i q hq; exact hi v q hq hv ρ
    · exact ρ.int v hv

theorem Env.ext {ρ τ : Env} (h : ∀ v, ρ.val v = τ.val v) : ρ = τ := by
  cases ρ with
  | mk a ha =>
    cases τ with
    | mk b hb =>
      have : a = b := funext h
      subst this
      rfl

theorem witnessesOk_sound (hT : Fits M T d) (hf : FreeRight free d) {f : Nat}
    {values : List (Nat × Nat)} (h : witnessesOk T free f values = true) {v : Nat} {q : Poly}
    (hv : lookupValue v (witnessValues values) = some q) :
    (∀ ρ, q.eval (vals d ρ) = ((d f).wit ρ).val v) ∧
      (∀ ρ τ, q.eval (vals d ρ) = q.eval (vals d τ)) := by
  induction values with
  | nil => cases hv
  | cons e rest ih =>
    obtain ⟨u, w⟩ := e
    rw [witnessesOk] at h
    split at h
    · rename_i f' v' hw
      rw [cond_and, cond_and, cond_and] at h
      rw [witnessValues, lookupValue] at hv
      cases hb : Nat.beq v u with
      | false => rw [hb] at hv; exact ih h.2.2.2 hv
      | true =>
        rw [hb] at hv
        cases hv
        constructor
        · intro ρ
          rw [Poly.eval_term]
          show (d w).num ρ = _
          rw [hT w, hw, beq_iff.1 h.1, beq_iff.1 hb, beq_iff.1 h.2.1]
          rfl
        · intro ρ τ
          rw [Poly.eval_term, Poly.eval_term]
          exact (hf w ρ τ fun x hx => by
            rw [beq_iff.1 h.2.2.1, mem_zero] at hx; exact absurd hx Bool.false_ne_true).1
    · simp at h

theorem override_zero {p : Env → Prop} (h : p (failure p)) (v : Env) : p v := by
  unfold failure at h
  split at h
  · rename_i hex
    exact absurd h (Classical.choose_spec hex)
  · rename_i hex
    exact Classical.byContradiction fun hp => hex ⟨v, hp⟩

/-! ## Division -/

theorem tdiv_facts (a b : Int) (hb : b ≠ 0) :
    a = Int.tdiv a b * b + Int.tmod a b ∧
    ((0 ≤ a ∧ 0 ≤ Int.tmod a b) ∨ (a ≤ 0 ∧ Int.tmod a b ≤ 0)) ∧
    (0 < b → Int.tmod a b < b ∧ -Int.tmod a b < b) ∧
    (b < 0 → Int.tmod a b < -b ∧ -Int.tmod a b < -b) := by
  have h1 := Int.tdiv_mul_add_tmod a b
  have h3 : (Int.tmod a b).natAbs < b.natAbs := by
    rw [Int.natAbs_tmod]
    exact Nat.mod_lt _ (by omega)
  refine ⟨h1.symm, ?_, fun _ => by omega, fun _ => by omega⟩
  by_cases ha : 0 ≤ a
  · exact .inl ⟨ha, Int.tmod_nonneg b ha⟩
  · refine .inr ⟨by omega, ?_⟩
    have := Int.tmod_nonneg b (a := -a) (by omega)
    rw [Int.neg_tmod] at this
    omega

theorem ok_bif {b x : Bool} (h : (bif b then x else false) = true) : b = true ∧ x = true :=
  cond_and.1 h

/-! ## Lemmas -/

theorem Lemma.sound (hT : Fits M T d) (hs : IntRight s d) (hf : FreeRight free d) {l : Lemma}
    (h : l.ok T s free = true) (ρ : Env) : (l.form T).holds d ρ := by
  cases l with
  | trivial => trivial
  | trichotomy a below above =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i p hp
      rw [cond_and] at h
      have h1 := ltLit_sound hT hs h.1 ρ
      have h2 := ltLit_sound hT hs h.2 ρ
      show below.holds d ρ ∨ (d a).prop ρ ∨ above.holds d ρ
      rw [h1, h2, hT a, hp, IPoly.eval_neg]
      show _ ∨ p.eval (vals d ρ) = 0 ∨ _
      grind
    · simp at h
  | ite t l1 l2 =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i c p q ht
      rw [cond_and] at h
      have h1 := eqLit_diff hT hs h.1 ρ
      have h2 := eqLit_diff hT hs h.2 ρ
      simp only [Lemma.form, ht]
      show (¬ (d c).prop ρ ∨ l1.holds d ρ) ∧ ((d c).prop ρ ∨ l2.holds d ρ)
      rw [h1, h2, Poly.eval_term]
      have e : vals d ρ t = ((T.get t).sem M d).num ρ := by rw [← hT t]; rfl
      rw [e, ht]
      by_cases hc : (d c).prop ρ
      · exact ⟨.inr (if_pos hc), .inl hc⟩
      · exact ⟨.inl hc, .inr (if_neg hc)⟩
    · simp at h
  | congr t u ls l =>
    simp only [Lemma.ok] at h
    rw [cond_and] at h
    have h1 := eqLit_diff hT hs h.1 ρ
    rw [Poly.eval_term, Poly.eval_term] at h1
    have et : vals d ρ t = ((T.get t).sem M d).num ρ := by rw [← hT t]; rfl
    have eu : vals d ρ u = ((T.get u).sem M d).num ρ := by rw [← hT u]; rfl
    rw [et, eu] at h1
    show (Form.unless ls (.lit l)).holds d ρ
    rw [Form.holds_unless]
    intro H
    show l.holds d ρ
    rw [h1]
    replace h := h.2
    split at h
    · rename_i c f args c' f' args' ht hu
      rw [cond_and, cond_and] at h
      have e1 := Srt.beq_eq h.1
      have e2 := beq_iff.1 h.2.1
      subst e1; subst e2
      have e3 := (eqTuple_sound hT hs h.2.2 ρ).1 H
      rw [ht, hu]
      cases c
      · show ((M.intFun f (evalPolys (vals d ρ) args) : Int) : Rat)
          = (M.intFun f (evalPolys (vals d ρ) args') : Int)
        rw [e3]
      · show M.ratFun f (evalPolys (vals d ρ) args) = M.ratFun f (evalPolys (vals d ρ) args')
        rw [e3]
    · rename_i m key m' key' ht hu
      rw [cond_and] at h
      have e2 := beq_iff.1 h.1
      subst e2
      have e3 := (eqTuple_sound hT hs h.2 ρ).1 H
      rw [ht, hu]
      show ((d m).map ρ).get (evalPolys (vals d ρ) key) = ((d m).map ρ).get (evalPolys (vals d ρ) key')
      rw [e3]
    · simp at h
  | congrPred p q ls =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i f args f' args' hp hq
      rw [cond_and] at h
      have e1 := beq_iff.1 h.1
      subst e1
      show (Form.unless ls (.iff p q)).holds d ρ
      rw [Form.holds_unless]
      intro H
      have e2 := (eqTuple_sound hT hs h.2 ρ).1 H
      show (d p).prop ρ ↔ (d q).prop ρ
      rw [hT p, hT q, hp, hq]
      show M.pred f (evalPolys (vals d ρ) args) ↔ M.pred f (evalPolys (vals d ρ) args')
      rw [e2]
    · simp at h
  | selectStore t same here old there =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i m key ht
      split at h
      · rename_i base stored value hm
        split at h
        · rename_i o ho
          rw [cond_and, cond_and] at h
          have h1 := eqTuple_sound hT hs h.1 ρ
          have h2 := eqLit_diff hT hs h.2.1 ρ
          have h3 := eqLit_diff hT hs h.2.2 ρ
          rw [Poly.eval_term] at h2 h3
          have et : vals d ρ t = ((T.get t).sem M d).num ρ := by rw [← hT t]; rfl
          rw [et, ht] at h2 h3
          rw [findSelect_sound hT ho ρ] at h3
          show (Form.unless same (.lit here)).holds d ρ ∧
            ((Form.conj same).holds d ρ ∨ there.holds d ρ)
          rw [Form.holds_unless, Form.holds_conj, h1]
          show (_ → here.holds d ρ) ∧ _
          rw [h2, h3]
          have em : ∀ k, ((d m).map ρ).get k = (((d base).map ρ).store
              (evalPolys (vals d ρ) stored) (value.eval (vals d ρ))).get k := by
            intro k; rw [hT m, hm]; rfl
          constructor
          · intro he
            show ((d m).map ρ).get (evalPolys (vals d ρ) key) = _
            rw [em, ← he, FMap.get_store_same]
          · by_cases he : evalPolys (vals d ρ) stored = evalPolys (vals d ρ) key
            · exact .inl he
            · right
              show ((d m).map ρ).get (evalPolys (vals d ρ) key) = _
              rw [em, FMap.get_store_other _ _ he]
        · simp at h
      · simp at h
    · simp at h
  | selectIte t a l1 b l2 =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i m key ht
      split at h
      · rename_i c x y hm
        split at h
        · rename_i p q hp hq
          rw [cond_and] at h
          have h1 := eqLit_diff hT hs h.1 ρ
          have h2 := eqLit_diff hT hs h.2 ρ
          rw [Poly.eval_term, findSelect_sound hT hp ρ] at h1
          rw [Poly.eval_term, findSelect_sound hT hq ρ] at h2
          have et : vals d ρ t = ((T.get t).sem M d).num ρ := by rw [← hT t]; rfl
          have em : (d m).map ρ = ((T.get m).sem M d).map ρ := by rw [← hT m]
          rw [hm] at em
          rw [et, ht] at h1 h2
          simp only [Lemma.form, ht, hm]
          show (¬ (d c).prop ρ ∨ l1.holds d ρ) ∧ ((d c).prop ρ ∨ l2.holds d ρ)
          rw [h1, h2]
          by_cases hc : (d c).prop ρ
          · refine ⟨.inr ?_, .inl hc⟩
            show ((d m).map ρ).get _ = _
            rw [em]
            simp only [Node.sem]
            rw [if_pos hc]
            rfl
          · refine ⟨.inl hc, .inr ?_⟩
            show ((d m).map ρ).get _ = _
            rw [em]
            simp only [Node.sem]
            rw [if_neg hc]
            rfl
        · simp at h
      · simp at h
    · simp at h
  | selectEmpty t l =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i m key ht
      split at h
      · rename_i hm
        have h1 := eqLit_sound hT hs h ρ
        rw [IPoly.eval_term] at h1
        show l.holds d ρ
        rw [h1]
        show (d t).num ρ = 0
        rw [hT t, ht]
        show ((d m).map ρ).get _ = 0
        rw [hT m, hm]
        rfl
      · simp at h
    · simp at h
  | selectNonneg t l =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i m key ht
      split at h
      · rename_i srt n hm
        have h1 := leLit_sound hT hs h ρ
        rw [IPoly.eval_neg, IPoly.eval_term] at h1
        show l.holds d ρ
        rw [h1]
        have : 0 ≤ (d t).num ρ := by
          rw [hT t, ht]
          show 0 ≤ ((d m).map ρ).get _
          rw [hT m, hm]
          exact M.map_nonneg srt n _
        show -(d t).num ρ ≤ 0
        grind
      · simp at h
    · simp at h
  | sumStore t old total l =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i m ht
      split at h
      · rename_i base key value hm
        split at h
        · rename_i o q ho hq
          have h1 := eqLit_diff hT hs h ρ
          rw [Poly.eval_add, Poly.eval_add, Poly.eval_term, findSelect_sound hT ho ρ,
            findSum_sound hT hq ρ] at h1
          show l.holds d ρ
          rw [h1]
          show (d t).num ρ + _ = _
          rw [hT t, ht]
          show ((d m).map ρ).sum + _ = _
          rw [hT m, hm]
          exact FMap.sum_store _ _ _
        · simp at h
      · simp at h
    · simp at h
  | sumIte t a l1 b l2 =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i m ht
      split at h
      · rename_i c x y hm
        split at h
        · rename_i p q hp hq
          rw [cond_and] at h
          have h1 := eqLit_diff hT hs h.1 ρ
          have h2 := eqLit_diff hT hs h.2 ρ
          rw [Poly.eval_term, findSum_sound hT hp ρ] at h1
          rw [Poly.eval_term, findSum_sound hT hq ρ] at h2
          have et : vals d ρ t = ((T.get t).sem M d).num ρ := by rw [← hT t]; rfl
          have em : (d m).map ρ = ((T.get m).sem M d).map ρ := by rw [← hT m]
          rw [hm] at em
          rw [et, ht] at h1 h2
          simp only [Lemma.form, ht, hm]
          show (¬ (d c).prop ρ ∨ l1.holds d ρ) ∧ ((d c).prop ρ ∨ l2.holds d ρ)
          rw [h1, h2]
          by_cases hc : (d c).prop ρ
          · refine ⟨.inr ?_, .inl hc⟩
            show ((d m).map ρ).sum = _
            rw [em]
            simp only [Node.sem]
            rw [if_pos hc]
          · refine ⟨.inl hc, .inr ?_⟩
            show ((d m).map ρ).sum = _
            rw [em]
            simp only [Node.sem]
            rw [if_neg hc]
        · simp at h
      · simp at h
    · simp at h
  | sumEmpty t l =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i m ht
      split at h
      · rename_i hm
        have h1 := eqLit_sound hT hs h ρ
        rw [IPoly.eval_term] at h1
        show l.holds d ρ
        rw [h1]
        show (d t).num ρ = 0
        rw [hT t, ht]
        show ((d m).map ρ).sum = 0
        rw [hT m, hm]
        rfl
      · simp at h
    · simp at h
  | sumNonneg t l =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i m ht
      split at h
      · rename_i srt n hm
        have h1 := leLit_sound hT hs h ρ
        rw [IPoly.eval_neg, IPoly.eval_term] at h1
        show l.holds d ρ
        rw [h1]
        have : 0 ≤ (d t).num ρ := by
          rw [hT t, ht]
          show 0 ≤ ((d m).map ρ).sum
          rw [hT m, hm]
          exact FMap.sumL_nonneg (M.map_nonneg srt n)
        show -(d t).num ρ ≤ 0
        grind
      · simp at h
    · simp at h
  | sumBound m ts same t l =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i srt n m' hm ht
      rw [cond_and, cond_and, cond_and, allB_iff] at h
      have h1 := leLit_sound hT hs h.2.2.2 ρ
      rw [IPoly.eval_add, IPoly.eval_neg, IPoly.eval_term, sumTerms_eval hT h.2.1 ρ] at h1
      show (Form.cases same (.lit l)).holds d ρ
      rw [Form.holds_cases]
      intro H
      show l.holds d ρ
      rw [h1]
      have hp := pairs_sound hT hs h.2.2.1 ρ H
      have hsum : vals d ρ t = ((d m).map ρ).sum := by
        show (d t).num ρ = _
        rw [hT t, ht, ← beq_iff.1 h.1]
        rfl
      have hnn : ∀ k, 0 ≤ FMap.getL k ((d m).map ρ).entries := by
        rw [hT m, hm]; exact M.map_nonneg srt n
      have := FMap.total_le_sumL hnn hp
      rw [hsum]
      have e : FMap.sumL ((d m).map ρ).entries = ((d m).map ρ).sum := rfl
      rw [e] at this
      have e2 : FMap.total (fun x => FMap.getL x ((d m).map ρ).entries)
          (ts.map fun t => evalPolys (vals d ρ) (keyOf T t))
          = FMap.total ((d m).map ρ).get (ts.map fun t => evalPolys (vals d ρ) (keyOf T t)) := rfl
      rw [e2] at this
      grind
    · simp at h
  | product a b la lb l =>
    simp only [Lemma.ok] at h
    rw [cond_and, cond_and] at h
    have h1 := leLit_sound hT hs h.1 ρ
    have h2 := leLit_sound hT hs h.2.1 ρ
    have h3 := leLit_sound hT hs h.2.2 ρ
    rw [IPoly.eval_neg, IPoly.eval_mul] at h3
    show la.not.holds d ρ ∨ lb.not.holds d ρ ∨ l.holds d ρ
    rw [Lit.holds_not, Lit.holds_not, h1, h2, h3]
    by_cases ha : a.eval (vals d ρ) ≤ 0
    · by_cases hb : b.eval (vals d ρ) ≤ 0
      · right; right
        have := Rat.mul_nonneg (a := - a.eval (vals d ρ)) (b := - b.eval (vals d ρ))
          (by grind) (by grind)
        grind
      · exact .inr (.inl hb)
    · exact .inl ha
  | eqProduct a q l =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i p hp
      have h1 := eqLit_sound hT hs h ρ
      rw [IPoly.eval_mul] at h1
      show ¬ (d a).prop ρ ∨ l.holds d ρ
      rw [h1, hT a, hp]
      show ¬ p.eval (vals d ρ) = 0 ∨ _
      by_cases h0 : p.eval (vals d ρ) = 0
      · right; rw [h0]; grind
      · exact .inl h0
    · simp at h
  | division q r zero identity leftNonneg remNonneg leftNonpos remNonpos positive below1 above1
      negative below2 above2 =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i a b a' b' hq hr
      obtain ⟨hsa, h⟩ := ok_bif h
      obtain ⟨hsb, h⟩ := ok_bif h
      obtain ⟨hia, h⟩ := ok_bif h
      obtain ⟨hib, h⟩ := ok_bif h
      obtain ⟨h1, h⟩ := ok_bif h
      obtain ⟨h2, h⟩ := ok_bif h
      obtain ⟨h3, h⟩ := ok_bif h
      obtain ⟨h4, h⟩ := ok_bif h
      obtain ⟨h5, h⟩ := ok_bif h
      obtain ⟨h6, h⟩ := ok_bif h
      obtain ⟨h7, h⟩ := ok_bif h
      obtain ⟨h8, h⟩ := ok_bif h
      obtain ⟨h9, h⟩ := ok_bif h
      obtain ⟨h10, h⟩ := ok_bif h
      obtain ⟨h11, h12⟩ := ok_bif h
      replace h1 := eqLit_sound hT hs h1 ρ
      replace h2 := eqLit_sound hT hs h2 ρ
      replace h3 := leLit_sound hT hs h3 ρ
      replace h4 := leLit_sound hT hs h4 ρ
      replace h5 := leLit_sound hT hs h5 ρ
      replace h6 := leLit_sound hT hs h6 ρ
      replace h7 := ltLit_sound hT hs h7 ρ
      replace h8 := ltLit_sound hT hs h8 ρ
      replace h9 := ltLit_sound hT hs h9 ρ
      replace h10 := ltLit_sound hT hs h10 ρ
      replace h11 := ltLit_sound hT hs h11 ρ
      replace h12 := ltLit_sound hT hs h12 ρ
      obtain ⟨ea, hia'⟩ := Poly.num_of_allIn hia (vals d ρ)
      obtain ⟨eb, hib'⟩ := Poly.num_of_allIn hib (vals d ρ)
      obtain ⟨x, hx⟩ := Poly.eval_int (v := vals d ρ) (fun i hi => (hs i hi ρ).1) hia
      obtain ⟨y, hy⟩ := Poly.eval_int (v := vals d ρ) (fun i hi => (hs i hi ρ).1) hib
      have eq : vals d ρ q = ((M.div x y : Int) : Rat) := by
        show (d q).num ρ = _
        rw [hT q, hq, ← hx, ← hy]
        rfl
      have er : vals d ρ r = ((M.rem x y : Int) : Rat) := by
        show (d r).num ρ = _
        rw [hT r, hr, ← hx, ← hy, Poly.eval_same hsa, Poly.eval_same hsb]
        rfl
      simp only [IPoly.eval_add, IPoly.eval_neg, IPoly.eval_mul, IPoly.eval_term, ea, eb, hx, hy,
        eq, er] at h1 h2 h3 h4 h5 h6 h7 h8 h9 h10 h11 h12
      show zero.holds d ρ ∨ identity.holds d ρ ∧
        ((leftNonneg.holds d ρ ∧ remNonneg.holds d ρ) ∨ (leftNonpos.holds d ρ ∧ remNonpos.holds d ρ)) ∧
        (positive.not.holds d ρ ∨ below1.holds d ρ ∧ above1.holds d ρ) ∧
        (negative.not.holds d ρ ∨ below2.holds d ρ ∧ above2.holds d ρ)
      rw [Lit.holds_not, Lit.holds_not, h1, h2, h3, h4, h5, h6, h7, h8, h9, h10, h11, h12]
      by_cases hy0 : y = 0
      · left; rw [hy0]; rfl
      · right
        obtain ⟨f1, f2, f3, f4⟩ := tdiv_facts x y hy0
        rw [M.div_eq x y hy0, M.rem_eq x y hy0]
        generalize Int.tdiv x y = qq at *
        generalize Int.tmod x y = rr at *
        have c0 : ((0 : Int) : Rat) = 0 := rfl
        refine ⟨?_, ?_, ?_, ?_⟩
        · have : ((x : Int) : Rat) = ((qq * y + rr : Int) : Rat) := by rw [← f1]
          push_cast at this
          grind
        · rcases f2 with ⟨f, g⟩ | ⟨f, g⟩
          · left
            have f' := Rat.intCast_nonneg.2 f
            have g' := Rat.intCast_nonneg.2 g
            exact ⟨by grind, by grind⟩
          · exact .inr ⟨Rat.intCast_nonpos.2 f, Rat.intCast_nonpos.2 g⟩
        · by_cases hp : 0 < y
          · right
            obtain ⟨f, g⟩ := f3 hp
            have f' := Rat.intCast_lt_intCast.2 f
            have g' := Rat.intCast_lt_intCast.2 g
            push_cast at g'
            exact ⟨by grind, by grind⟩
          · left
            intro hc
            apply hp
            apply Rat.intCast_pos.1
            grind
        · by_cases hp : y < 0
          · right
            obtain ⟨f, g⟩ := f4 hp
            have f' := Rat.intCast_lt_intCast.2 f
            have g' := Rat.intCast_lt_intCast.2 g
            push_cast at f' g'
            exact ⟨by grind, by grind⟩
          · left
            intro hc
            exact hp (Rat.intCast_neg_iff.1 hc)
    · simp at h
  | inst f values steps g =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i vs body hall
      rw [force_eq, cond_and, cond_and] at h
      obtain ⟨hsub, hvals, hsubst⟩ := h
      have hv := fun v q => valuesOk_sound hs hf hvals (v := v) (q := q)
      have hi : ∀ v q, lookupValue v values = some q → v % 2 = 0 →
          ∀ ρ, IsInt (q.eval (vals d ρ)) := fun v q hq => (hv v q hq).2
      have hσ : (⟨values, mask (valueVars values), []⟩ : Subst).Right d free
          (substEnv d values hi) :=
        ⟨fun _ _ => rfl, fun v q hq => (mem_mask _ _).2 (mem_valueVars hq),
          fun v q hq => (hv v q hq).1, fun i im him => by cases him⟩
      have hg := substitutes_sound hT hs hf hσ hsubst ρ
      show ¬ (d f).prop ρ ∨ (d g).prop ρ
      by_cases hp : (d f).prop ρ
      · right
        rw [← hg]
        rw [hT f, hall] at hp
        have := hp (substEnv d values hi ρ)
        have e : ρ.override vs (substEnv d values hi ρ) = substEnv d values hi ρ := by
          apply Env.ext
          intro v
          show (if v ∈ vs then (substEnv d values hi ρ).val v else ρ.val v)
            = (substEnv d values hi ρ).val v
          split
          · rfl
          · rename_i hne
            show _ = match lookupValue v values with
              | some q => q.eval (vals d ρ)
              | none => ρ.val v
            split
            · rename_i q hq
              have h1 : mem (mask (valueVars values)) v = true :=
                (mem_mask _ _).2 (mem_valueVars hq)
              have h2 : mem (Nat.lor (mask (valueVars values)) (mask vs)) v = true :=
                (mem_lor _ _ _).2 (.inl h1)
              rw [beq_iff.1 hsub, mem_mask] at h2
              exact absurd h2 hne
            · rfl
        rwa [e] at this
      · exact .inl hp
    · simp at h
  | witness f values steps g =>
    simp only [Lemma.ok] at h
    split at h
    · rename_i vs body hall
      rw [force_eq, cond_and, cond_and] at h
      obtain ⟨hvars, hw, hsubst⟩ := h
      have hv := fun v q => witnessesOk_sound hT hf hw (v := v) (q := q)
      have hi : ∀ v q, lookupValue v (witnessValues values) = some q → v % 2 = 0 →
          ∀ ρ, IsInt (q.eval (vals d ρ)) := fun v q hq he ρ => by
        rw [(hv v q hq).1 ρ]; exact Env.int _ v he
      have hmv : ∀ v q, lookupValue v (witnessValues values) = some q → v ∈ vs :=
        fun v q hq => by
          rw [← mem_mask, ← beq_iff.1 hvars, mem_mask]; exact mem_valueVars hq
      have hσ : (⟨witnessValues values, mask vs, []⟩ : Subst).Right d free
          (substEnv d (witnessValues values) hi) :=
        ⟨fun _ _ => rfl, fun v q hq => (mem_mask _ _).2 (hmv v q hq),
          fun v q hq => (hv v q hq).2, fun i im him => by cases him⟩
      have hg := substitutes_sound hT hs hf hσ hsubst ρ
      show ¬ (d g).prop ρ ∨ (d f).prop ρ
      by_cases hp : (d g).prop ρ
      · right
        rw [← hg] at hp
        have e : substEnv d (witnessValues values) hi ρ = ρ.override vs ((d f).wit ρ) := by
          apply Env.ext
          intro v
          show (match lookupValue v (witnessValues values) with
              | some q => q.eval (vals d ρ)
              | none => ρ.val v) = if v ∈ vs then ((d f).wit ρ).val v else ρ.val v
          split
          · rename_i q hq
            rw [if_pos (hmv v q hq), (hv v q hq).1 ρ]
          · rename_i hq
            rw [if_neg]
            intro hm
            rw [← mem_mask, ← beq_iff.1 hvars, mem_mask] at hm
            exact (lookupValue_ne hm) hq
        rw [e, hT f, hall] at hp
        rw [hT f, hall]
        exact fun v => override_zero (p := fun v => (d body).prop (ρ.override vs v)) hp v
      · exact .inl hp
    · simp at h

theorem lemmasOk_sound (hT : Fits M T d) (hs : IntRight s d) (hf : FreeRight free d)
    {ls : Tree Lemma} (h : lemmasOk T s free ls = true) (k : Nat) (ρ : Env) :
    ((ls.get k).form T).holds d ρ := by
  induction ls with
  | leaf l => exact Lemma.sound hT hs hf h ρ
  | node mid l r ihl ihr =>
    rw [lemmasOk, cond_and] at h
    show ((@Bool.rec (fun _ => Lemma) (l.get k) (r.get k) (Nat.ble mid k)).form T).holds d ρ
    cases Nat.ble mid k with
    | true => exact ihr h.2
    | false => exact ihl h.1

/-! ## Evaluation -/

/-- The truth of a proposition is the wanted one. -/
def Is (want : Bool) (p : Prop) : Prop := if want = true then p else ¬ p

theorem is_not {want : Bool} {p : Prop} (h : Is (Bool.not want) p) : Is want (¬ p) := by
  cases want with
  | true => exact h
  | false => exact fun hn => hn h

theorem decided_sound {ρ : Env} {yes no : Nat} (hd : Decided d ρ yes no) {want : Bool} {i : Nat}
    (h : decided yes no want i = true) : Is want ((d i).prop ρ) := by
  cases want with
  | true => exact hd.yes i h
  | false => exact hd.no i h

/-- Values of nodes are right. -/
def EvalRight (d : Nat → Sem) (ρ : Env) (ev : Bool → Nat → Bool) : Prop :=
  ∀ want i, ev want i = true → Is want ((d i).prop ρ)

theorem evalIff_sound {ρ : Env} {ev : Bool → Nat → Bool} (hev : EvalRight d ρ ev) {want : Bool}
    {a b : Nat} (h : evalIff ev want a b = true) : Is want ((d a).prop ρ ↔ (d b).prop ρ) := by
  have h' : @Bool.rec (fun _ => Bool)
      (@Bool.rec (fun _ => Bool) false (ev (Bool.not want) b) (ev false a))
      (ev want b) (ev true a) = true := h
  cases ha : ev true a with
  | true =>
    rw [ha] at h'
    have h1 : (d a).prop ρ := hev true a ha
    have h2 := hev want b h'
    cases want with
    | true => exact ⟨fun _ => h2, fun _ => h1⟩
    | false => exact fun H => h2 (H.1 h1)
  | false =>
    rw [ha] at h'
    simp only at h'
    rw [ite_and] at h'
    have h1 : ¬ (d a).prop ρ := hev false a h'.1
    have h2 := hev (Bool.not want) b h'.2
    cases want with
    | true => exact ⟨fun H => (h1 H).elim, fun H => (h2 H).elim⟩
    | false => exact fun H => h1 (H.2 h2)

theorem eval_sound (hT : Fits M T d) {ρ : Env} {yes no : Nat} (hd : Decided d ρ yes no)
    (depth : Nat) : EvalRight d ρ (eval T yes no depth) := by
  induction depth with
  | zero => exact fun want i h => decided_sound hd h
  | succ n ih =>
    intro want i h
    replace h : evalShape yes no (eval T yes no n) want i (T.get i).shape = true := h
    have hi := hT i
    cases hn : T.get i with
    | le p => rw [hn] at h; exact decided_sound hd h
    | eq p => rw [hn] at h; exact decided_sound hd h
    | bool b => rw [hn] at h; exact decided_sound hd h
    | pred p args => rw [hn] at h; exact decided_sound hd h
    | all vs body => rw [hn] at h; exact decided_sound hd h
    | tt =>
      rw [hn] at h
      cases want with
      | true => rw [hi, hn]; exact trivial
      | false => exact absurd h Bool.false_ne_true
    | ff =>
      rw [hn] at h
      cases want with
      | true => exact absurd h Bool.false_ne_true
      | false => rw [hi, hn]; exact id
    | not a =>
      rw [hn] at h
      rw [hi, hn]
      exact is_not (ih _ a h)
    | and as =>
      rw [hn] at h
      rw [hi, hn]
      cases want with
      | true =>
        have h' := (allB_iff _ _).1 h
        exact fun a ha => ih true a (h' a ha)
      | false =>
        obtain ⟨a, ha, h'⟩ := (anyB_iff _ _).1 h
        exact fun H => ih false a h' (H a ha)
    | or as =>
      rw [hn] at h
      rw [hi, hn]
      cases want with
      | true =>
        obtain ⟨a, ha, h'⟩ := (anyB_iff _ _).1 h
        exact ⟨a, ha, ih true a h'⟩
      | false =>
        have h' := (allB_iff _ _).1 h
        rintro ⟨a, ha, H⟩
        exact ih false a (h' a ha) H
    | iff a b =>
      rw [hn] at h
      rw [hi, hn]
      exact evalIff_sound ih h
    | _ => rw [hn] at h; exact absurd h Bool.false_ne_true

theorem evalNode_sound (hT : Fits M T d) {ρ : Env} {yes no : Nat} (hd : Decided d ρ yes no)
    (depth : Nat) : EvalRight d ρ (evalNode T yes no depth) := by
  intro want i h
  rcases ite_or.1 h with h | h
  · exact decided_sound hd h
  · exact eval_sound hT hd depth want i h

theorem Lit.eval_sound (hT : Fits M T d) {ρ : Env} {yes no : Nat} (hd : Decided d ρ yes no)
    {depth : Nat} {want : Bool} {l : Lit} (h : l.eval T yes no depth want = true) :
    Is want (l.holds d ρ) := by
  cases l with
  | top =>
    have : want = true := h
    subst this
    exact trivial
  | bot =>
    cases want with
    | true => cases h
    | false => exact id
  | pos i => exact evalNode_sound hT hd depth _ _ h
  | neg i => exact is_not (evalNode_sound hT hd depth _ _ h)

theorem Form.eval_sound (hT : Fits M T d) {ρ : Env} {yes no : Nat} (hd : Decided d ρ yes no)
    {depth : Nat} {want : Bool} {f : Form} (h : f.eval T yes no depth want = true) :
    Is want (f.holds d ρ) := by
  induction f generalizing want with
  | lit l => exact Lit.eval_sound hT hd h
  | and a b iha ihb =>
    cases want with
    | true =>
      have h' := ite_and.1 h
      exact ⟨iha h'.1, ihb h'.2⟩
    | false =>
      rcases ite_or.1 h with h' | h'
      · exact fun H => iha h' H.1
      · exact fun H => ihb h' H.2
  | or a b iha ihb =>
    cases want with
    | true =>
      rcases ite_or.1 h with h' | h'
      · exact .inl (iha h')
      · exact .inr (ihb h')
    | false =>
      have h' := ite_and.1 h
      exact fun H => H.elim (iha h'.1) (ihb h'.2)
  | iff i j => exact evalIff_sound (evalNode_sound hT hd depth) h

/-! ## Proofs -/

theorem Decided.insert_yes {ρ : Env} {yes no a : Nat} (hd : Decided d ρ yes no)
    (h : (d a).prop ρ) : Decided d ρ (put yes a) no :=
  ⟨fun i hi => by
    rcases (has_put yes a i).1 hi with hi | rfl
    · exact hd.yes i hi
    · exact h, hd.no⟩

theorem Decided.insert_no {ρ : Env} {yes no a : Nat} (hd : Decided d ρ yes no)
    (h : ¬ (d a).prop ρ) : Decided d ρ yes (put no a) :=
  ⟨hd.yes, fun i hi => by
    rcases (has_put no a i).1 hi with hi | rfl
    · exact hd.no i hi
    · exact h⟩

theorem Proof.check_sound {X : Context} (hT : Fits M X.T d) {slots : Tree (List Nat)} {ρ : Env}
    (hh : ∀ i, mem X.hyps i = true → (d i).prop ρ) (hg : ¬ (d X.goal).prop ρ)
    (hl : ∀ k, ((X.lemmas.get k).form X.T).holds d ρ)
    (hr : ∀ k, (X.rows.get k).Right X.width slots d)
    {p : Proof} {yes no : Nat} (hd : Decided d ρ yes no) (h : p.check X yes no = true) : False := by
  induction p generalizing yes no with
  | split a p q ihp ihq =>
    have h' : @Bool.rec (fun _ => Bool) false (force (put no a) fun n => q.check X yes n)
      (force (put yes a) fun y => p.check X y no) = true := h
    rw [ite_and, force_eq, force_eq] at h'
    by_cases hp : (d a).prop ρ
    · exact ihp (hd.insert_yes hp) h'.1
    · exact ihq (hd.insert_no hp) h'.2
  | split' a q p ihq ihp =>
    have h' : @Bool.rec (fun _ => Bool) false (force (put yes a) fun y => p.check X y no)
      (force (put no a) fun n => q.check X yes n) = true := h
    rw [ite_and, force_eq, force_eq] at h'
    by_cases hp : (d a).prop ρ
    · exact ihp (hd.insert_yes hp) h'.2
    · exact ihq (hd.insert_no hp) h'.1
  | hyp i =>
    have h' : @Bool.rec (fun _ => Bool) false (evalNode X.T yes no X.depth false i)
      (mem X.hyps i) = true := h
    rw [ite_and] at h'
    exact evalNode_sound hT hd _ _ _ h'.2 (hh i h'.1)
  | goal => exact hg (evalNode_sound hT hd _ true _ h)
  | lem k => exact Form.eval_sound (want := false) hT hd h (hl k)
  | farkas c => exact farkas_sound hr hd (acc_zero _ _ _ _) h

end

/-- **Soundness.** If the checker accepts a certificate for an obligation, the obligation is valid:
its goal follows from its assumptions in every model. -/
theorem check_sound (o : Obligation) (c : Certificate) (h : check o c = true) : Valid o := by
  intro M ρ ha
  apply Classical.byContradiction
  intro hg
  simp only [check] at h
  obtain ⟨ho, h⟩ := ok_bif h
  obtain ⟨hf, h⟩ := ok_bif h
  obtain ⟨hab, h⟩ := ok_bif h
  obtain ⟨hgb, h⟩ := ok_bif h
  rw [force_eq, force_eq] at h
  obtain ⟨hl, h⟩ := ok_bif h
  obtain ⟨hr, h⟩ := ok_bif h
  have hT := fits_sem M ho
  have hs := intNodes_right M hT c.ints (int_zero _)
  have hfree := free_right M hT ho hf
  have hsem : ∀ i, i < o.size →
      sem M (Tree.node o.size o.nodes c.ext).get i = sem M o.nodes.get i := fun i hi =>
    sem_congr M (n := o.size) (fun j hj => Tree.get_node_lt _ _ hj) hi
  rw [allB_iff] at hab
  refine Proof.check_sound (slots := c.slots) (ρ := ρ) (yes := 0) (no := 0) hT ?_ ?_ ?_ ?_ ?_ h
  · intro i hi
    have hi' := (mem_mask _ _).1 hi
    rw [hsem i (blt_iff.1 (hab i hi'))]
    exact ha i hi'
  · rw [hsem o.goal (blt_iff.1 hgb)]
    exact hg
  · exact fun k => lemmasOk_sound hT hs hfree hl k ρ
  · exact fun k => rowsOk_sound hT hs hr k
  · exact ⟨fun i hi => by rw [has_zero] at hi; exact absurd hi Bool.false_ne_true,
      fun i hi => by rw [has_zero] at hi; exact absurd hi Bool.false_ne_true⟩

end Kotodama
