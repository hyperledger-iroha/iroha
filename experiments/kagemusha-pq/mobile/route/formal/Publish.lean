import Triangular
/-! Fixed plaintext addition and arbitrary deterministic publication. -/
namespace Hider
open Lean.Grind

private theorem abs_total {A : Type} (l : List A) (f : A → Int) :
    mag (total l f) ≤ total l (fun a => mag (f a)) := by
  unfold mag
  induction l with
  | nil => simp [total]
  | cons a l ih =>
    simp only [total]
    omega

variable {W C : Type} [DecidableEq C]
def published (ws : List W) (cs : List C) (hash : W → C) (e : W → Int) :=
  total cs (fun c => mag (total ws (fun w => hit (hash w) c * e w)))

theorem postprocess (ws : List W) (cs : List C) (hash : W → C) (e : W → Int)
    (hc : full cs) :
    published ws cs hash e ≤ total ws (fun w => mag (e w)) := by
  unfold published
  have key (c : C) (w : W) : mag (hit (hash w) c * e w) = hit (hash w) c * mag (e w) := by
    unfold hit mag
    split <;> simp
  have h := mono cs _ _ (fun c => abs_total ws (fun w => hit (hash w) c * e w))
  simp only [key] at h
  rw [swap] at h
  unfold full at hc
  simpa only [times,hc,Int.one_mul] using h

variable {F Y : Type} [Field F] [DecidableEq Y] [DecidableEq (Out F)]
def cipher (m : Out F) (s : Seed F) (r : Source F) : Out F :=
  fun i => m i + mask s r i

omit [DecidableEq (Out F)] in
theorem cancel_plaintext (m : Out F) (s : Seed F) (a b : Source F) :
    cipher m s a = cipher m s b ↔ mask s a = mask s b := by
  constructor
  · intro eq
    funext i
    have h := congrFun eq i
    unfold cipher at h
    grind
  · intro eq
    unfold cipher
    rw [eq]

variable [DecidableEq (Seed F)] [DecidableEq (Words F 12)] [DecidableEq (Source F)]
variable (ss : List (Seed F)) (cs : List (Words F 12)) (zs : List (Out F))
variable (rs : List (Source F)) (ys : List Y) (tag : Source F → Y)

/-- The reference publication uses a uniform independent ciphertext in
place of the real one, leaving tag and seed unchanged. The same reference
works for every fixed plaintext. -/
theorem published_distance (m : Out F) (out : List C) (hash : Y × Seed F × Out F → C)
    (ho : full out) (hr : full rs) (hs : full ss) (hc : full cs) (hy : full ys) (hz : full zs)
    (nr : size rs = prime^21) (ns : size ss = prime^20) (nc : size cs = prime^12)
    (ny : size ys = 2^384) (nz : size zs = prime^8) :
    2^224 * published (space ss ys zs) out hash (deviation rs zs tag (cipher m)) <
      denom rs ss zs := by
  have un : universal ss zs (cipher m) := by
    intro a b ne
    have h := triangular ss cs zs hs hc ns nc nz a b ne
    simpa only [hit,cancel_plaintext] using h
  have q := distance rs ss ys zs tag (cipher m) hr hy hz un nr ns ny nz
  have p := postprocess (space ss ys zs) out hash (deviation rs zs tag (cipher m)) ho
  exact Int.lt_of_le_of_lt (Int.mul_le_mul_of_nonneg_left p (by decide +kernel)) q.2.2.2

end Hider

#print axioms Hider.published_distance
