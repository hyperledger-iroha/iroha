import Kotodama.MapSound

/-!
# Tables

The meaning of a node is determined by its node and the meaning of the nodes it refers to, an
extended table gives the old nodes their old meaning, and the sets of free variables and of integer
valued nodes are right.
-/

namespace Kotodama

/-! ## References -/

/-- Every term of the polynomial satisfies `P`. -/
def IPoly.Refs (P : Nat → Prop) : IPoly → Prop
  | .const _ => True
  | .cons _ m r => (∀ i ∈ m, P i) ∧ r.Refs P

theorem IPoly.refs_mono {P Q : Nat → Prop} (h : ∀ i, P i → Q i) {p : IPoly} (hp : p.Refs P) :
    p.Refs Q := by
  induction p with
  | const c => trivial
  | cons c m r ih => exact ⟨fun i hi => h i (hp.1 i hi), ih hp.2⟩

theorem IPoly.eval_refs {P : Nat → Prop} {v w : Nat → Rat} {p : IPoly} (hp : p.Refs P)
    (h : ∀ i, P i → v i = w i) : p.eval v = p.eval w := by
  induction p with
  | const c => rfl
  | cons c m r ih =>
    show (c : Rat) * evalMono v m + r.eval v = c * evalMono w m + r.eval w
    rw [evalMono_congr fun i hi => h i (hp.1 i hi), ih hp.2]

theorem Poly.eval_refs {P : Nat → Prop} {v w : Nat → Rat} {p : Poly} (hp : p.num.Refs P)
    (h : ∀ i, P i → v i = w i) : p.eval v = p.eval w :=
  congrArg (· / ((p.dm : Rat) + 1)) (IPoly.eval_refs hp h)

theorem evalPolys_refs {P : Nat → Prop} {v w : Nat → Rat} {ps : List Poly}
    (hp : ∀ p ∈ ps, p.num.Refs P) (h : ∀ i, P i → v i = w i) :
    evalPolys v ps = evalPolys w ps :=
  List.map_congr_left fun p hpp => Poly.eval_refs (hp p hpp) h

theorem IPoly.refs_of_below {b : Nat} {p : IPoly} (h : p.refsBelow b = true) :
    p.Refs (· < b) := by
  induction p with
  | const c => trivial
  | cons c m r ih =>
    rw [IPoly.refsBelow, cond_and, allB_iff] at h
    exact ⟨fun i hi => blt_iff.1 (h.1 i hi), ih h.2⟩

theorem IPoly.refs_of_freeIn {free : Tree Nat} {b : Nat} {p : IPoly}
    (h : p.freeIn free b = true) : p.Refs fun i => subset (free.get i) b = true := by
  induction p with
  | const c => trivial
  | cons c m r ih =>
    rw [IPoly.freeIn, cond_and, allB_iff] at h
    exact ⟨h.1, ih h.2⟩

theorem IPoly.refs_of_closed {free : Tree Nat} {p : IPoly} (h : p.closed free = true) :
    p.Refs fun i => free.get i = 0 := by
  induction p with
  | const c => trivial
  | cons c m r ih =>
    rw [IPoly.closed, cond_and, allB_iff] at h
    exact ⟨fun i hi => beq_iff.1 (h.1 i hi), ih h.2⟩

theorem polys_of_below {b : Nat} {ps : List Poly} (h : polysBelow b ps = true) :
    ∀ p ∈ ps, p.num.Refs (· < b) := by
  rw [polysBelow, allB_iff] at h
  exact fun p hp => IPoly.refs_of_below (h p hp)

theorem polys_of_freeIn {free : Tree Nat} {b : Nat} {ps : List Poly}
    (h : polysFreeIn free b ps = true) :
    ∀ p ∈ ps, p.num.Refs fun i => subset (free.get i) b = true := by
  rw [polysFreeIn, allB_iff] at h
  exact fun p hp => IPoly.refs_of_freeIn (h p hp)

/-! ## The meaning of a node depends on earlier nodes only -/

theorem Node.sem_below (M : Model) {d e : Nat → Sem} {b : Nat} (h : ∀ i, i < b → d i = e i)
    (n : Node) (hn : n.refsBelow b = true) : n.sem M d = n.sem M e := by
  have hv : ∀ ρ i, i < b → (d i).num ρ = (e i).num ρ := fun ρ i hi => by rw [h i hi]
  have hps : ∀ {ps : List Poly}, polysBelow b ps = true → ∀ ρ,
      evalPolys (fun i => (d i).num ρ) ps = evalPolys (fun i => (e i).num ρ) ps :=
    fun hp ρ => evalPolys_refs (polys_of_below hp) (hv ρ)
  have hp : ∀ {p : Poly}, p.num.refsBelow b = true → ∀ ρ,
      p.eval (fun i => (d i).num ρ) = p.eval (fun i => (e i).num ρ) :=
    fun hp ρ => Poly.eval_refs (IPoly.refs_of_below hp) (hv ρ)
  have hi : ∀ {p : IPoly}, p.refsBelow b = true → ∀ ρ,
      p.eval (fun i => (d i).num ρ) = p.eval (fun i => (e i).num ρ) :=
    fun hp ρ => IPoly.eval_refs (IPoly.refs_of_below hp) (hv ρ)
  cases n with
  | var s n => cases s <;> rfl
  | bound v => rfl
  | app s f args => cases s <;> simp only [Node.sem, hps hn]
  | select m key =>
    rw [Node.refsBelow, cond_and, blt_iff] at hn
    simp only [Node.sem, hps hn.2, h m hn.1]
  | sum m =>
    rw [Node.refsBelow, blt_iff] at hn
    simp only [Node.sem, h m hn]
  | ite c t e' =>
    rw [Node.refsBelow, cond_and, cond_and, blt_iff] at hn
    simp only [Node.sem, hp hn.2.1, hp hn.2.2]
    rw [h c hn.1]
  | div x y =>
    rw [Node.refsBelow, cond_and] at hn
    simp only [Node.sem, hp hn.1, hp hn.2]
  | rem x y =>
    rw [Node.refsBelow, cond_and] at hn
    simp only [Node.sem, hp hn.1, hp hn.2]
  | witness f v =>
    rw [Node.refsBelow, blt_iff] at hn
    simp only [Node.sem, h f hn]
  | mapVar s nn n => rfl
  | mapEmpty => rfl
  | store m key v =>
    rw [Node.refsBelow, cond_and, cond_and, blt_iff] at hn
    simp only [Node.sem, h m hn.1, hps hn.2.1, hp hn.2.2]
  | mapIte c t e' =>
    rw [Node.refsBelow, cond_and, cond_and, blt_iff, blt_iff, blt_iff] at hn
    simp only [Node.sem, h t hn.2.1, h e' hn.2.2]
    rw [h c hn.1]
  | tt => rfl
  | ff => rfl
  | le p => simp only [Node.sem, hi (p := p) hn]
  | eq p => simp only [Node.sem, hi (p := p) hn]
  | bool n => rfl
  | pred p args => simp only [Node.sem, hps hn]
  | not a =>
    rw [Node.refsBelow, blt_iff] at hn
    simp only [Node.sem, h a hn]
  | and as =>
    rw [Node.refsBelow, allB_iff] at hn
    have : ∀ ρ, (∀ a ∈ as, (d a).prop ρ) = (∀ a ∈ as, (e a).prop ρ) := fun ρ =>
      propext ⟨fun H a ha => h a (blt_iff.1 (hn a ha)) ▸ H a ha,
        fun H a ha => (h a (blt_iff.1 (hn a ha))).symm ▸ H a ha⟩
    simp only [Node.sem, this]
  | or as =>
    rw [Node.refsBelow, allB_iff] at hn
    have : ∀ ρ, (∃ a ∈ as, (d a).prop ρ) = (∃ a ∈ as, (e a).prop ρ) := fun ρ =>
      propext ⟨fun ⟨a, ha, H⟩ => ⟨a, ha, h a (blt_iff.1 (hn a ha)) ▸ H⟩,
        fun ⟨a, ha, H⟩ => ⟨a, ha, (h a (blt_iff.1 (hn a ha))).symm ▸ H⟩⟩
    simp only [Node.sem, this]
  | iff x y =>
    rw [Node.refsBelow, cond_and, blt_iff, blt_iff] at hn
    simp only [Node.sem, h x hn.1, h y hn.2]
  | all vs body =>
    rw [Node.refsBelow, blt_iff] at hn
    simp only [Node.sem, h body hn]

theorem semBelow_lt (M : Model) (get : Nat → Node) {n i : Nat} (h : i < n) :
    semBelow M get n i = sem M get i := by
  induction n with
  | zero => omega
  | succ n ih =>
    by_cases hi : i = n
    · subst hi; rfl
    · rw [semBelow, if_neg hi]; exact ih (by omega)

theorem sem_eq (M : Model) (get : Nat → Node) (i : Nat) :
    sem M get i = (get i).sem M (semBelow M get i) := by
  rw [sem, semBelow, if_pos rfl]

theorem semBelow_congr (M : Model) {get get' : Nat → Node} {n : Nat}
    (h : ∀ i, i < n → get i = get' i) : semBelow M get n = semBelow M get' n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    have := ih fun i hi => h i (by omega)
    funext i
    rw [semBelow, semBelow, this, h n (by omega)]

theorem sem_congr (M : Model) {get get' : Nat → Node} {n : Nat}
    (h : ∀ i, i < n → get i = get' i) {i : Nat} (hi : i < n) : sem M get i = sem M get' i := by
  rw [← semBelow_lt M get hi, ← semBelow_lt M get' hi, semBelow_congr M h]

/-- A family of meanings that fits a table. -/
def Fits (M : Model) (T : Tree Node) (d : Nat → Sem) : Prop := ∀ i, d i = (T.get i).sem M d

theorem Node.refsBelow_mono {b c : Nat} (hbc : b ≤ c) {n : Node} (h : n.refsBelow b = true) :
    n.refsBelow c = true := by
  have hlt : ∀ {i}, Nat.blt i b = true → Nat.blt i c = true := by
    intro i hi; rw [blt_iff] at *; omega
  have hi : ∀ {p : IPoly}, p.refsBelow b = true → p.refsBelow c = true := by
    intro p hp
    induction p with
    | const k => rfl
    | cons k m r ih =>
      rw [IPoly.refsBelow, cond_and, allB_iff] at hp ⊢
      exact ⟨fun i him => hlt (hp.1 i him), ih hp.2⟩
  have hps : ∀ {ps : List Poly}, polysBelow b ps = true → polysBelow c ps = true := by
    intro ps hp
    rw [polysBelow, allB_iff] at hp ⊢
    exact fun p hpp => hi (hp p hpp)
  cases n with
  | var s n => rfl
  | bound v => rfl
  | app s f args => exact hps h
  | select m key =>
    rw [Node.refsBelow, cond_and] at h ⊢
    exact ⟨hlt h.1, hps h.2⟩
  | sum m => exact hlt h
  | ite x t e =>
    rw [Node.refsBelow, cond_and, cond_and] at h ⊢
    exact ⟨hlt h.1, hi h.2.1, hi h.2.2⟩
  | div x y =>
    rw [Node.refsBelow, cond_and] at h ⊢
    exact ⟨hi h.1, hi h.2⟩
  | rem x y =>
    rw [Node.refsBelow, cond_and] at h ⊢
    exact ⟨hi h.1, hi h.2⟩
  | witness f v => exact hlt h
  | mapVar s nn n => rfl
  | mapEmpty => rfl
  | store m key v =>
    rw [Node.refsBelow, cond_and, cond_and] at h ⊢
    exact ⟨hlt h.1, hps h.2.1, hi h.2.2⟩
  | mapIte x t e =>
    rw [Node.refsBelow, cond_and, cond_and] at h ⊢
    exact ⟨hlt h.1, hlt h.2.1, hlt h.2.2⟩
  | tt => rfl
  | ff => rfl
  | le p => exact hi h
  | eq p => exact hi h
  | bool n => rfl
  | pred p args => exact hps h
  | not a => exact hlt h
  | and as =>
    rw [Node.refsBelow, allB_iff] at h ⊢
    exact fun a ha => hlt (h a ha)
  | or as =>
    rw [Node.refsBelow, allB_iff] at h ⊢
    exact fun a ha => hlt (h a ha)
  | iff x y =>
    rw [Node.refsBelow, cond_and] at h ⊢
    exact ⟨hlt h.1, hlt h.2⟩
  | all vs body => exact hlt h

theorem Tree.get_ordered {lo : Nat} {T : Tree Node} (h : T.ordered lo = true) {i : Nat}
    (hi : lo ≤ i) : (T.get i).refsBelow i = true := by
  induction T generalizing lo with
  | leaf n => exact Node.refsBelow_mono hi h
  | node mid l r ihl ihr =>
    rw [Tree.ordered, cond_and] at h
    show (@Bool.rec (fun _ => Node) (l.get i) (r.get i) (Nat.ble mid i)).refsBelow i = true
    cases hm : Nat.ble mid i with
    | true => exact ihr h.2 (ble_iff.1 hm)
    | false => exact ihl h.1 hi

theorem fits_sem (M : Model) {T : Tree Node} (h : T.ordered 0 = true) :
    Fits M T (sem M T.get) := by
  intro i
  rw [sem_eq]
  exact Node.sem_below M (fun j hj => semBelow_lt M T.get hj) _ (Tree.get_ordered h (Nat.zero_le i))

theorem Tree.get_node_lt {α : Type} {mid i : Nat} (l r : Tree α) (h : i < mid) :
    (Tree.node mid l r).get i = l.get i := by
  show @Bool.rec (fun _ => α) (l.get i) (r.get i) (Nat.ble mid i) = l.get i
  have : Nat.ble mid i = false := by
    cases hm : Nat.ble mid i with
    | true => rw [ble_iff] at hm; omega
    | false => rfl
  rw [this]

/-! ## Free variables -/

/-- The environments agree on the variables in the set. -/
def Agree (s : Nat) (ρ σ : Env) : Prop := ∀ v, mem s v = true → ρ.val v = σ.val v

/-- The meaning is the same in both environments. -/
def Sem.Same (d : Sem) (ρ σ : Env) : Prop :=
  d.num ρ = d.num σ ∧ d.map ρ = d.map σ ∧ d.prop ρ = d.prop σ ∧ d.wit ρ = d.wit σ

/-- The sets contain the free variables of the nodes. -/
def FreeRight (free : Tree Nat) (d : Nat → Sem) : Prop :=
  ∀ i ρ σ, Agree (free.get i) ρ σ → (d i).Same ρ σ

theorem agree_subset {a b : Nat} (h : subset a b = true) {ρ σ : Env} (hb : Agree b ρ σ) :
    Agree a ρ σ := fun v hv => hb v (subset_mem h hv)

theorem freeOk_get {free : Tree Nat} {T : Tree Node} {t : Tree Nat} (h : freeOk free T t = true)
    (i : Nat) : (T.get i).freeIn free (t.get i) = true := by
  induction T generalizing t with
  | leaf n => cases t with
    | leaf b => exact h
    | node mid l r => simp [freeOk] at h
  | node mid l r ihl ihr =>
    cases t with
    | leaf b =>
      rw [freeOk, cond_and] at h
      show (@Bool.rec (fun _ => Node) (l.get i) (r.get i) (Nat.ble mid i)).freeIn free b = true
      cases Nat.ble mid i with
      | true => exact ihr h.2
      | false => exact ihl h.1
    | node mid' l' r' =>
      rw [freeOk, cond_and, cond_and, beq_iff] at h
      obtain ⟨rfl, h1, h2⟩ := h
      show (@Bool.rec (fun _ => Node) (l.get i) (r.get i) (Nat.ble mid i)).freeIn free
        (@Bool.rec (fun _ => Nat) (l'.get i) (r'.get i) (Nat.ble mid i)) = true
      cases Nat.ble mid i with
      | true => exact ihr h2
      | false => exact ihl h1

theorem override_agree {a b : Nat} {vs : List Nat} (h : subset a (Nat.lor b (mask vs)) = true)
    {ρ σ : Env} (hb : Agree b ρ σ) (v : Env) : Agree a (ρ.override vs v) (σ.override vs v) := by
  intro x hx
  have := subset_mem h hx
  rw [mem_lor, mem_mask] at this
  show (if x ∈ vs then v.val x else ρ.val x) = (if x ∈ vs then v.val x else σ.val x)
  split
  · rfl
  · rename_i hne
    exact hb x (this.resolve_right hne)

theorem IPoly.refs_and {P Q : Nat → Prop} {p : IPoly} (hp : p.Refs P) (hq : p.Refs Q) :
    p.Refs fun i => P i ∧ Q i := by
  induction p with
  | const c => trivial
  | cons c m r ih => exact ⟨fun i hi => ⟨hp.1 i hi, hq.1 i hi⟩, ih hp.2 hq.2⟩

theorem Node.sem_free (M : Model) {d : Nat → Sem} {free : Tree Nat} {b i : Nat} (n : Node)
    (hn : n.freeIn free b = true) (hi : n.refsBelow i = true)
    (h : ∀ j, j < i → ∀ ρ σ, Agree (free.get j) ρ σ → (d j).Same ρ σ)
    {ρ σ : Env} (hb : Agree b ρ σ) : (n.sem M d).Same ρ σ := by
  have hd : ∀ {j}, subset (free.get j) b = true → Nat.blt j i = true → (d j).Same ρ σ :=
    fun hs hl => h _ (blt_iff.1 hl) ρ σ (agree_subset hs hb)
  have hv : ∀ j, (subset (free.get j) b = true ∧ j < i) → (d j).num ρ = (d j).num σ :=
    fun j hj => (h j hj.2 ρ σ (agree_subset hj.1 hb)).1
  have hi' : ∀ {p : IPoly}, p.freeIn free b = true → p.refsBelow i = true →
      p.eval (fun i => (d i).num ρ) = p.eval (fun i => (d i).num σ) := fun h1 h2 =>
    IPoly.eval_refs (IPoly.refs_and (IPoly.refs_of_freeIn h1) (IPoly.refs_of_below h2)) hv
  have hp : ∀ {p : Poly}, p.num.freeIn free b = true → p.num.refsBelow i = true →
      p.eval (fun i => (d i).num ρ) = p.eval (fun i => (d i).num σ) := fun h1 h2 =>
    Poly.eval_refs (IPoly.refs_and (IPoly.refs_of_freeIn h1) (IPoly.refs_of_below h2)) hv
  have hps : ∀ {ps : List Poly}, polysFreeIn free b ps = true → polysBelow i ps = true →
      evalPolys (fun i => (d i).num ρ) ps = evalPolys (fun i => (d i).num σ) ps := fun h1 h2 =>
    evalPolys_refs
      (fun p hp => IPoly.refs_and (polys_of_freeIn h1 p hp) (polys_of_below h2 p hp)) hv
  cases n with
  | var s n => cases s <;> exact ⟨rfl, rfl, rfl, rfl⟩
  | bound v => exact ⟨hb v hn, rfl, rfl, rfl⟩
  | app s f args =>
    cases s <;> exact ⟨by simp only [Node.sem, hps hn hi], rfl, rfl, rfl⟩
  | select m key =>
    rw [Node.freeIn, cond_and] at hn
    rw [Node.refsBelow, cond_and] at hi
    exact ⟨by simp only [Node.sem, hps hn.2 hi.2, (hd hn.1 hi.1).2.1], rfl, rfl, rfl⟩
  | sum m => exact ⟨by simp only [Node.sem, (hd hn hi).2.1], rfl, rfl, rfl⟩
  | ite c t e =>
    rw [Node.freeIn, cond_and, cond_and] at hn
    rw [Node.refsBelow, cond_and, cond_and] at hi
    refine ⟨?_, rfl, rfl, rfl⟩
    simp only [Node.sem, hp hn.2.1 hi.2.1, hp hn.2.2 hi.2.2]
    rw [(hd hn.1 hi.1).2.2.1]
  | div x y =>
    rw [Node.freeIn, cond_and] at hn
    rw [Node.refsBelow, cond_and] at hi
    exact ⟨by simp only [Node.sem, hp hn.1 hi.1, hp hn.2 hi.2], rfl, rfl, rfl⟩
  | rem x y =>
    rw [Node.freeIn, cond_and] at hn
    rw [Node.refsBelow, cond_and] at hi
    exact ⟨by simp only [Node.sem, hp hn.1 hi.1, hp hn.2 hi.2], rfl, rfl, rfl⟩
  | witness f v => exact ⟨by simp only [Node.sem, (hd hn hi).2.2.2], rfl, rfl, rfl⟩
  | mapVar s nn n => exact ⟨rfl, rfl, rfl, rfl⟩
  | mapEmpty => exact ⟨rfl, rfl, rfl, rfl⟩
  | store m key v =>
    rw [Node.freeIn, cond_and, cond_and] at hn
    rw [Node.refsBelow, cond_and, cond_and] at hi
    exact ⟨rfl, by simp only [Node.sem, hps hn.2.1 hi.2.1, hp hn.2.2 hi.2.2, (hd hn.1 hi.1).2.1],
      rfl, rfl⟩
  | mapIte c t e =>
    rw [Node.freeIn, cond_and, cond_and] at hn
    rw [Node.refsBelow, cond_and, cond_and] at hi
    refine ⟨rfl, ?_, rfl, rfl⟩
    simp only [Node.sem, (hd hn.2.1 hi.2.1).2.1, (hd hn.2.2 hi.2.2).2.1]
    rw [(hd hn.1 hi.1).2.2.1]
  | tt => exact ⟨rfl, rfl, rfl, rfl⟩
  | ff => exact ⟨rfl, rfl, rfl, rfl⟩
  | le p =>
    have := hi' (p := p) hn hi
    exact ⟨this, rfl, by simp only [Node.sem, this], rfl⟩
  | eq p =>
    have := hi' (p := p) hn hi
    exact ⟨this, rfl, by simp only [Node.sem, this], rfl⟩
  | bool n => exact ⟨rfl, rfl, rfl, rfl⟩
  | pred p args => exact ⟨rfl, rfl, by simp only [Node.sem, hps hn hi], rfl⟩
  | not a => exact ⟨rfl, rfl, by simp only [Node.sem, (hd hn hi).2.2.1], rfl⟩
  | and as =>
    rw [Node.freeIn, allB_iff] at hn
    rw [Node.refsBelow, allB_iff] at hi
    refine ⟨rfl, rfl, ?_, rfl⟩
    exact propext ⟨fun H a ha => (hd (hn a ha) (hi a ha)).2.2.1 ▸ H a ha,
      fun H a ha => (hd (hn a ha) (hi a ha)).2.2.1.symm ▸ H a ha⟩
  | or as =>
    rw [Node.freeIn, allB_iff] at hn
    rw [Node.refsBelow, allB_iff] at hi
    refine ⟨rfl, rfl, ?_, rfl⟩
    exact propext ⟨fun ⟨a, ha, H⟩ => ⟨a, ha, (hd (hn a ha) (hi a ha)).2.2.1 ▸ H⟩,
      fun ⟨a, ha, H⟩ => ⟨a, ha, (hd (hn a ha) (hi a ha)).2.2.1.symm ▸ H⟩⟩
  | iff x y =>
    rw [Node.freeIn, cond_and] at hn
    rw [Node.refsBelow, cond_and] at hi
    exact ⟨rfl, rfl, by
      simp only [Node.sem, (hd hn.1 hi.1).2.2.1, (hd hn.2 hi.2).2.2.1], rfl⟩
  | all vs body =>
    have hbody : ∀ v, (d body).prop (ρ.override vs v) = (d body).prop (σ.override vs v) :=
      fun v => (h body (blt_iff.1 hi) _ _ (override_agree hn hb v)).2.2.1
    exact ⟨rfl, rfl, by simp only [Node.sem, hbody], by simp only [Node.sem, hbody]⟩

theorem free_right (M : Model) {T : Tree Node} {d : Nat → Sem} (hT : Fits M T d)
    (ho : T.ordered 0 = true) {free : Tree Nat} (hf : freeOk free T free = true) :
    FreeRight free d := by
  intro i
  induction i using Nat.strongRecOn with
  | ind i ih =>
    intro ρ σ hb
    rw [hT i]
    exact Node.sem_free M _ (freeOk_get hf i) (Tree.get_ordered ho (Nat.zero_le i)) ih hb

/-! ## Integer valued nodes -/

/-- The nodes in the set are integer valued, and maps of integers. -/
def IntRight (s : Nat) (d : Nat → Sem) : Prop :=
  ∀ i, mem s i = true → ∀ ρ, IsInt ((d i).num ρ) ∧ ∀ k, IsInt (((d i).map ρ).get k)

theorem even_int {v : Nat} (h : Nat.beq (Nat.mod v 2) 0 = true) (ρ : Env) : IsInt (ρ.val v) :=
  ρ.int v (beq_iff.1 h)

theorem empty_int (k : List Rat) : IsInt (FMap.empty.get k) := .zero

theorem Node.isInt_sound (M : Model) {d : Nat → Sem} {s : Nat} (hs : IntRight s d) (n : Node)
    (h : n.isInt s = true) (ρ : Env) :
    IsInt ((n.sem M d).num ρ) ∧ ∀ k, IsInt (((n.sem M d).map ρ).get k) := by
  have hv : ∀ i, mem s i = true → IsInt ((d i).num ρ) := fun i hi => (hs i hi ρ).1
  have hp : ∀ {p : Poly}, p.allIn s = true → IsInt (p.eval fun i => (d i).num ρ) :=
    fun h => Poly.eval_int hv h
  have hi : ∀ {p : IPoly}, p.allIn s = true → IsInt (p.eval fun i => (d i).num ρ) :=
    fun h => IPoly.eval_int hv h
  cases n with
  | var s n =>
    cases s with
    | int => exact ⟨.int _, empty_int⟩
    | rat => simp [Node.isInt] at h
  | bound v => exact ⟨even_int h ρ, empty_int⟩
  | app s f args =>
    cases s with
    | int => exact ⟨.int _, empty_int⟩
    | rat => simp [Node.isInt] at h
  | select m key => exact ⟨(hs m h ρ).2 _, empty_int⟩
  | sum m => exact ⟨FMap.sumL_int (hs m h ρ).2, empty_int⟩
  | ite c t e =>
    rw [Node.isInt, cond_and] at h
    refine ⟨?_, empty_int⟩
    simp only [Node.sem]
    split
    · exact hp h.1
    · exact hp h.2
  | div x y => exact ⟨.int _, empty_int⟩
  | rem x y => exact ⟨.int _, empty_int⟩
  | witness f v => exact ⟨even_int h _, empty_int⟩
  | mapVar s nn n =>
    cases s with
    | int => exact ⟨.zero, M.map_int nn n⟩
    | rat => simp [Node.isInt] at h
  | mapEmpty => exact ⟨.zero, empty_int⟩
  | store m key v =>
    rw [Node.isInt, cond_and] at h
    exact ⟨.zero, FMap.get_store_int (hs m h.1 ρ).2 (hp h.2)⟩
  | mapIte c t e =>
    rw [Node.isInt, cond_and] at h
    refine ⟨.zero, ?_⟩
    simp only [Node.sem]
    split
    · exact (hs t h.1 ρ).2
    · exact (hs e h.2 ρ).2
  | le p => exact ⟨hi (p := p) h, empty_int⟩
  | eq p => exact ⟨hi (p := p) h, empty_int⟩
  | tt => simp [Node.isInt] at h
  | ff => simp [Node.isInt] at h
  | bool n => simp [Node.isInt] at h
  | pred p args => simp [Node.isInt] at h
  | not a => simp [Node.isInt] at h
  | and as => simp [Node.isInt] at h
  | or as => simp [Node.isInt] at h
  | iff x y => simp [Node.isInt] at h
  | all vs body => simp [Node.isInt] at h

theorem intNodes_right (M : Model) {T : Tree Node} {d : Nat → Sem} (hT : Fits M T d)
    (is : List Nat) {s : Nat} (hs : IntRight s d) : IntRight (intNodes T is s) d := by
  induction is generalizing s with
  | nil => exact hs
  | cons i is ih =>
    rw [intNodes]
    cases h : (T.get i).isInt s with
    | false => exact ih hs
    | true =>
      refine ih fun j hj ρ => ?_
      rcases (mem_insert s i j).1 hj with hj | rfl
      · exact hs j hj ρ
      · rw [hT j]; exact Node.isInt_sound M hs _ h ρ

theorem int_zero (d : Nat → Sem) : IntRight 0 d := by
  intro i hi
  rw [mem_zero] at hi
  exact absurd hi Bool.false_ne_true

end Kotodama
