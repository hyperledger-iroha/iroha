import Count

/-!
A deterministic tag of the original input may be arbitrary. The seed list
is sampled independently of that input. The total variation numerator is
an integer with denominator 2 |R| |S| |Z|.
-/
namespace Hider
variable {R S Y Z : Type} [DecidableEq Y] [DecidableEq Z]
variable (rs : List R) (ss : List S) (ys : List Y) (zs : List Z)
variable (tag : R → Y) (pad : S → R → Z)

def universal := ∀ a b, a ≠ b →
    size zs * total ss (fun s => hit (pad s a) (pad s b)) ≤ size ss

def cell (w : Y × S × Z) (a : R) :=
  hit (tag a) w.1 * center zs (pad w.2.1 a) w.2.2

def joint (w : Y × S × Z) :=
  total rs (fun a => hit (tag a) w.1 * hit (pad w.2.1 a) w.2.2)

def tagCount (y : Y) := total rs (fun a => hit (tag a) y)

def deviation (w : Y × S × Z) :=
  size zs * joint rs tag pad w - tagCount rs tag w.1

theorem cell_sum (w : Y × S × Z) :
    deviation rs zs tag pad w = total rs (cell zs tag pad w) := by
  have p (a : R) : cell zs tag pad w a =
      size zs * (hit (tag a) w.1 * hit (pad w.2.1 a) w.2.2) + (-1) * hit (tag a) w.1 := by
    unfold cell center
    grind
  unfold deviation joint tagCount
  rw [sum_eq rs p,lin]
  grind

def space := grid ys (grid ss zs)
def numer := total (space ss ys zs) (fun w => mag (deviation rs zs tag pad w))
def denom := 2 * size rs * size ss * size zs

theorem cross_cells (hy : full ys) (hz : full zs) (a b : R) :
    total (space ss ys zs) (fun w => cell zs tag pad w a * cell zs tag pad w b) =
      hit (tag b) (tag a) * (size zs *
        (size zs * total ss (fun s => hit (pad s a) (pad s b)) - size ss)) := by
  have row (s : S) :
      total zs (fun z => center zs (pad s a) z * center zs (pad s b) z) =
        size zs * (size zs * hit (pad s a) (pad s b) + (-1)) := by
    rw [cross zs hz]; grind
  have col (y : Y) (s : S) (z : Z) :
      cell zs tag pad (y,s,z) a * cell zs tag pad (y,s,z) b =
      hit (tag a) y * (hit (tag b) y * (center zs (pad s a) z * center zs (pad s b) z)) := by
    change (_ * _) * (_ * _) = _
    grind
  unfold space
  rw [grid_sum]
  simp only [grid_sum,col,scale,row]
  rw [point ys hy]
  rw [add,scale,const]
  grind

variable [DecidableEq R]
theorem pair_bound (hy : full ys) (hz : full zs) (h : universal ss zs pad) (a b : R) :
    total (space ss ys zs) (fun w => cell zs tag pad w a * cell zs tag pad w b) ≤
      hit a b * (size zs * (size zs * size ss)) := by
  rw [cross_cells ss ys zs tag pad hy hz]
  by_cases e : a = b
  · subst b
    have hn := sz ss
    have hl := Int.mul_le_mul_of_nonneg_left
      (show size zs * size ss - size ss ≤ size zs * size ss by omega) (sz zs)
    simpa [hit,const] using hl
  · have hn := Int.mul_le_mul_of_nonneg_left
      (show size zs * total ss (fun s => hit (pad s a) (pad s b)) - size ss ≤ 0 by
        have k := h a b e
        omega) (sz zs)
    have hp : 0 ≤ hit (tag b) (tag a) := by unfold hit; split <;> decide
    have hb : hit a b = 0 := by simp [hit,e]
    simpa only [hb,Int.zero_mul,Int.mul_zero] using Int.mul_le_mul_of_nonneg_left hn hp

theorem bound (hr : full rs) (hy : full ys) (hz : full zs) (h : universal ss zs pad) :
    numer rs ss ys zs tag pad * numer rs ss ys zs tag pad ≤
      (size ys * (size ss * size zs)) * (size rs * (size zs * (size zs * size ss))) := by
  let w := space ss ys zs
  have u := cs w (deviation rs zs tag pad)
  unfold numer
  apply Int.le_trans u
  have hs : size w = size ys * (size ss * size zs) := by simp [w,space,grid_size]
  rw [← hs]
  apply Int.mul_le_mul_of_nonneg_left _ (sz w)
  simp only [cell_sum]
  rw [expand]
  have q (a : R) := mono rs _ _ (pair_bound ss ys zs tag pad hy hz h a)
  have p := mono rs _ _ q
  unfold full at hr
  simp only [times,hr,const] at p
  simpa using p

end Hider
