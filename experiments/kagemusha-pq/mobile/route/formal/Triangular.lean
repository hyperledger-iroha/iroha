import Goldilocks
import Injection

/-!
The pad is A + T_s B with entries s[i+j]. If B differs, choose the
largest index where it differs. Outside a consecutive window of m
seed symbols the remaining twelve determine all collisions uniquely.
-/
namespace Hider
open Lean.Grind
abbrev Words (F : Type) (n : Nat) := Fin n → F
abbrev Source (F : Type) (m : Nat := 8) := Words F m × Words F 13
abbrev Seed (F : Type) (m : Nat := 8) := Words F (m+12)
abbrev Out (F : Type) (m : Nat := 8) := Words F m
variable {F : Type} [Field F]

def entry {n : Nat} (b : Words F n) (i : Nat) :=
  if h : i < n then b ⟨i,h⟩ else 0

def sigma (f : Nat → F) : Nat → F
  | 0 => 0
  | n+1 => sigma f n + f n

section
variable {m : Nat}
def stream (s : Seed F m) (b : Words F 13) (i : Nat) :=
  sigma (fun j => entry s (i+j) * entry b j) 13

def mask (s : Seed F m) (r : Source F m) : Out F m :=
  fun i => r.1 i + stream s r.2 i.val

private theorem diff_sum (s t : Seed F m) (b c : Words F 13) (i n : Nat) :
    sigma (fun j => (entry s (i+j) - entry t (i+j)) * (entry b j - entry c j)) n =
    (sigma (fun j => entry s (i+j) * entry b j) n -
     sigma (fun j => entry s (i+j) * entry c j) n) -
    (sigma (fun j => entry t (i+j) * entry b j) n -
     sigma (fun j => entry t (i+j) * entry c j) n) := by
  induction n with
  | zero => simp only [sigma]; grind
  | succ n ih => simp only [sigma,ih]; grind

private theorem subcancel (a b x y w z : F)
    (h : a+x = b+y) (k : a+w = b+z) : x-y-(w-z) = 0 := by grind

private theorem diff_zero (s t : Seed F m) (a b : Source F m)
    (hs : mask s a = mask s b) (ht : mask t a = mask t b)
    (i : Nat) (hi : i < m) :
    sigma (fun j => (entry s (i+j) - entry t (i+j)) * (entry a.2 j - entry b.2 j)) 13 = 0 := by
  rw [diff_sum]
  exact subcancel (a.1 ⟨i,hi⟩) (b.1 ⟨i,hi⟩) _ _ _ _
    (congrFun hs ⟨i,hi⟩) (congrFun ht ⟨i,hi⟩)

private theorem largest (f : Nat → F) (n : Nat) (p : ∃ j, j < n ∧ f j ≠ 0) :
    ∃ j, j < n ∧ f j ≠ 0 ∧ ∀ k, j < k → k < n → f k = 0 := by
  induction n with
  | zero => obtain ⟨j,h,_⟩ := p; omega
  | succ n ih =>
    by_cases q : f n = 0
    · have pp : ∃ j, j < n ∧ f j ≠ 0 := by
        obtain ⟨j,h,hj⟩ := p
        have : j ≠ n := by intro h'; rw [h'] at hj; contradiction
        exact ⟨j,by omega,hj⟩
      obtain ⟨j,h,g,k⟩ := ih pp
      refine ⟨j,by omega,g,?_⟩
      intro m hm hmn
      by_cases me : m = n
      · rw [me,q]
      · exact k m hm (by omega)
    · exact ⟨n,by omega,q,fun _ _ _ => by omega⟩

private theorem isolated (f : Nat → F) (j n : Nat)
    (h : ∀ k, k < n → k ≠ j → f k = 0) :
    sigma f n = if j < n then f j else 0 := by
  induction n with
  | zero => simp [sigma]
  | succ n ih =>
    rw [sigma,ih (fun k hk => h k (by omega))]
    by_cases e : n = j
    · subst n
      simp; grind
    · rw [h _ (by omega) e]
      have : j < n+1 ↔ j < n := by omega
      simp [this]; grind

private theorem cancel_diff (x y z : F) (nz : z ≠ 0) (h : (x-y)*z = 0) : x=y := by
  have g := Field.mul_inv_cancel nz
  have k : ((x-y)*z)*z⁻¹ = 0 := by rw [h]; grind
  grind

def kept (j : Nat) (s : Seed F m) : Words F 12 :=
  fun i => entry s (if i.val < j then i.val else i.val + m)

theorem determined (a b : Source F m) (j : Nat) (hj : j < 13)
    (d : entry a.2 j - entry b.2 j ≠ 0)
    (top : ∀ k, j < k → k < 13 → entry a.2 k - entry b.2 k = 0)
    (s t : Seed F m) (hs : mask s a = mask s b) (ht : mask t a = mask t b)
    (same : kept j s = kept j t) : s = t := by
  have equal (n : Nat) (hn : n < m+12) : entry s n = entry t n := by
    induction n using Nat.strongRecOn with
    | ind n ih =>
      by_cases lo : n < j
      · have eq := congrFun same ⟨n,by omega⟩
        simp only [kept,if_pos lo] at eq
        exact eq
      by_cases hi : n ≥ j+m
      · have eq := congrFun same ⟨n-m,by omega⟩
        have notlo : ¬ n-m < j := by omega
        simp only [kept,if_neg notlo,show n-m+m=n by omega] at eq
        exact eq
      let i := n-j
      have ind : i+j = n := by dsimp [i]; omega
      have ri : i < m := by dsimp [i]; omega
      have hh := diff_zero s t a b hs ht i ri
      let f := fun k => (entry s (i+k) - entry t (i+k)) * (entry a.2 k - entry b.2 k)
      have supp (k : Nat) (hk : k < 13) (ne : k ≠ j) : f k = 0 := by
        dsimp only [f]
        by_cases sm : k < j
        · rw [ih (i+k) (by omega) (by omega)]
          grind
        · rw [top k (by omega) hk]
          grind
      change sigma f 13 = 0 at hh
      rw [isolated f j 13 supp,if_pos hj] at hh
      dsimp only [f] at hh
      rw [ind] at hh
      exact cancel_diff _ _ _ d hh
  funext i
  simpa [entry,i.isLt] using equal i.val i.isLt


private theorem side {a b : Source F m} (ne : a ≠ b) (s : Seed F m) (h : mask s a = mask s b) :
    ∃ j, j < 13 ∧ entry a.2 j - entry b.2 j ≠ 0 := by
  apply Classical.byContradiction
  intro none
  have e : a.2 = b.2 := by
    funext i
    have z : entry a.2 i.val - entry b.2 i.val = 0 :=
      Classical.byContradiction (fun p => none ⟨i.val,i.isLt,p⟩)
    simp only [entry,dif_pos i.isLt,Fin.eta] at z
    grind
  apply ne
  refine Prod.ext ?_ e
  funext i
  have q := congrFun h i
  simp only [mask,e] at q
  grind

open Classical in
theorem compress (a b : Source F m) (ne : a ≠ b) :
    ∃ g : Seed F m → Words F 12, ∀ s t, mask s a = mask s b → mask t a = mask t b →
      g s = g t → s = t := by
  by_cases p : ∃ u, mask u a = mask u b
  · obtain ⟨u,hu⟩ := p
    obtain ⟨j,hj,d,top⟩ := largest _ 13 (side ne u hu)
    exact ⟨kept j,determined a b j hj d top⟩
  · exact ⟨kept 0, fun s _ h _ _ => (p ⟨s,h⟩).elim⟩

variable [DecidableEq (Seed F m)] [DecidableEq (Words F 12)] [DecidableEq (Out F m)]
variable (ss : List (Seed F m)) (cs : List (Words F 12)) (zs : List (Out F m))

theorem triangular_width (hs : full ss) (hc : full cs)
    (card : size zs * size cs ≤ size ss) :
    universal ss zs mask := by
  intro a b ne
  obtain ⟨g,inj⟩ := compress a b ne
  let f := fun s => hit (mask s a) (mask s b)
  have bit (s : Seed F m) : f s = 0 ∨ f s = 1 := by
    unfold f hit
    split <;> simp
  have ok (s : Seed F m) (he : f s = 1) : mask s a = mask s b := by
    unfold f hit at he
    split at he
    · assumption
    · contradiction
  have ct := inject_count ss cs hs hc f bit g (fun s t h k => inj s t (ok s h) (ok t k))
  apply Int.le_trans (Int.mul_le_mul_of_nonneg_left ct (sz zs))
  exact card

end

variable [DecidableEq (Seed F)] [DecidableEq (Words F 12)] [DecidableEq (Out F)]
variable (ss : List (Seed F)) (cs : List (Words F 12)) (zs : List (Out F))

theorem triangular (hs : full ss) (hc : full cs)
    (ns : size ss = prime^20) (nc : size cs = prime^12) (nz : size zs = prime^8) :
    universal ss zs mask := by
  apply triangular_width ss cs zs hs hc
  rw [nz,nc,ns]
  decide +kernel

variable {Y : Type} [DecidableEq Y] [DecidableEq (Source F)]
variable (rs : List (Source F)) (ys : List Y) (tag : Source F → Y)

/-- The only premises are complete finite enumerations and their cardinalities.
The seed family itself supplies the universal bound. -/
theorem mask_distance (hr : full rs) (hs : full ss) (hc : full cs) (hy : full ys) (hz : full zs)
    (nr : size rs = prime^21) (ns : size ss = prime^20) (nc : size cs = prime^12)
    (ny : size ys = 2^384) (nz : size zs = prime^8) :
    let n := numer rs ss ys zs tag mask
    let d := denom rs ss zs
    0 ≤ n ∧ 0 < d ∧ (4 * prime^13) * (n*n) ≤ (2^384) * (d*d) ∧ 2^224 * n < d :=
  distance rs ss ys zs tag mask hr hy hz (triangular ss cs zs hs hc ns nc nz) nr ns ny nz

end Hider

#print axioms Hider.determined
#print axioms Hider.triangular
#print axioms Hider.mask_distance
