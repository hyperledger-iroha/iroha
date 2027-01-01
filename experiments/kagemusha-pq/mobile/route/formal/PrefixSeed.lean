import MaskedView

/-!
The first two shortened rounds supply the 28 public base words of the
Toeplitz seed. Fix all complementary tapes, including each eighth
quadratic pad. The source wrapper may depend on the fresh offset coins
but must be independent of the 14 quadratic masks used here. This is a
premise about the intermediate law after replacing the compressed seals.
The first coefficient row can depend on that wrapper. The second can
also depend on the entire first visible row. Include a rejected prefix
by extending the row functions arbitrarily there, then censoring its
output. No claim of uniformity after rejection is made.
-/
namespace Hider.PrefixSeed
open Lean.Grind MaskedView

abbrev Half (F : Type) := Words F 14

variable {F Y : Type}

def left (x : Draw F) : Half F := fun i => x ⟨i.val,by omega⟩
def right (x : Draw F) : Half F := fun i => x ⟨14+i.val,by omega⟩
def join (x y : Half F) : Draw F := fun i =>
  if h : i.val < 14 then x ⟨i.val,h⟩ else y ⟨i.val-14,by omega⟩

private theorem left_join (x y : Half F) : left (join x y) = x := by
  funext i
  simp [left,join,i.isLt]

private theorem right_join (x y : Half F) : right (join x y) = y := by
  funext i
  simp [right,join,show ¬ 14+i.val < 14 by omega]

private theorem join_split (x : Draw F) : join (left x) (right x) = x := by
  funext i
  unfold join
  split
  · rfl
  · unfold right
    congr 1
    apply Fin.ext
    simp
    omega

/-- Visible coefficients are in increasing order, low limb then high limb.
The two saved eighth pads alter only limbs 0 and 1 of their own row. -/
structure Rows (F Y : Type) where
  first : Y → Half F
  second : Y → Half F → Half F
  eighth₀ : Words F 2
  eighth₁ : Words F 2

variable [Field F]

def shorten (q : Half F) (e : Words F 2) (m : Half F) : Half F :=
  fun i => q i + (m i + if h : i.val < 2 then e ⟨i.val,h⟩ else 0)

def restore (q : Half F) (e : Words F 2) (s : Half F) : Half F :=
  fun i => s i - q i - (if h : i.val < 2 then e ⟨i.val,h⟩ else 0)

private theorem restore_shorten (q : Half F) (e : Words F 2) (m : Half F) :
    restore q e (shorten q e m) = m := by
  funext i
  unfold restore shorten
  grind

private theorem shorten_restore (q : Half F) (e : Words F 2) (s : Half F) :
    shorten q e (restore q e s) = s := by
  funext i
  unfold shorten restore
  grind

variable (q : Rows F Y)
def seed (y : Y) (m : Draw F) : Draw F :=
  let a := shorten (q.first y) q.eighth₀ (left m)
  join a (shorten (q.second y a) q.eighth₁ (right m))

def recover (y : Y) (s : Draw F) : Draw F :=
  join (restore (q.first y) q.eighth₀ (left s))
       (restore (q.second y (left s)) q.eighth₁ (right s))

theorem recover_seed (y : Y) (m : Draw F) : recover q y (seed q y m) = m := by
  simp only [recover,seed,left_join,right_join,restore_shorten,join_split]

theorem seed_recover (y : Y) (s : Draw F) : seed q y (recover q y s) = s := by
  simp only [recover,seed,left_join,right_join,shorten_restore,join_split]

theorem bijection (y : Y) (s : Draw F) :
    ∃ m, seed q y m = s ∧ ∀ t, seed q y t = s → t = m := by
  refine ⟨recover q y s,seed_recover q y s,?_⟩
  intro t ht
  rw [← ht,recover_seed]

variable [DecidableEq (Draw F)]
variable (ss : List (Draw F))

private theorem match_seed (y : Y) (s m : Draw F) :
    hit (seed q y m) s = hit (recover q y s) m := by
  have e : seed q y m = s ↔ recover q y s = m := by
    constructor
    · intro h
      rw [← h,recover_seed]
    · intro h
      rw [← h,seed_recover]
  unfold hit
  simp only [e]

/-- Each public seed has a single preimage, for each fixed wrapper. -/
theorem uniform (hs : full ss) (y : Y) (s : Draw F) :
    total ss (fun m => hit (seed q y m) s) = 1 := by
  simp only [match_seed]
  exact hs _

/-- A later calculation may depend on the original masks as well as the
public prefix. Reconstruct those masks before forming the continuation. -/
theorem reindex (hs : full ss) (y : Y) (f : Draw F → Draw F → Int) :
    total ss (fun m => f m (seed q y m)) =
      total ss (fun s => f (recover q y s) s) := by
  have e (m : Draw F) := (point ss hs (seed q y m) (f m)).symm
  rw [sum_eq ss e,swap]
  apply sum_eq
  intro s
  simp only [match_seed]
  exact point ss hs (recover q y s) (fun m => f m s)

variable [DecidableEq Y] [DecidableEq (Free F)]
variable (rs : List (Coins F)) (tag : Coins F → Y)
variable (shift : Y → Draw F → Draw F → Free F)

/-- The raw free coordinates can depend on the wrapper, the round
masks and the seed. They have no additional access to the offset coins. -/
def response (a : Coins F) (m : Draw F) : Free F :=
  let s := seed q (tag a) m
  fun i => mask s a i + shift (tag a) m s i

def reduced (y : Y) (s : Draw F) := shift y (recover q y s) s

def count (w : Y × Draw F × Free F) :=
  total rs (fun a => total ss (fun m =>
    hit (tag a) w.1 * (hit (seed q (tag a) m) w.2.1 *
      hit (response q tag shift a m) w.2.2)))

/-- This is exactly the joint input to the existing masked-view theorem.
The right side does not sample a second, independent public seed. -/
theorem count_eq (hs : full ss) (w : Y × Draw F × Free F) :
    count q ss rs tag shift w = joint rs tag (translate tag (reduced q shift)) w := by
  unfold count joint
  apply sum_eq
  intro a
  simp only [scale,match_seed]
  rw [point ss hs]
  simp only [response,seed_recover]
  rfl

variable [DecidableEq (Words F 12)] [DecidableEq (Coins F)]
variable (ys : List Y) (zs : List (Free F)) (cs : List (Words F 12))

/-- Statistical distance below 2⁻²²⁴ to a fresh free pair at the same
wrapper and public prefix. A deterministic publication can include a
completed third cubic and a public rejection marker. -/
theorem packet_distance {C : Type} [DecidableEq C] (out : List C)
    (packet : Y × Draw F × Free F → C)
    (ho : full out) (hr : full rs) (hs : full ss) (hc : full cs) (hy : full ys) (hz : full zs)
    (nr : size rs = prime^29) (ns : size ss = prime^28) (nc : size cs = prime^12)
    (ny : size ys = 2^384) (nz : size zs = prime^16) :
    2^224 * published (space ss ys zs) out packet
      (fun w => size zs * count q ss rs tag shift w - tagCount rs tag w.1) <
      denom rs ss zs := by
  simp only [count_eq q ss rs tag shift hs]
  exact MaskedView.packet_distance rs ss ys zs tag (reduced q shift) cs out packet
    ho hr hs hc hy hz nr ns nc ny nz

end Hider.PrefixSeed
#print axioms Hider.PrefixSeed.recover_seed
#print axioms Hider.PrefixSeed.seed_recover
#print axioms Hider.PrefixSeed.bijection
#print axioms Hider.PrefixSeed.uniform
#print axioms Hider.PrefixSeed.reindex
#print axioms Hider.PrefixSeed.count_eq
#print axioms Hider.PrefixSeed.packet_distance
