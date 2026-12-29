import Std

/-!
Two authenticated histories, one child history, and one private ternary
routing value per row. The row relation has no Fiat–Shamir challenge or
probabilistic comparison. Parent verification, selector generation and
authorization are separate obligations.
-/
namespace HistoryRoute
open Lean.Grind
variable {K : Type} [Field K]

abbrev Row (K : Type) := Fin 4 → K
abbrev Table (K : Type) := Fin 32 → Row K

def empty : Row K := fun _ => 0
def scale (c : K) (x : Row K) : Row K := fun j => c * x j

theorem zeroScale (x : Row K) : scale 0 x = empty := by
  funext j
  unfold scale empty
  grind

theorem oneScale (x : Row K) : scale 1 x = x := by
  funext j
  unfold scale
  grind

/-- The first coefficient gates the local slot. The second gates the peer. -/
def left (half e t u : K) := 1 - e - half * (u - t)
def right (half e t u : K) := 1 - e - half * (u + t)
def trit (e t u : K) := u = t*t ∧ t*(u+e-1) = 0

theorem activeTrit {t u : K} (ok : trit 0 t u) :
    (t = 1 ∧ u = 1) ∨ (t = -1 ∧ u = 1) ∨ (t = 0 ∧ u = 0) := by
  unfold trit at ok
  have eq : t*((t-1)*(t+1)) = 0 := by grind
  grind

theorem insertTrit {t u : K} (ok : trit 1 t u) : t = 0 ∧ u = 0 := by
  unfold trit at ok
  have eq : t*(t*t) = 0 := by grind
  grind

def check (half e t u : K) (a b h : Row K) :=
  trit e t u ∧ scale (left half e t u) h = a ∧ scale (right half e t u) h = b

/-- Compatible union, including rows for which every limb is zero. -/
def inherited (a b h : Row K) :=
  (a = h ∧ b = empty) ∨ (a = empty ∧ b = h) ∨ (a = h ∧ b = h)

variable {half : K} (two : 2 * half = 1)

include two in
theorem alternatives (t u : K) (a b h : Row K) :
    check half 0 t u a b h ↔
      (t = 1 ∧ u = 1 ∧ a = h ∧ b = empty) ∨
      (t = -1 ∧ u = 1 ∧ a = empty ∧ b = h) ∨
      (t = 0 ∧ u = 0 ∧ a = h ∧ b = h) := by
  have l₁ : left half 0 1 1 = 1 := by unfold left; grind
  have r₁ : right half 0 1 1 = 0 := by unfold right; grind
  have l₂ : left half 0 (-1) 1 = 0 := by unfold left; grind
  have r₂ : right half 0 (-1) 1 = 1 := by unfold right; grind
  have l₃ : left half 0 0 0 = 1 := by unfold left; grind
  have r₃ : right half 0 0 0 = 1 := by unfold right; grind
  constructor
  · rintro ⟨ok, ha, hb⟩
    rcases activeTrit ok with ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩
    · rw [l₁, oneScale] at ha
      rw [r₁, zeroScale] at hb
      exact .inl ⟨rfl, rfl, ha.symm, hb.symm⟩
    · rw [l₂, zeroScale] at ha
      rw [r₂, oneScale] at hb
      exact .inr (.inl ⟨rfl, rfl, ha.symm, hb.symm⟩)
    · rw [l₃, oneScale] at ha
      rw [r₃, oneScale] at hb
      exact .inr (.inr ⟨rfl, rfl, ha.symm, hb.symm⟩)
  · rintro (⟨rfl,rfl,rfl,rfl⟩ | ⟨rfl,rfl,rfl,rfl⟩ | ⟨rfl,rfl,rfl,rfl⟩)
    · simp only [check,l₁,r₁,oneScale,zeroScale,trit]
      grind
    · simp only [check,l₂,r₂,oneScale,zeroScale,trit]
      grind
    · simp only [check,l₃,r₃,oneScale,trit]
      grind

theorem inserted (half t u : K) (a b h : Row K) :
    check half 1 t u a b h ↔ t = 0 ∧ u = 0 ∧ a = empty ∧ b = empty := by
  have hl : left half 1 0 0 = 0 := by unfold left; grind
  have hr : right half 1 0 0 = 0 := by unfold right; grind
  constructor
  · rintro ⟨ok, ha, hb⟩
    obtain ⟨rfl,rfl⟩ := insertTrit ok
    rw [hl, zeroScale] at ha
    rw [hr, zeroScale] at hb
    exact ⟨rfl, rfl, ha.symm, hb.symm⟩
  · rintro ⟨rfl,rfl,rfl,rfl⟩
    simp only [check,hl,hr,zeroScale,trit]
    grind

/-- A shared tag covers all four limbs, so choosing an unrelated limb
    independently is not part of the relation. -/
theorem exactUnion (a b h : Row K) :
    inherited a b h ↔
      (a = empty ∨ a = h) ∧ (b = empty ∨ b = h) ∧
      (a = empty → b = empty → h = empty) := by
  unfold inherited
  grind

include two in
theorem flat (a b h : Row K) :
    (∃ t u, check half 0 t u a b h) ↔ inherited a b h := by
  constructor
  · rintro ⟨t,u,ok⟩
    rw [alternatives two] at ok
    unfold inherited
    grind
  · rintro (⟨ha,hb⟩ | ⟨ha,hb⟩ | ⟨ha,hb⟩)
    · exact ⟨1,1,(alternatives two _ _ _ _ _).mpr (.inl ⟨rfl,rfl,ha,hb⟩)⟩
    · exact ⟨-1,1,(alternatives two _ _ _ _ _).mpr (.inr (.inl ⟨rfl,rfl,ha,hb⟩))⟩
    · exact ⟨0,0,(alternatives two _ _ _ _ _).mpr (.inr (.inr ⟨rfl,rfl,ha,hb⟩))⟩

abbrev Slots := Fin 32
abbrev Routing (K : Type) := Slots → K

def oneHot (k i : Slots) : K := if i = k then 1 else 0
def keep (enabled : Bool) (a : Table K) : Table K :=
  fun i => if enabled then a i else empty

/-- `N` is the operation-bound nonzero head. The position is constrained
    externally by the slot and sequence. -/
def step (k : Slots) (a b h : Table K) (N : Row K) :=
  N ≠ empty ∧ h k = N ∧ a k = empty ∧ b k = empty ∧
  ∀ i, i ≠ k → inherited (a i) (b i) (h i)

def rules (half : K) (k : Slots) (a b h : Table K) (N : Row K) (t u : Routing K) :=
  N ≠ empty ∧
  (∀ i, scale (oneHot k i) (h i) = scale (oneHot k i) N) ∧
  ∀ i, check half (oneHot k i) (t i) (u i) (a i) (b i) (h i)

include two in
theorem sound (k : Slots) (a b h : Table K) (N : Row K) (t u : Routing K)
    (ok : rules half k a b h N t u) : step k a b h N := by
  obtain ⟨nz, pos, rows⟩ := ok
  have eq := pos k
  have ins := rows k
  rw [oneHot,if_pos rfl,oneScale,oneScale] at eq
  rw [oneHot,if_pos rfl,inserted] at ins
  refine ⟨nz,eq,ins.2.2.1,ins.2.2.2,?_⟩
  intro i ne
  have r := rows i
  rw [oneHot,if_neg ne] at r
  exact (flat two _ _ _).mp ⟨t i,u i,r⟩

include two in
theorem complete (k : Slots) (a b h : Table K) (N : Row K)
    (ok : step k a b h N) : ∃ t u, rules half k a b h N t u := by
  obtain ⟨nz,eq,ha,hb,later⟩ := ok
  have existsPair (i : Slots) : ∃ t u,
      check half (oneHot k i) t u (a i) (b i) (h i) := by
    by_cases ih : i = k
    · subst i
      rw [oneHot,if_pos rfl]
      exact ⟨0,0,(inserted _ _ _ _ _ _).mpr ⟨rfl,rfl,ha,hb⟩⟩
    · rw [oneHot,if_neg ih]
      exact (flat two _ _ _).mpr (later i ih)
  obtain ⟨t,ht⟩ := Classical.axiomOfChoice existsPair
  obtain ⟨u,hu⟩ := Classical.axiomOfChoice ht
  refine ⟨t,u,nz,?_,hu⟩
  intro i
  by_cases hi : i = k
  · subst i
    rw [eq]
  · rw [oneHot, if_neg hi,zeroScale,zeroScale]

/- If an inactive slot has arbitrary public inputs under the inactive
    verification key, the history equations use its effective zero table. -/
include two in
theorem gated (k : Slots) (a b h : Table K) (own receive : Bool) (N : Row K) :
    (∃ t u, rules half k (keep own a) (keep receive b) h N t u) ↔
    step k (keep own a) (keep receive b) h N := by
  constructor
  · rintro ⟨t,u,ok⟩
    exact sound two k _ _ h N t u ok
  · exact complete two k _ _ h N

/-- Alternate enforcement of eᵢ·Hᵢ=eᵢ·N via one dot product per limb. -/
def sumOver {I : Type} (f : I → K) : List I → K
  | [] => 0
  | i::is => f i + sumOver f is

theorem isolate (k : Slots) (f : Slots → K) (s : List Slots) (nd : s.Nodup) :
    sumOver (fun i => oneHot k i * f i) s = if k ∈ s then f k else 0 := by
  induction s with
  | nil => simp [sumOver]
  | cons i is ih =>
    obtain ⟨fresh,nd⟩ := List.nodup_cons.mp nd
    rw [sumOver,ih nd]
    by_cases h : i = k
    · subst i
      rw [oneHot,if_pos rfl,if_neg fresh,if_pos List.mem_cons_self]
      grind
    · rw [oneHot,if_neg h]
      simp only [List.mem_cons,Ne.symm h,false_or]
      grind

theorem lastHead (k : Slots) (h : Table K) (N : Row K) :
    (∀ j, sumOver (fun i => oneHot k i * h i j) (List.finRange 32) = N j) ↔
    (∀ i, scale (oneHot k i) (h i) = scale (oneHot k i) N) := by
  have nd : (List.finRange 32).Nodup := by decide
  have mem : k ∈ List.finRange 32 := by
    have each : ∀ k : Slots, k ∈ List.finRange 32 := by decide
    exact each k
  have sel (j : Fin 4) := isolate k (fun i => h i j) _ nd
  constructor
  · intro sums i
    by_cases hi : i = k
    · subst i
      have eq : h k = N := by
        funext j
        exact ((sel j).trans (if_pos mem)).symm.trans (sums j)
      rw [eq]
    · rw [oneHot,if_neg hi,zeroScale,zeroScale]
  · intro eq j
    have pos := eq k
    rw [oneHot,if_pos rfl,oneScale,oneScale] at pos
    exact (sel j).trans ((if_pos mem).trans (congrFun pos j))


/- Distinct active branches each descend in the number of live slots.
    The proof works for overlapping histories. -/
open scoped Classical
noncomputable def rank (h : Table K) (s : List Slots := List.finRange 32) :=
  s.countP fun i => decide (h i ≠ empty)

theorem strict (k : Slots) (a h : Table K)
    (nz : h k ≠ empty) (none : a k = empty)
    (subset : ∀ i, i ≠ k → a i = empty ∨ a i = h i)
    (s : List Slots) :
    rank a s + (if k ∈ s then 1 else 0) ≤ rank h s := by
  unfold rank
  induction s with
  | nil => simp
  | cons i is ih =>
    rw [List.countP_cons,List.countP_cons]
    by_cases hi : i = k
    · subst i
      simp [none,nz] at ih ⊢
      omega
    · simp only [List.mem_cons, Ne.symm hi, false_or]
      rcases subset i hi with h0|h1
      · simp [h0] at ih ⊢
        omega
      · rw [h1]
        omega

theorem descent (k : Slots) (a b h : Table K) (N : Row K) (ok : step k a b h N) :
    rank a < rank h ∧ rank b < rank h := by
  obtain ⟨nz,eq,ha,hb,rows⟩ := ok
  have more : h k ≠ empty := by rw [eq]; exact nz
  have each (i : Slots) (ne : i ≠ k) := (exactUnion _ _ _).mp (rows i ne)
  have mem : ∀ k : Slots, k ∈ List.finRange 32 := by decide
  have a₁ := strict k a h more ha (fun i ne => (each i ne).1) (List.finRange 32)
  have b₁ := strict k b h more hb (fun i ne => (each i ne).2.1) (List.finRange 32)
  rw [if_pos (mem k)] at a₁ b₁
  exact ⟨a₁,b₁⟩

def pull (m : Routing K) (w : Table K) : Table K := fun i => scale (m i) (w i)
def value (w h : Table K) : K :=
  sumOver (fun i => sumOver (fun j => w i j * h i j) (List.finRange 4)) (List.finRange 32)

theorem inner (w x : Table K) (m : Routing K) :
    value w (pull m x) = value (pull m w) x := by
  have eq : (fun i j => w i j * pull m x i j) = (fun i j => pull m w i j * x i j) := by
    funext i j
    unfold pull scale
    grind
  unfold value
  simp only [show ∀ i j, w i j * pull m x i j = pull m w i j * x i j from
    fun i j => congrFun (congrFun eq i) j]

/-- Both branches are checked separately. No random scalar can cancel
    a mismatch. The pullback is exact even when an empty row admits
    different trits in different encodings. -/
theorem both (half : K) (k : Slots) (a b h : Table K) (N : Row K)
    (t u : Routing K) (ok : rules half k a b h N t u) (wa wb : Table K) :
    (value wa a, value wb b) =
    (value (pull (fun i => left half (oneHot k i) (t i) (u i)) wa) h,
     value (pull (fun i => right half (oneHot k i) (t i) (u i)) wb) h) := by
  rw [← inner,← inner]
  have ha : pull (fun i => left half (oneHot k i) (t i) (u i)) h = a :=
    funext fun i => (ok.2.2 i).2.1
  have hb : pull (fun i => right half (oneHot k i) (t i) (u i)) h = b :=
    funext fun i => (ok.2.2 i).2.2
  rw [ha,hb]

#print axioms activeTrit
#print axioms insertTrit
#print axioms alternatives
#print axioms inserted
#print axioms exactUnion
#print axioms sound
#print axioms complete
#print axioms gated
#print axioms lastHead
#print axioms descent
#print axioms both
end HistoryRoute
