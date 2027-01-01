import Publish

/-!
Local statistical masking for the two free cubics (16 base words).
Fix the rest of the construction. The source tag may be any function of
the 29 fresh source words. The shift can depend on the tag and on the
independent 28-word seed. The public image may include the seed and a
third cubic computed from the two masked ones. Nothing else about the
fresh source words may enter this image.
-/
namespace Hider.MaskedView
open Lean.Grind

variable {F Y : Type} [Field F]
abbrev Free (F : Type) := Out F 16
abbrev Coins (F : Type) := Source F 16
abbrev Draw (F : Type) := Seed F 16

def translate (tag : Coins F → Y) (h : Y → Draw F → Free F)
    (s : Draw F) (r : Coins F) : Free F :=
  fun i => mask s r i + h (tag r) s i

def unshift (a z : Free F) : Free F := fun i => z i - a i

variable [DecidableEq (Free F)]
private theorem shift_hit (x a z : Free F) :
    hit (fun i => x i + a i) z = hit x (unshift a z) := by
  have e : (fun i => x i + a i) = z ↔ x = unshift a z := by
    constructor <;> intro h <;> funext i <;> have eq := congrFun h i
    · unfold unshift
      grind
    · simp only [unshift] at eq
      grind
  simp only [hit, e]

private theorem shift_sum (zs : List (Free F)) (hz : full zs)
    (a : Free F) (f : Free F → Int) :
    total zs (fun z => f (unshift a z)) = total zs f := by
  have symm (x z : Free F) : hit x z = hit z x := by
    unfold hit
    simp only [eq_comm]
  have p (z : Free F) := (point zs hz (unshift a z) f).symm
  rw [sum_eq zs p,swap]
  apply sum_eq
  intro x
  simp only [times]
  have k (z : Free F) :
      hit (unshift a z) x = hit (fun i => x i + a i) z := by
    rw [shift_hit,symm]
  rw [sum_eq zs k,hz,Int.one_mul]

variable [DecidableEq Y]
variable (rs : List (Coins F)) (ss : List (Draw F)) (ys : List Y) (zs : List (Free F))
variable (tag : Coins F → Y) (h : Y → Draw F → Free F)

private theorem translate_cell (y : Y) (s : Draw F) (z : Free F) :
    deviation rs zs tag (translate tag h) (y,s,z) =
    deviation rs zs tag mask (y,s,unshift (h y s) z) := by
  unfold deviation joint
  congr 2
  apply sum_eq
  intro r
  by_cases e : tag r = y
  · unfold translate
    rw [e,shift_hit (mask s r) (h y s) z]
  · simp [hit,e]

/-- Offsets selected from the tag and public seed preserve the exact
distance to the common reference with an independent uniform response. -/
theorem invariant (hz : full zs) :
    numer rs ss ys zs tag (translate tag h) = numer rs ss ys zs tag mask := by
  simp only [numer,space,grid_sum,translate_cell]
  apply sum_eq
  intro y
  apply sum_eq
  intro s
  exact shift_sum zs hz (h y s) (fun z => mag (deviation rs zs tag mask (y,s,z)))

variable [DecidableEq (Words F 12)] [DecidableEq (Draw F)] [DecidableEq (Coins F)]
variable (cs : List (Words F 12))

/-- TV < 2⁻²²⁴ for a fresh draw conditional on each fixed choice of
the other inputs and before any filtering on the resulting transcript. -/
theorem distance16 (hr : full rs) (hs : full ss) (hc : full cs) (hy : full ys) (hz : full zs)
    (nr : size rs = prime^29) (ns : size ss = prime^28) (nc : size cs = prime^12)
    (ny : size ys = 2^384) (nz : size zs = prime^16) :
    let n := numer rs ss ys zs tag (translate tag h)
    let d := denom rs ss zs
    0 ≤ n ∧ 0 < d ∧ (4 * prime^13) * (n*n) ≤ (2^384) * (d*d) ∧ 2^224 * n < d := by
  have u := triangular_width ss cs zs hs hc (by rw [ns,nc,nz]; decide +kernel)
  have q := bound rs ss ys zs tag mask hr hy hz u
  let n := numer rs ss ys zs tag mask
  let d := denom rs ss zs
  have pos : 0 < d := by unfold d denom; rw [nr,ns,nz]; decide +kernel
  rw [invariant rs ss ys zs tag h hz]
  have k : 4 * prime^13 * (n*n) ≤ 2^384 * (d*d) := by
    apply Int.le_trans (Int.mul_le_mul_of_nonneg_left q (by decide +kernel))
    unfold d denom
    rw [nr,ns,ny,nz]
    decide +kernel
  refine ⟨nn _ _ (fun _ => Int.natCast_nonneg _),pos,k,?_⟩
  have lt : (2^224 * 2^224) * (n*n) < d*d := by
    apply Int.lt_of_le_of_lt (Int.mul_le_mul_of_nonneg_left q (by decide +kernel))
    unfold d denom
    rw [nr,ns,ny,nz]
    decide +kernel
  have mul (x c : Int) : (c*c)*(x*x) = (c*x)*(c*x) := by grind
  rw [mul n (2^224)] at lt
  apply Int.lt_of_not_ge
  intro ge
  exact Int.not_le_of_gt lt (Int.mul_self_le_mul_self (Int.le_of_lt pos) ge)

/-- The publication can include a rejection flag, a deterministically
completed third cubic, a transcript fingerprint, or all of these. -/
theorem packet_distance {C : Type} [DecidableEq C] (out : List C)
    (packet : Y × Draw F × Free F → C)
    (ho : full out) (hr : full rs) (hs : full ss) (hc : full cs) (hy : full ys) (hz : full zs)
    (nr : size rs = prime^29) (ns : size ss = prime^28) (nc : size cs = prime^12)
    (ny : size ys = 2^384) (nz : size zs = prime^16) :
    2^224 * published (space ss ys zs) out packet (deviation rs zs tag (translate tag h)) <
      denom rs ss zs := by
  have q := distance16 rs ss ys zs tag h cs hr hs hc hy hz nr ns nc ny nz
  have t := postprocess (space ss ys zs) out packet (deviation rs zs tag (translate tag h)) ho
  exact Int.lt_of_le_of_lt (Int.mul_le_mul_of_nonneg_left t (by decide +kernel)) q.2.2.2

end Hider.MaskedView
#print axioms Hider.triangular_width
#print axioms Hider.MaskedView.invariant
#print axioms Hider.MaskedView.distance16
#print axioms Hider.MaskedView.packet_distance
