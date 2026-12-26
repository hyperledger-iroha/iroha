import PadRounds
import Vandermonde

/-!
At a fixed public prefix, a uniform 28-word sample block gives four
uniform extension words even at each fixed value of the 20 retained
coordinates. Pair order is low limb, high limb within each extension
word, followed by two consecutive words per round. The proof treats a
coordinate isomorphism explicitly and does not model actual commitments.
-/
namespace PadMix
open Lean.Grind
open scoped Classical

abbrev Words (F : Type) := PadNodes.Block F 28
abbrev Tail (F : Type) := PadNodes.Block F 20
abbrev Head (F : Type) := PadNodes.Block F 8
abbrev Pads (K : Type) := PadRounds.Tape K 2

/-- An extension word is represented by exactly two base words. -/
structure Coordinates (F K : Type) where
  pack : F × F → K
  limbs : K → F × F
  left : ∀ x, limbs (pack x) = x
  right : ∀ x, pack (limbs x) = x

variable {F K : Type} (e : Coordinates F K)

def head (w : Words F) : Head F := fun j => w ⟨j.val, by omega⟩

def tail (w : Words F) : Tail F := fun i => w ⟨8+i.val, by omega⟩

def join (h : Head F) (t : Tail F) : Words F := fun i =>
  if b : i.val < 8 then h ⟨i.val,b⟩ else t ⟨i.val-8, by omega⟩

private theorem headJoin (h : Head F) (t : Tail F) : head (join h t) = h := by
  funext j
  simp only [head, join, dif_pos j.isLt]

private theorem tailJoin (h : Head F) (t : Tail F) : tail (join h t) = t := by
  funext i
  simp only [tail, join, dif_neg (show ¬8+i.val < 8 by omega)]
  exact congrArg t (Fin.ext (by simp))

private theorem splitJoin (w : Words F) : join (head w) (tail w) = w := by
  funext i
  unfold join
  split
  · rfl
  · exact congrArg w (Fin.ext (by simp; omega))

def group (h : Head F) : Pads K :=
  (((),(e.pack (h 0,h 1), e.pack (h 2,h 3))),
       (e.pack (h 4,h 5), e.pack (h 6,h 7)))

def ungroup (p : Pads K) : Head F :=
  let ((_,(a,b)),(c,d)) := p
  fun j => match j.val with
    | 0 => (e.limbs a).1
    | 1 => (e.limbs a).2
    | 2 => (e.limbs b).1
    | 3 => (e.limbs b).2
    | 4 => (e.limbs c).1
    | 5 => (e.limbs c).2
    | 6 => (e.limbs d).1
    | _ => (e.limbs d).2

private theorem ungroupGroup (h : Head F) : ungroup e (group e h) = h := by
  funext j
  simp only [ungroup, group, e.left]
  obtain ⟨j,hj⟩ := j
  match j with
  | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 => rfl
  | _+8 => omega

private theorem groupUngroup (p : Pads K) : group e (ungroup e p) = p := by
  obtain ⟨⟨⟨⟩,a,b⟩,c,d⟩ := p
  change (((),(e.pack (e.limbs a),e.pack (e.limbs b))),
    (e.pack (e.limbs c),e.pack (e.limbs d))) = _
  simp only [e.right]
  rfl

variable [Field F]

/-- For each original index i = 8+k, add that word to base slot i mod 8. -/
def offset (t : Tail F) (j : Fin 8) : F :=
  (List.finRange 20).foldr
    (fun k acc => if (8+k.val)%8 = j.val then t k + acc else acc) 0

def mix (w : Words F) : Pads K × Tail F :=
  (group e (fun j => head w j + offset (tail w) j), tail w)

def unmix (y : Pads K × Tail F) : Words F :=
  join (fun j => ungroup e y.1 j - offset y.2 j) y.2

theorem left (w : Words F) : unmix e (mix e w) = w := by
  simp only [unmix,mix,ungroupGroup]
  have eq : (fun j => head w j + offset (tail w) j - offset (tail w) j) = head w := by
    funext i
    grind
  rw [eq, splitJoin]

theorem right (y : Pads K × Tail F) : mix e (unmix e y) = y := by
  simp only [mix,unmix,headJoin,tailJoin]
  have eq : (fun j => ungroup e y.1 j - offset y.2 j + offset y.2 j) =
      ungroup e y.1 := by
    funext i
    grind
  rw [eq, groupUngroup]

variable (words : List (Words F)) (once : words.Nodup) (all : ∀ w, w ∈ words)

include once all in
/-- The joint output includes a retained tail. Every pair of a pad tape
    and a retained tail appears exactly once. -/
theorem count (y : Pads K × Tail F) :
    (words.map (mix e)).count y = 1 := by
  have iff : ∀ w, mix e w = y ↔ w = unmix e y := by
    intro w
    constructor
    · rintro rfl
      exact (left e w).symm
    · rintro rfl
      exact right e y
  have test : ∀ w, (mix e w == y) = (w == unmix e y) := by
    intro w
    apply Bool.eq_iff_iff.mpr
    simp only [beq_iff_eq]
    exact iff w
  rw [List.count_eq_countP, List.countP_map]
  change words.countP (fun w => mix e w == y) = 1
  simp only [test, ← List.count_eq_countP]
  rw [once.count, if_pos (all _)]

noncomputable def atTail (t : Tail F) : List (Pads K) :=
  ((words.map (mix e)).filter (fun y => y.2 == t)).map Prod.fst

include once all in
theorem slice (t : Tail F) (p : Pads K) :
    (atTail e words t).count p = 1 := by
  have test : ∀ y : Pads K × Tail F, ((y.1 == p) && (y.2 == t)) = (y == (p,t)) := by
    rintro ⟨u,v⟩
    apply Bool.eq_iff_iff.mpr
    simp only [Bool.and_eq_true,beq_iff_eq,Prod.mk.injEq]
  rw [atTail,List.count_eq_countP,List.countP_map,List.countP_filter]
  change (words.map (mix e)).countP (fun y => (y.1 == p) && (y.2 == t)) = 1
  simp only [test, ← List.count_eq_countP]
  exact count e words once all (p,t)

include once all in
theorem uniform (t : Tail F) (pads : List (Pads K)) (one : pads.Nodup)
    (full : ∀ p, p ∈ pads) :
    (atTail e words t).Perm pads := by
  apply List.perm_iff_count.mpr
  intro p
  rw [slice e words once all,one.count,if_pos (full _)]

include once all in
/-- Two adaptive rounds at each fixed retained tail. -/
theorem messages [Field K] (odd : (2 : K) ≠ 0) (t : Tail F)
    (raw : PadRounds.Raw K) (coin : PadRounds.Coin K)
    (pads : List (Pads K)) (one : pads.Nodup) (full : ∀ p, p ∈ pads) :
    ((atTail e words t).map (fun p => (PadRounds.send 2 raw coin 2 p).1)).Perm pads :=
  ((uniform e words once all t pads one full).map _).trans
    (PadRounds.perm 2 raw coin odd 2 pads one full)

include once all in
/-- Composition with the 28 evaluations of the polynomial's low block
    and fixed high tail. Each joint pad-tape and tail value occurs once. -/
theorem fromCoefficients (x fixed : Words F) (h : PadNodes.distinct x)
    (y : Pads K × Tail F) :
    ((words.map (PadNodes.samples x fixed)).map (mix e)).count y = 1 := by
  have pp := (PadNodes.quartetPads x fixed h words once all).map (mix e)
  rw [pp.count_eq y]
  exact count e words once all y

#print axioms PadMix.left
#print axioms PadMix.right
#print axioms PadMix.count
#print axioms PadMix.uniform
#print axioms PadMix.messages
#print axioms PadMix.fromCoefficients
end PadMix
