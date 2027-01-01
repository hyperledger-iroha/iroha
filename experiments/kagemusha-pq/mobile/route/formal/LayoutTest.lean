import Late

/-!
One layout polynomial and one affine combination with the existing
two-scalar check. A fixed Boolean function marks the forbidden source
positions. The coefficient test below permits arbitrary entries in Y.
Its application to Late uses the same source, pads and late vectors.

All tables, layout flags, packet and public statement are fixed before
the four scalars are drawn. The finite count assumes uniform draws on
a full product space within the relevant parent. No commitment opening,
sampler, Fiat–Shamir transform, or specific choice of the forbidden set
is certified by these field identities.
-/
namespace Gap.LayoutTest
open Lean.Grind
variable {K : Type} [Field K]

/-- Keep the forbidden entries. All other exponents below n carry zero. -/
def masked (forbid : Nat → Bool) (Y : Nat → K) (j : Nat) :=
  if forbid j then Y j else 0

/-- The high two exponents are separate from each other and the table. -/
def poly (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (u₀ vLast : K) : Polynomial K :=
  (n+1,u₀-Y (Panel.base+32)) :: (n,vLast) :: words (masked forbid Y) n

def valid (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (u₀ vLast : K) : Prop :=
  (∀ j, j < n → forbid j = true → Y j = 0) ∧
  u₀ = Y (Panel.base+32) ∧ vLast = 0

private theorem at_word (f : Nat → K) (n j : Nat) (hj : j < n) :
    coeff (words f n) j = f j := by
  induction n with
  | zero => omega
  | succ n ih =>
    rw [words,coeff]
    by_cases h : n = j
    · subst j
      rw [if_pos rfl,coeff_absent (below_words f n)]
      grind
    · rw [if_neg h,ih (by omega)]
      grind

theorem degree (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (u₀ vLast : K) :
    below (poly n forbid Y u₀ vLast) (n+2) := by
  intro p hp
  simp only [poly,List.mem_cons] at hp
  rcases hp with rfl|rfl|hp
  · exact Nat.lt_succ_self (n+1)
  · exact Nat.lt_succ_of_lt (Nat.lt_succ_self n)
  · exact Nat.lt_of_lt_of_le (below_words _ n _ hp) (by omega)

private theorem at_slot (n : Nat) (forbid : Nat → Bool) (Y : Nat → K)
    (u₀ vLast : K) (j : Nat) (hj : j < n) :
    coeff (poly n forbid Y u₀ vLast) j = masked forbid Y j := by
  rw [poly,coeff,if_neg (by omega),coeff,if_neg (by omega),at_word _ _ _ hj]
  grind

private theorem at_tail (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (u₀ vLast : K) :
    coeff (poly n forbid Y u₀ vLast) n = vLast ∧
    coeff (poly n forbid Y u₀ vLast) (n+1) = u₀-Y (Panel.base+32) := by
  have bd := below_words (masked forbid Y) n
  have bn := coeff_absent bd
  have bn' := coeff_absent (below_mono bd (Nat.le_succ n))
  simp only [poly,coeff,bn,bn',if_true,if_neg (Nat.succ_ne_self n),
    if_neg (Ne.symm (Nat.succ_ne_self n))]
  grind

/-- The polynomial is zero coefficientwise precisely when all forbidden
    slots vanish and the two endpoint checks hold. -/
theorem zero_iff (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (u₀ vLast : K) :
    (∀ j, coeff (poly n forbid Y u₀ vLast) j = 0) ↔ valid n forbid Y u₀ vLast := by
  obtain ⟨h₀,h₁⟩ := at_tail n forbid Y u₀ vLast
  constructor
  · intro h
    have eq := h₁.symm.trans (h (n+1))
    refine ⟨?_,by grind,h₀.symm.trans (h n)⟩
    intro j hj selected
    have got := (at_slot n forbid Y u₀ vLast j hj).symm.trans (h j)
    rwa [masked,if_pos selected] at got
  · rintro ⟨zeros,eq,last⟩ j
    by_cases small : j < n
    · rw [at_slot _ _ _ _ _ _ small,masked]
      split
      · exact zeros j small ‹_›
      · rfl
    by_cases atN : j = n
    · rw [atN,h₀,last]
    by_cases atNext : j = n+1
    · rw [atNext,h₁,eq]
      grind
    exact coeff_absent (below_mono (degree _ _ _ _ _) (by omega))

private theorem masked_eval (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (t : K) :
    ev (words (masked forbid Y) n) t =
      dot Y (fun j => if forbid j then t^j else 0) n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [words,ev,dot,ih,masked]
    split <;> grind

/-- The exact affine expression on source words, U[0] and V[n-1]. -/
theorem evaluate (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (u₀ vLast t : K) :
    ev (poly n forbid Y u₀ vLast) t =
      dot Y (fun j => if forbid j then t^j else 0) n +
      vLast*t^n + (u₀-Y (Panel.base+32))*t^(n+1) := by
  rw [poly,ev,ev,masked_eval]
  grind

theorem good_eval (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (u₀ vLast : K)
    (good : valid n forbid Y u₀ vLast) (t : K) :
    ev (poly n forbid Y u₀ vLast) t = 0 := by
  have van : ∀ m, m ≤ n → ev (words (masked forbid Y) m) t = 0 := by
    intro m
    induction m with
    | zero => exact fun _ => rfl
    | succ m ih =>
      intro le
      rw [words,ev,ih (by omega),masked]
      split
      · rw [good.1 m le ‹_›]
        grind
      · grind
  rw [poly,ev,ev,van n (Nat.le_refl _),good.2.1,good.2.2]
  grind

theorem roots (n : Nat) (forbid : Nat → Bool) (Y : Nat → K) (u₀ vLast : K)
    (bad : ¬valid n forbid Y u₀ vLast) (xs : List K) (nd : xs.Nodup)
    (zeros : ∀ t ∈ xs, ev (poly n forbid Y u₀ vLast) t = 0) :
    xs.length ≤ n+1 :=
  Nat.le_of_not_lt (fun h => bad ((zero_iff n forbid Y u₀ vLast).mp
    (vanish (degree n forbid Y u₀ vLast) h nd zeros)))

/-- The high coefficient U[0] - Y[B+32] is a signed correction to
    the source weight and a positive entry in the U weight. -/
def unit (i : Nat) (x : K) (j : Nat) := if j = i then x else 0

def sourceWeight (n : Nat) (forbid : Nat → Bool) (t : K) (j : Nat) :=
  (if forbid j then t^j else 0) - unit (Panel.base+32) (t^(n+1)) j

private theorem unit_dot (Y : Nat → K) (n i : Nat) (x : K) :
    dot Y (unit i x) n = if i < n then Y i*x else 0 := by
  induction n with
  | zero => rw [dot,if_neg (by omega)]
  | succ n ih =>
    rw [dot,ih,unit]
    by_cases h : n = i
    · subst n
      rw [if_pos rfl,if_neg (by omega),if_pos (by omega)]
      grind
    · rw [if_neg h]
      have lt : i < n+1 ↔ i < n := by omega
      simp only [lt]
      grind

private theorem dot_sub (Y f g : Nat → K) (n : Nat) :
    dot Y (fun i => f i - g i) n = dot Y f n - dot Y g n := by
  induction n with
  | zero => simp only [dot]; grind
  | succ n ih => simp only [dot,ih]; grind

/-- An expression on the actual three arrays, with no extra evaluation
    value assumed for a pad or endpoint. -/
theorem three_dots (n : Nat) (forbid : Nat → Bool) (Y U V : Nat → K)
    (hn : Panel.base+32 < n) (t : K) :
    ev (poly n forbid Y (U 0) (V (n-1))) t =
      dot Y (sourceWeight n forbid t) n +
      dot U (unit 0 (t^(n+1))) n + dot V (unit (n-1) (t^n)) n := by
  unfold sourceWeight
  rw [evaluate,dot_sub,unit_dot,if_pos hn,unit_dot,if_pos (by omega),
    unit_dot,if_pos (by omega)]
  grind

variable {F E : Type} [Field F] [Field E]

/-- Each parent has its own fixed layout and packet. -/
structure Test (F E K : Type) [Field F] [Field E] [Field K] where
  a : Late.Input F E K
  forbid : Nat → Bool

namespace Test
variable (p : Test F E K)

def firstU := p.a.first.p.e.up (p.a.U 0)
def lastV := p.a.first.p.e.up (p.a.V (p.a.n-1))
def layout := poly p.a.n p.forbid p.a.first.source p.firstU p.lastV
def good := valid p.a.n p.forbid p.a.first.source p.firstU p.lastV

theorem pad : p.a.first.source (Panel.base+32) = p.a.first.L 0 := by
  unfold PanelQuery.Claim.source Panel.Y
  rw [Panel.inside _ _ 32 (by decide)]
  rfl

theorem endpoints :
    (∀ j, coeff p.layout j = 0) ↔
      (∀ j, j < p.a.n → p.forbid j = true → p.a.first.source j = 0) ∧
      p.firstU = p.a.first.L 0 ∧ p.lastV = 0 := by
  rw [layout,zero_iff,valid,p.pad]

def pass (ρ σ t η : K) : Prop :=
  p.a.first.p.publicCheck ∧
    p.a.early ρ + σ*p.a.late ρ + η*ev p.layout t = 0

def bad : Prop := ¬p.good ∨ p.a.wrong

theorem stacked (t : K) :
    ev p.layout t =
      dot p.a.first.source (sourceWeight p.a.n p.forbid t) p.a.n +
      dot (fun i => p.a.first.p.e.up (p.a.U i)) (unit 0 (t^(p.a.n+1))) p.a.n +
      dot (fun i => p.a.first.p.e.up (p.a.V i)) (unit (p.a.n-1) (t^p.a.n)) p.a.n :=
  three_dots p.a.n p.forbid p.a.first.source
    (fun i => p.a.first.p.e.up (p.a.U i)) (fun i => p.a.first.p.e.up (p.a.V i))
    (by rw [p.a.length]; decide) t

theorem all_points (space : Scalar.Quartic K) :
    (∀ t, ev p.layout t = 0) ↔ p.good := by
  constructor
  · intro zero
    apply Classical.byContradiction
    intro badLayout
    have h := roots _ _ _ _ _ badLayout space.outcomes space.distinct (fun t _ => zero t)
    rw [space.cardinal,p.a.length] at h
    exact (by decide : ¬Scalar.quarticSize ≤ 2^20+1) h
  · exact fun ok t => good_eval _ _ _ _ _ ok t

theorem collapse (ok : p.good) (ρ σ t η : K) :
    p.pass ρ σ t η ↔ p.a.pass ρ σ := by
  have h : ev p.layout t = 0 := good_eval _ _ _ _ _ ok t
  rw [pass,h,Late.Input.pass]
  grind

theorem two_eta (ρ σ t η η' : K) (ne : η ≠ η')
    (one : p.pass ρ σ t η) (two : p.pass ρ σ t η') :
    p.a.pass ρ σ ∧ ev p.layout t = 0 := by
  obtain ⟨eq,z⟩ := Late.affine _ _ _ _ ne one.2 two.2
  exact ⟨⟨one.1,eq⟩,z⟩

/-- If the layout is wrong, at most n+1 points t permit more than one
    η for fixed ρ,σ. If the layout is correct, the earlier scalar bound
    applies for every t and η. -/
theorem alternatives (space : Scalar.Quartic K) (wrong : p.bad) :
    (∃ ts : List K, ts.Nodup ∧ ts.length ≤ p.a.n+1 ∧
      ∀ t, t ∉ ts → ∀ ρ σ η η', p.pass ρ σ t η → p.pass ρ σ t η' → η = η') ∨
    (∃ rs : List K, rs.Nodup ∧ rs.length ≤ 6 ∧
      ∀ ρ, ρ ∉ rs → ∀ σ σ' t η t' η', p.pass ρ σ t η → p.pass ρ σ' t' η' → σ = σ') := by
  by_cases ok : p.good
  · obtain ⟨rs,nd,len,_,thin⟩ := p.a.bound (wrong.resolve_left (fun h => h ok))
    exact Or.inr ⟨rs,nd,len,fun ρ out σ σ' t η t' η' h h' =>
      thin ρ out σ σ' ((p.collapse ok ρ σ t η).mp h) ((p.collapse ok ρ σ' t' η').mp h')⟩
  · let ts := space.successes (fun t => ev p.layout t = 0)
    have nd : ts.Nodup := List.Pairwise.filter _ space.distinct
    have mem (t : K) : t ∈ ts ↔ ev p.layout t = 0 := space.success_iff _ t
    have len := roots _ _ _ _ _ ok ts nd (fun t ht => (mem t).mp ht)
    refine Or.inl ⟨ts,nd,len,?_⟩
    intro t out ρ σ η η' one two
    exact Classical.byContradiction
      (fun ne => out ((mem t).mpr (p.two_eta ρ σ t η η' ne one two).2))

end Test

/- Finite Cartesian counts. The enumerations are mathematical lists,
   never materialized at the concrete field size. -/

def grid {X Y : Type} (xs : List X) (ys : List Y) :=
  xs.flatMap (fun x => ys.map (fun y => (x,y)))

noncomputable def hits {X : Type} (xs : List X) (event : X → Prop) := by
  classical
  exact xs.filter (fun x => decide (event x))

private theorem grid_size {X Y : Type} (xs : List X) (ys : List Y) :
    (grid xs ys).length = xs.length * ys.length := by
  induction xs with
  | nil => simp [grid]
  | cons x xs ih =>
    simp only [grid,List.flatMap_cons,List.length_append,List.length_map,
      List.length_cons,Nat.succ_mul] at ih ⊢
    omega

private theorem parts {X Y : Type} (x : X) (xs : List X) (ys : List Y)
    (event : X → Y → Prop) :
    (hits (grid (x::xs) ys) (fun s => event s.1 s.2)).length =
      (hits ys (event x)).length + (hits (grid xs ys) (fun s => event s.1 s.2)).length := by
  simp only [hits,grid,List.flatMap_cons,List.filter_append,List.length_append,
    List.filter_map,List.length_map,Function.comp_def]

private theorem rows {X Y : Type} (xs : List X) (ys : List Y)
    (event : X → Y → Prop) (mark : X → Prop) (m n : Nat)
    (small : ∀ x, ¬mark x → (hits ys (event x)).length ≤ m)
    (large : ∀ x, (hits ys (event x)).length ≤ m+n) :
    (hits (grid xs ys) (fun s => event s.1 s.2)).length ≤
      xs.length * m + (hits xs mark).length * n := by
  induction xs with
  | nil => simp [grid,hits]
  | cons x xs ih =>
    rw [parts,List.length_cons,Nat.succ_mul]
    by_cases hx : mark x
    · have len : (hits (x::xs) mark).length = (hits xs mark).length+1 := by simp [hits,hx]
      rw [len,Nat.succ_mul]
      have := large x
      omega
    · have eq : hits (x::xs) mark = hits xs mark := by simp [hits,hx]
      rw [eq]
      have := small x hx
      omega

private theorem fixed_rows {X Y : Type} (xs : List X) (ys : List Y)
    (event : X → Y → Prop) (m : Nat)
    (le : ∀ x, (hits ys (event x)).length ≤ m) :
    (hits (grid xs ys) (fun s => event s.1 s.2)).length ≤ m * xs.length := by
  have h := rows xs ys event (fun _ => False) m 0 (fun x _ => le x)
    (fun x => Nat.le_trans (le x) (Nat.le_add_right m 0))
  rw [Nat.mul_zero,Nat.add_zero,Nat.mul_comm] at h
  exact h

private theorem count_product {X Y : Type} (xs : List X) (ys : List Y)
    (f : X → Prop) (g : Y → Prop) :
    (hits (grid xs ys) (fun s => f s.1 ∧ g s.2)).length =
      (hits xs f).length * (hits ys g).length := by
  induction xs with
  | nil => simp [grid,hits]
  | cons x xs ih =>
    rw [parts x xs ys (fun x y => f x ∧ g y),ih]
    by_cases h : f x
    · have eq : (fun y => f x ∧ g y) = g := by funext y; simp [h]
      have len : (hits (x::xs) f).length = (hits xs f).length+1 := by simp [hits,h]
      rw [eq,len,Nat.succ_mul,Nat.add_comm]
    · simp [hits,h]

private theorem hit_max {X : Type} (xs : List X) (event : X → Prop) :
    (hits xs event).length ≤ xs.length := List.length_filter_le _ _

omit [Field K] in
private theorem hit_unique (space : Scalar.Quartic K) (event : K → Prop)
    (unique : ∀ x y, event x → event y → x = y) :
    (hits space.outcomes event).length ≤ 1 := by
  have nd : (space.successes event).Nodup := List.Pairwise.filter _ space.distinct
  have ok : ∀ x ∈ space.successes event, event x := fun x hx => (space.success_iff event x).mp hx
  change (space.successes event).length ≤ 1
  generalize space.successes event = xs at nd ok ⊢
  match xs with
  | [] => exact Nat.zero_le _
  | [_] => exact Nat.le_refl _
  | x::y::rest =>
    have eq := unique x y (ok x (by simp)) (ok y (by simp))
    exact False.elim ((List.nodup_cons.mp nd).1 (by simp [eq]))

def square (space : Scalar.Quartic K) := grid space.outcomes space.outcomes

omit [Field K] in
private theorem count_square (space : Scalar.Quartic K) (event : K → K → Prop)
    (mark : K → Prop) (d : Nat) (size : (space.successes mark).length ≤ d)
    (single : ∀ x, ¬mark x → ∀ y z, event x y → event x z → y = z) :
    (hits (square space) (fun s => event s.1 s.2)).length ≤
      (d+1)*Scalar.quarticSize := by
  have h := rows space.outcomes space.outcomes event mark 1 space.outcomes.length
    (fun x hx => hit_unique space (event x) (single x hx))
    (fun x => Nat.le_trans (hit_max _ _) (Nat.le_add_left _ _))
  have le : (hits space.outcomes mark).length * space.outcomes.length ≤
      d * space.outcomes.length := Nat.mul_le_mul_right _ size
  rw [←space.cardinal,Nat.succ_mul]
  unfold square
  omega

abbrev Draw (K : Type) := (K × K) × (K × K)

def draws (space : Scalar.Quartic K) := grid (square space) (square space)

omit [Field K] in
theorem population (space : Scalar.Quartic K) :
    (draws space).length = (Scalar.quarticSize * Scalar.quarticSize) *
      (Scalar.quarticSize * Scalar.quarticSize) := by
  rw [draws,grid_size,square,grid_size,space.cardinal]

namespace Test
variable (p : Test F E K) (space : Scalar.Quartic K)

/-- A draw is ((ρ,σ),(t,η)). -/
def accepts (s : Draw K) := p.pass s.1.1 s.1.2 s.2.1 s.2.2

theorem layout_count (badLayout : ¬p.good) (ρ σ : K) :
    (hits (square space) (fun s => p.pass ρ σ s.1 s.2)).length ≤
      (p.a.n+2)*Scalar.quarticSize := by
  let mark := fun t => ev p.layout t = 0
  have size : (space.successes mark).length ≤ p.a.n+1 :=
    roots _ _ _ _ _ badLayout _ (List.Pairwise.filter _ space.distinct)
      (fun t ht => (space.success_iff mark t).mp ht)
  apply count_square space (p.pass ρ σ) mark (p.a.n+1) size
  intro t h η η' one two
  exact Classical.byContradiction (fun ne => h (p.two_eta ρ σ t η η' ne one two).2)

theorem claim_count (wrong : p.a.wrong) :
    (hits (square space) (fun s => p.a.pass s.1 s.2)).length ≤ 7*Scalar.quarticSize := by
  apply count_square space p.a.pass p.a.common 6 (space.count (p.a.common_bound wrong))
  intro ρ h σ τ one two
  exact Classical.byContradiction (fun ne => h (p.a.two_sigma ρ σ τ ne one two))

/-- A correct layout gives exactly the old event for all t,η, so its
    conditional interactive error stays at most 7/q. -/
theorem correct_layout_count (ok : p.good) (wrong : p.a.wrong) :
    (hits (draws space) p.accepts).length ≤
      (7*Scalar.quarticSize)*(Scalar.quarticSize*Scalar.quarticSize) := by
  let f := fun x : K × K => p.a.pass x.1 x.2
  let g := fun _ : K × K => True
  have eq : p.accepts = fun s => f s.1 ∧ g s.2 := by
    funext s
    apply propext
    exact (p.collapse ok _ _ _ _).trans ⟨fun h => ⟨h,trivial⟩,And.left⟩
  rw [eq,draws,count_product]
  have le := hit_max (square space) g
  rw [square,grid_size,space.cardinal] at le
  exact Nat.mul_le_mul (p.claim_count space wrong) le

end Test

/-- q^4 equally likely ordered draws for a single parent, q = p^4. -/
def volume := (Scalar.quarticSize * Scalar.quarticSize) *
  (Scalar.quarticSize * Scalar.quarticSize)

/-- At most (2^20+2) q³ accepting draws whenever any check is wrong. -/
def bound := ((2^20+2)*Scalar.quarticSize)*(Scalar.quarticSize*Scalar.quarticSize)

set_option exponentiation.threshold 320 in
theorem numerical :
    bound * 2^235 < volume ∧
    ((7*Scalar.quarticSize)*(Scalar.quarticSize*Scalar.quarticSize))*2^253 < volume := by
  decide +kernel

namespace Test
variable (p : Test F E K) (space : Scalar.Quartic K)

/-- One fixed instance, summed over ρ,σ,t,η. The two cases are mutually
    exclusive, so the larger conditional bound suffices. -/
theorem count (wrong : p.bad) : (hits (draws space) p.accepts).length ≤ bound := by
  by_cases ok : p.good
  · have h := p.correct_layout_count space ok (wrong.resolve_left (fun h => h ok))
    exact Nat.le_trans h (Nat.mul_le_mul_right _ (Nat.mul_le_mul_right _
      (show 7 ≤ (2:Nat)^20+2 by decide)))
  · let event := fun (x y : K × K) => p.pass x.1 x.2 y.1 y.2
    have le (x : K × K) : (hits (square space) (event x)).length ≤
        (p.a.n+2)*Scalar.quarticSize := p.layout_count space ok x.1 x.2
    have h := fixed_rows (square space) (square space) event _ le
    have size : (square space).length = Scalar.quarticSize*Scalar.quarticSize := by
      rw [square,grid_size,space.cardinal]
    rw [size,p.a.length] at h
    exact h

set_option exponentiation.threshold 320 in
theorem uniform (wrong : p.bad) :
    (hits (draws space) p.accepts).length * 2^235 < (draws space).length := by
  rw [population]
  exact Nat.lt_of_le_of_lt (Nat.mul_le_mul_right _ (p.count space wrong)) numerical.1

end Test

/-- Separate challenge tuples and separate equations for both parents. -/
def joint (p q : Test F E K) (x y : Draw K) : Prop := p.accepts x ∧ q.accepts y

private theorem grid_mem {X Y : Type} (xs : List X) (ys : List Y) (x : X) (y : Y)
    (hx : x ∈ xs) (hy : y ∈ ys) : (x,y) ∈ grid xs ys :=
  List.mem_flatMap.mpr ⟨x,hx,List.mem_map.mpr ⟨y,hy,rfl⟩⟩

omit [Field K] in
private theorem full (space : Scalar.Quartic K) (x : Draw K) : x ∈ draws space := by
  have sq (s : K × K) : s ∈ square space :=
    grid_mem _ _ _ _ (space.exhaustive s.1) (space.exhaustive s.2)
  exact grid_mem _ _ _ _ (sq x.1) (sq x.2)

private theorem incl (p : Test F E K) (space : Scalar.Quartic K)
    (x : Draw K) (ok : p.accepts x) : x ∈ hits (draws space) p.accepts := by
  classical
  exact List.mem_filter.mpr ⟨full space x,decide_eq_true_iff.mpr ok⟩

/-- All successful joint draws project into a bounded set on one fixed
    parent's coordinates. Only that parent's marginal must be uniform
    on its four-coordinate product to apply the corresponding fraction. -/
theorem separate (p q : Test F E K) (space : Scalar.Quartic K) (bad : p.bad ∨ q.bad) :
    ∃ s : List (Draw K), s.length ≤ bound ∧
      ((∀ x y, joint p q x y → x ∈ s) ∨ (∀ x y, joint p q x y → y ∈ s)) := by
  rcases bad with h|h
  · exact ⟨_,p.count space h,Or.inl (fun x _ ok => incl p space x ok.1)⟩
  · exact ⟨_,q.count space h,Or.inr (fun _ y ok => incl q space y ok.2)⟩

/-- Count for the entire eight-coordinate product. No multiplication
    of soundness estimates is used when only one parent is wrong. -/
theorem joint_count (p q : Test F E K) (space : Scalar.Quartic K) (bad : p.bad ∨ q.bad) :
    (hits (grid (draws space) (draws space)) (fun z => joint p q z.1 z.2)).length ≤
      bound*volume := by
  unfold joint
  rw [count_product]
  have max (s : Test F E K) : (hits (draws space) s.accepts).length ≤ volume :=
    Nat.le_trans (hit_max _ _) (Nat.le_of_eq (population space))
  rcases bad with h|h
  · exact Nat.mul_le_mul (p.count space h) (max q)
  · rw [Nat.mul_comm]
    exact Nat.mul_le_mul (q.count space h) (max p)

end Gap.LayoutTest

#print axioms Gap.LayoutTest.degree
#print axioms Gap.LayoutTest.zero_iff
#print axioms Gap.LayoutTest.evaluate
#print axioms Gap.LayoutTest.good_eval
#print axioms Gap.LayoutTest.roots
#print axioms Gap.LayoutTest.three_dots
#print axioms Gap.LayoutTest.Test.pad
#print axioms Gap.LayoutTest.Test.endpoints
#print axioms Gap.LayoutTest.Test.stacked
#print axioms Gap.LayoutTest.Test.all_points
#print axioms Gap.LayoutTest.Test.collapse
#print axioms Gap.LayoutTest.Test.two_eta
#print axioms Gap.LayoutTest.Test.alternatives
#print axioms Gap.LayoutTest.population
#print axioms Gap.LayoutTest.Test.layout_count
#print axioms Gap.LayoutTest.Test.claim_count
#print axioms Gap.LayoutTest.Test.correct_layout_count
#print axioms Gap.LayoutTest.numerical
#print axioms Gap.LayoutTest.Test.count
#print axioms Gap.LayoutTest.Test.uniform
#print axioms Gap.LayoutTest.separate
#print axioms Gap.LayoutTest.joint_count
