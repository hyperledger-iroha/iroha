import PacketHybrid

/-!
Exact translation law for the two free cubic evaluations. In the model with
the seals replaced, fix the public data, seal-derived shift D, seed, underlying
evaluations and thirteen private tail words before drawing the sixteen fresh
head words of A. The seed and D need no distributional assumptions. The
dependent third evaluation, any public shift subtraction and the acceptance
decision must be deterministic functions of the published variables and the
common tape. No statement here authenticates a commitment or proves that a
particular implementation realizes this sampling order.
-/

namespace Hider.IdealShare
open Lean.Grind MaskedView PacketHybrid

variable {F : Type} [Field F]

/-- Fixed inputs at one stage, before the independent uniform head is drawn. -/
structure Fixed (F : Type) where
  seed : Draw F
  shift : Coins F
  body : Free F
  tail : Words F 13

/-- Add the seal-derived shift to all 29 words before applying the mask. -/
def offset (c : Fixed F) (a : Free F) : Coins F :=
  ((fun i => a i + c.shift.1 i), fun j => c.tail j + c.shift.2 j)

/-- Concatenated free cubics, packed into sixteen base-field words. -/
def response (c : Fixed F) (a : Free F) : Free F :=
  fun i => c.body i + mask c.seed (offset c a) i

private def recover (c : Fixed F) (z : Free F) : Free F :=
  fun i => z i - c.body i - stream c.seed (fun j => c.tail j + c.shift.2 j) i.val -
    c.shift.1 i

private theorem response_recover (c : Fixed F) (z : Free F) :
    response c (recover c z) = z := by
  funext i
  simp only [response,recover,offset,mask]
  grind

private theorem recover_response (c : Fixed F) (a : Free F) :
    recover c (response c a) = a := by
  funext i
  simp only [response,recover,offset,mask]
  grind

variable [DecidableEq (Free F)]
variable (xs : List (Free F))

private theorem eq_hit (c : Fixed F) (a z : Free F) :
    hit (response c a) z = hit (recover c z) a := by
  have e : response c a = z ↔ recover c z = a := by
    constructor
    · intro h
      rw [← h,recover_response]
    · intro h
      rw [← h,response_recover]
  unfold hit
  simp only [e]

/-- Each pair of free cubic values occurs exactly once as the head varies. -/
theorem uniform (hs : full xs) (c : Fixed F) (z : Free F) :
    total xs (fun a => hit (response c a) z) = 1 := by
  simp only [eq_hit]
  exact hs _

/-- A subsequent public calculation can use the uniform pair directly. -/
theorem reindex (hs : full xs) (c : Fixed F) (f : Free F → Int) :
    total xs (fun a => f (response c a)) = total xs f := by
  have e (a : Free F) := (point xs hs (response c a) f).symm
  rw [sum_eq xs e,swap]
  apply sum_eq
  intro z
  rw [times,uniform xs hs,Int.one_mul]

/-- The second state may depend on the first pair. Each state has its own
fresh head and the entire two-stage public calculation is preserved. -/
theorem adaptive (hs : full xs) (c : Fixed F) (next : Free F → Fixed F)
    (f : Free F → Free F → Int) :
    total xs (fun a =>
      let z := response c a
      total xs (fun b => f z (response (next z) b))) =
      total xs (fun x => total xs (f x)) := by
  have row (a : Free F) := reindex xs hs (next (response c a)) (f (response c a))
  dsimp only
  rw [sum_eq xs row]
  exact reindex xs hs c (fun x => total xs (f x))

variable {T Ω : Type} [DecidableEq Ω]

/-- The tape fixes both states except for adaptation to the first pair. -/
structure States (F T : Type) where
  first : T → Fixed F
  second : T → Free F → Fixed F

variable (ts : List T) (weight : T → Int) (emit : T → Free F → Free F → Ω)

/-- Histogram of joint observations in the replaced-seal experiment. -/
def paired (c : States F T) (z : Ω) : Int :=
  total ts (fun t => weight t * total xs (fun a =>
    let x := response (c.first t) a
    total xs (fun b => hit (emit t x (response (c.second t x) b)) z)))

/-- Same tape, weights and publication function with independent uniform pairs. -/
def reference (z : Ω) : Int :=
  total ts (fun t => weight t * total xs (fun x =>
    total xs (fun y => hit (emit t x y) z)))

/-- The reference contains no state parameters. The common publisher can
include the public prefix, the dependent cubic, rejection and later outputs. -/
theorem publication (hs : full xs) (c : States F T) :
    paired xs ts weight emit c = reference xs ts weight emit := by
  funext z
  unfold paired reference
  apply sum_eq
  intro t
  exact congrArg (fun n : Int => weight t * n)
    (adaptive xs hs (c.first t) (c.second t) (fun x y => hit (emit t x y) z))

variable {q N : Int} {P : Plan q} {f g : Ω → Int}

/-- Preserve strictness when mixing positive total mass. Every local estimate
has integer slack at least one before weighting. -/
private theorem strict_lift (out : List Ω) (ho : full out)
    (H : Change f g P N) (hq : 0 ≤ q) (hn : 0 < N) :
    q * deltaSum out f g < 2*N := by
  let err := fun w : P.Tape × P.State => H.weight w.1 * (P.step w.1).err w.2
  have image : deltaSum out f g = published (grid H.tapes P.states) out H.emit err := by
    simp only [deltaSum,H.image,published,err]
  rw [image]
  apply Int.lt_of_le_of_lt (Int.mul_le_mul_of_nonneg_left
    (postprocess (grid H.tapes P.states) out H.emit err ho) hq)
  have hm (t : P.Tape) (x : P.State) :
      mag (err (t,x)) = H.weight t * mag ((P.step t).err x) := by
    have hp : mag (H.weight t) = H.weight t := by unfold mag; have := H.nz t; omega
    simp only [err,mag,Int.natAbs_mul,Int.natCast_mul]
    rw [show (↑(H.weight t).natAbs : Int) = H.weight t from hp]
  have row (t : P.Tape) :
      q * total P.states (fun x => mag (err (t,x))) ≤ H.weight t * (2*P.d - 1) := by
    simp only [hm,scale]
    rw [Int.mul_left_comm]
    apply Int.mul_le_mul_of_nonneg_left _ (H.nz t)
    have h := (P.step t).bound
    omega
  have r := mono H.tapes _ _ row
  rw [scale,times,Int.mul_sub,Int.mul_one,Int.mul_left_comm,H.norm] at r
  have positive : 0 < total H.tapes H.weight := by
    have h := nn H.tapes H.weight H.nz
    have norm := H.norm
    by_cases z : total H.tapes H.weight = 0
    · rw [z,Int.zero_mul] at norm
      omega
    · omega
  rw [grid_sum]
  omega

omit [DecidableEq Ω] in
private theorem massGap (out : List Ω) (f g : Ω → Int) :
    total out g - total out f ≤ deltaSum out f g := by
  unfold deltaSum mag
  induction out with
  | nil => simp [total]
  | cons x out ih =>
    simp only [total]
    omega

variable {Y C U : Type} [DecidableEq Y] [DecidableEq C] [DecidableEq (Words F 12)]
variable [DecidableEq (Seed F)] [DecidableEq (Out F)] [DecidableEq (Source F)]
variable (cs : Alphabet (Words F 12) (prime^12)) (ys : Alphabet Y (2^384))
variable (rs : Alphabet (Source F) (prime^21)) (ss : Alphabet (Seed F) (prime^20))
variable (zs : Alphabet (Out F) (prime^8)) (out : List C)

/-- Only the four seal replacements cost distance. The change of public law
must be their stated image with the same intermediate table as the translated
pairs. A reference acceptance rate of at least one half suffices for the
second estimate. This does not model publication of rejected retry traces. -/
theorem combined (hs : full xs) (c : States F T)
    (h : full out) (draws : Seals ys rs ss zs out U)
    (yes no : List Ω) (all : full (yes ++ no)) (obs : Kernel (yes ++ no) N)
    (law : obs.ideal = reference xs ts weight emit)
    (seals : Change obs.real (paired xs ts weight emit c)
      (sealPlan cs ys rs ss zs out h draws) N)
    (hn : 0 < N) (prob : N ≤ 2 * total yes obs.ideal) :
    let a := total yes obs.real
    let b := total yes obs.ideal
    (2^222 * deltaSum (yes ++ no) obs.real obs.ideal < 2*N) ∧
    0 < a ∧
    2^221 * total yes (fun x => mag (b*obs.real x - a*obs.ideal x)) < 2*a*b := by
  rw [publication xs ts weight emit hs c,← law] at seals
  have prior := strict_lift (yes ++ no) all seals (by decide +kernel) hn
  have pb : 0 < total yes obs.ideal := by omega
  have pa : 0 < total yes obs.real := by
    have v := massGap yes obs.real obs.ideal
    have w : 0 ≤ deltaSum no obs.real obs.ideal := nn no _ (fun _ => Int.natCast_nonneg _)
    unfold deltaSum at prior v w
    simp only [append,Int.reducePow] at prior
    omega
  exact ⟨prior,pa,accepted_pairs yes no obs.real obs.ideal _ _ N pa pb obs.rp
    rfl rfl obs.rt obs.it prior prob⟩

end Hider.IdealShare
#print axioms Hider.IdealShare.uniform
#print axioms Hider.IdealShare.publication
#print axioms Hider.IdealShare.combined
