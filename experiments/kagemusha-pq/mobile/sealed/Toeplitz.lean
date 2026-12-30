import Std

/-!
A 4 by 16 Toeplitz map with a 19-word seed. Four output coordinates
and the 15 seed words outside a pivot interval determine the whole seed.
Only the field axioms are used for scalar arithmetic.
-/
namespace Toeplitz
open Lean.Grind

abbrev Seed (F : Type u) := Fin 19 → F
abbrev Input (F : Type u) := Fin 16 → F
abbrev Output (F : Type u) := Fin 4 → F
abbrev Outside (F : Type u) := Fin 15 → F

variable {F : Type u} [Field F]

def total : (n : Nat) → (Fin n → F) → F
  | 0, _ => 0
  | n+1, f => total n (fun j => f j.castSucc) + f (Fin.last n)

theorem total_sub {n : Nat} (f g : Fin n → F) :
    total n f - total n g = total n (fun j => f j - g j) := by
  induction n with
  | zero => simp only [total]; grind
  | succ n ih =>
    simp only [total]
    rw [← ih (fun j => f j.castSucc) (fun j => g j.castSucc)]
    grind

theorem total_single (a : F) (m n : Nat) :
    total n (fun j => if j.val = m then a else 0) = if m < n then a else 0 := by
  induction n with
  | zero => simp [total]
  | succ n ih =>
    rw [total]
    change total n (fun j => if j.val = m then a else 0) + (if n = m then a else 0) = _
    rw [ih]
    grind

/-- Field-word index used by both the native and the constraint code. -/
def slot (m : Fin 16) (i : Fin 4) : Fin 19 := ⟨3 + m.val - i.val, by omega⟩

theorem window (m : Fin 16) (i : Fin 4) :
    (slot m i).val = (3-i.val) + m.val := by unfold slot; dsimp; omega

theorem distinct (m : Fin 16) (i k : Fin 4) (h : slot m i = slot m k) :
    i = k := by
  have h' := congrArg Fin.val h
  rw [window, window] at h'
  omega

def applyMap (v : Input F) (s : Seed F) (i : Fin 4) : F :=
  total 16 (fun j => s (slot j i) * v j)

def First (v : Input F) (m : Fin 16) : Prop :=
  v m ≠ 0 ∧ ∀ j : Fin 16, j.val < m.val → v j = 0

theorem first_exists (v : Input F) (h : ∃ j, v j ≠ 0) : ∃ m, First v m := by
  obtain ⟨k,hk⟩ := h
  suffices aux : ∀ n : Nat, ∀ i : Fin 16, i.val = n → v i ≠ 0 → ∃ m, First v m from
    aux k.val k rfl hk
  intro n
  induction n using Nat.strongRecOn with
  | ind n ih =>
    intro i hi hn
    by_cases he : ∃ j : Fin 16, j.val < i.val ∧ v j ≠ 0
    · obtain ⟨j, hj, hj'⟩ := he
      exact ih j.val (by omega) j rfl hj'
    · refine ⟨i, hn, ?_⟩
      intro j hj
      exact Classical.byContradiction (fun h => he ⟨j, hj, h⟩)

/-- After k pivots are fixed, only slots m through m+3-k may still differ. -/
def Agree (m : Fin 16) (k : Nat) (s t : Seed F) : Prop :=
  ∀ l : Fin 19, l.val < m.val ∨ l.val + k ≥ m.val + 4 → s l = t l

variable {v : Input F} {m : Fin 16} {s t : Seed F}

/-- The coefficient of the current free seed coordinate is v m.
All earlier input coordinates have zero coefficient. -/
theorem row_delta (hv : First v m) (i : Fin 4) (ha : Agree m i.val s t) :
    applyMap v s i - applyMap v t i = (s (slot m i) - t (slot m i)) * v m := by
  unfold applyMap
  rw [total_sub]
  let d := (s (slot m i) - t (slot m i)) * v m
  have h : (fun j => s (slot j i) * v j - t (slot j i) * v j) =
      (fun j : Fin 16 => if j.val = m.val then d else 0) := by
    funext j
    split
    next he => have hj : j = m := Fin.ext he; subst j; dsimp [d]; grind
    next he =>
      by_cases hj : j.val < m.val
      · rw [hv.2 j hj]; grind
      · rw [ha (slot j i) (by rw [window]; omega)]; grind
  rw [h, total_single, if_pos m.isLt]

/-- Correct just one seed word, using the residual for this row. -/
def fixRow (v : Input F) (m : Fin 16) (s : Seed F) (y : Output F) (i : Fin 4) : Seed F :=
  fun l => if l = slot m i then s l + (y i - applyMap v s i) * (v m)⁻¹ else s l

theorem fix_agree (v : Input F) (m : Fin 16) (s : Seed F) (y : Output F)
    (i : Fin 4) (k : Nat) (hk : k ≤ i.val) :
    Agree m k (fixRow v m s y i) s := by
  intro l hl
  have hne : l ≠ slot m i := by intro h; subst l; rw [window] at hl; omega
  exact if_neg hne

theorem correct (hv : First v m) (s : Seed F) (y : Output F) (i : Fin 4) :
    applyMap v (fixRow v m s y i) i = y i := by
  have hd := row_delta hv i (fix_agree v m s y i i.val (Nat.le_refl _))
  have h : fixRow v m s y i (slot m i) - s (slot m i) =
      (y i - applyMap v s i) * (v m)⁻¹ := by
    rw [fixRow, if_pos rfl]
    grind
  rw [h, Semiring.mul_assoc, Field.inv_mul_cancel hv.1, Semiring.mul_one] at hd
  grind

theorem preserve (hv : First v m) (s : Seed F) (y : Output F) (i j : Fin 4)
    (hj : j.val < i.val) : applyMap v (fixRow v m s y i) j = applyMap v s j := by
  have hd := row_delta hv j (fix_agree v m s y i j.val (by omega))
  have h := fix_agree v m s y i i.val (Nat.le_refl _) (slot m j) (by rw [window]; omega)
  rw [h] at hd
  grind

/-- Seed slots outside the four consecutive pivots, enumerated in order. -/
def skip (m : Fin 16) (j : Fin 15) : Fin 19 :=
  if j.val < m.val then ⟨j.val, by omega⟩ else ⟨j.val + 4, by omega⟩

def project (m : Fin 16) (s : Seed F) : Outside F := fun j => s (skip m j)

def fill (m : Fin 16) (x : Outside F) : Seed F :=
  fun l => if h : l.val < m.val then x ⟨l.val, by omega⟩
    else if h' : l.val ≥ m.val + 4 then x ⟨l.val - 4, by omega⟩ else 0

theorem project_fill (m : Fin 16) (x : Outside F) : project m (fill m x) = x := by
  funext j
  unfold project skip
  split
  next h => simp only [fill, h, ↓reduceDIte]
  next h =>
    simp only [fill]
    rw [dif_neg (by omega), dif_pos (by omega)]
    rfl

omit [Field F] in
theorem outside_iff (m : Fin 16) (s t : Seed F) :
    project m s = project m t ↔ Agree m 0 s t := by
  constructor
  · intro h l hl
    have eq (j : Fin 15) : s (skip m j) = t (skip m j) := congrFun h j
    by_cases hbefore : l.val < m.val
    · let j : Fin 15 := ⟨l.val, by omega⟩
      have hskip : skip m j = l := by unfold skip; rw [if_pos hbefore]
      simpa only [hskip] using eq j
    · let j : Fin 15 := ⟨l.val - 4, by omega⟩
      have hskip : skip m j = l := by
        have hj : j.val = l.val - 4 := rfl
        unfold skip
        rw [if_neg (by omega)]
        apply Fin.ext
        dsimp only
        omega
      simpa only [hskip] using eq j
  · intro h
    funext j
    apply h
    unfold skip
    split <;> dsimp only <;> omega

/-- A triangular row fixes the next pivot when the preceding ones agree. -/
theorem advance (hv : First v m) (hy : applyMap v s = applyMap v t) (i : Fin 4)
    (ha : Agree m i.val s t) : Agree m (i.val + 1) s t := by
  have hd := row_delta hv i ha
  rw [congrFun hy i] at hd
  have hzero : (s (slot m i) - t (slot m i)) * v m = 0 :=
    hd.symm.trans (AddCommGroup.sub_eq_zero_iff.mpr rfl)
  have heq : s (slot m i) = t (slot m i) :=
    AddCommGroup.sub_eq_zero_iff.mp ((Field.of_mul_eq_zero hzero).resolve_right hv.1)
  intro l hl
  by_cases hl' : l = slot m i
  · rw [hl']; exact heq
  · have hne : l.val ≠ (slot m i).val := fun h => hl' (Fin.ext h)
    rw [window] at hne
    apply ha
    omega

theorem unique (hv : First v m) (hx : project m s = project m t)
    (hy : applyMap v s = applyMap v t) : s = t := by
  have h0 := (outside_iff m s t).mp hx
  have h1 := advance hv hy 0 h0
  have h2 := advance hv hy 1 h1
  have h3 := advance hv hy 2 h2
  have h4 : Agree m 4 s t := advance hv hy 3 h3
  funext l
  apply h4
  omega

/-- Four residual updates in row order. -/
def solve (v : Input F) (m : Fin 16) (x : Outside F) (y : Output F) : Nat → Seed F
  | 0 => fill m x
  | k+1 => if h : k < 4 then fixRow v m (solve v m x y k) y ⟨k,h⟩ else solve v m x y k

theorem progress (hv : First v m) (x : Outside F) (y : Output F)
    (k : Nat) (hk : k ≤ 4) :
    project m (solve v m x y k) = x ∧
    ∀ i : Fin 4, i.val < k → applyMap v (solve v m x y k) i = y i := by
  induction k with
  | zero =>
    rw [solve]
    exact ⟨project_fill m x, by intro i hi; omega⟩
  | succ k ih =>
    obtain ⟨hx, hy⟩ := ih (by omega)
    have h : k < 4 := by omega
    let i : Fin 4 := ⟨k,h⟩
    rw [solve, dif_pos h]
    constructor
    · exact ((outside_iff _ _ _).mpr (fix_agree v m (solve v m x y k) y i 0
        (Nat.zero_le _))).trans hx
    · intro j hj
      by_cases he : j = i
      · subst j; exact correct hv _ _ _
      · have hlt : j.val < k := by
          have hi : i.val = k := rfl
          omega
        exact (preserve hv _ _ i j hlt).trans (hy j hlt)

def encode (v : Input F) (m : Fin 16) (s : Seed F) : Outside F × Output F :=
  (project m s, applyMap v s)

def decode (v : Input F) (m : Fin 16) (p : Outside F × Output F) : Seed F :=
  solve v m p.1 p.2 4

theorem right_inverse (hv : First v m) (p : Outside F × Output F) :
    encode v m (decode v m p) = p := by
  obtain ⟨hx,hy⟩ := progress hv p.1 p.2 4 (Nat.le_refl _)
  exact Prod.ext hx (funext (fun i => hy i i.isLt))

theorem left_inverse (hv : First v m) (s : Seed F) :
    decode v m (encode v m s) = s := by
  have h := right_inverse hv (encode v m s)
  exact unique hv (congrArg Prod.fst h) (congrArg Prod.snd h)

/-- Every nonzero input yields a bijection between the 19 seed words and
the 15 free words together with the four Toeplitz output words. -/
theorem bijection (v : Input F) (h : ∃ j, v j ≠ 0) :
    ∃ m, First v m ∧
      (∀ p, encode v m (decode v m p) = p) ∧
      (∀ s, decode v m (encode v m s) = s) := by
  obtain ⟨m,hv⟩ := first_exists v h
  exact ⟨m, hv, right_inverse hv, left_inverse hv⟩

/-- Fixing any output leaves precisely the 15 independently chosen outside slots. -/
theorem output_fiber (hv : First v m) (y : Output F) :
    (∀ x, project m (decode v m (x,y)) = x ∧ applyMap v (decode v m (x,y)) = y) ∧
    (∀ s, applyMap v s = y → decode v m (project m s,y) = s) := by
  constructor
  · intro x
    have h := right_inverse hv (x,y)
    exact ⟨congrArg Prod.fst h, congrArg Prod.snd h⟩
  · intro s hs
    rw [← hs]
    exact left_inverse hv s

end Toeplitz
