import PhaseTape
import PadRounds

/-!
Algebraic messages at an identical public prefix. The raw projection pairs
can depend on the witness, the earlier masks and earlier projection messages.
They cannot depend on the independent projection pads. No claim of independence
conditioned on actual roots, and no claim about opening or recursion.
-/
namespace RankTwo.Phases.Combined
open Setup Lean.Grind RankTwo.Coupled RankTwo.AdaptiveLine
open scoped Classical

private theorem rows {X Y : Type} (xs : List X) (a b : X → List Y)
    (h : ∀ x, (a x).Perm (b x)) : (xs.flatMap a).Perm (xs.flatMap b) := by
  induction xs with
  | nil => exact List.Perm.nil
  | cons x xs ih =>
    rw [List.flatMap_cons,List.flatMap_cons]
    exact (h x).append ih

variable {K : Type} [Field K]
abbrev Pads (K : Type) := PadRounds.Tape K 2
abbrev View (K : Type) := Option (Full K × Pads K)

def emit (prior : Option (Full K)) (t : Pads K) : View K :=
  prior.map (fun x => (x,t))

def block (prior : Matrix K → Option (Full K))
    (raw : Matrix K → PadRounds.Raw K) (coin : Matrix K → PadRounds.Coin K)
    (pads : List (Pads K)) (m : Matrix K) : List (View K) :=
  pads.map (fun p => emit (prior m) (PadRounds.send 2 (raw m) (coin m) 2 p).1)

variable (pads : List (Pads K)) (once : pads.Nodup) (every : ∀ p, p ∈ pads) (odd : (2 : K) ≠ 0)
include once every odd in
theorem independent (ms : List (Matrix K)) (prior : Matrix K → Option (Full K))
    (raw : Matrix K → PadRounds.Raw K) (coin : Matrix K → PadRounds.Coin K) :
    (ms.flatMap (block prior raw coin pads)).Perm
      ((ms.map prior).flatMap (fun x => pads.map (emit x))) := by
  rw [List.flatMap_map]
  apply rows
  intro m
  have h := (PadRounds.perm 2 (raw m) (coin m) odd 2 pads once every).map (emit (prior m))
  simpa only [List.map_map,Function.comp_def,block] using h

def retain (keep : Full K → Bool) (x : Full K) := if keep x then some x else none

variable {tau : K → K} {hash : K → Oracle K} {rho : Packet K → K}
  {w v : Table K 7} {z b : K} {s : Conj K} {A B : Matrix K}
  {ms : List (Matrix K)} (cfg : Common w v z b s A B ms)
  (keep : Full K → Bool) (ok : ∀ x, keep x → good tau hash rho z b s x.1)

include cfg ok in
theorem first :
    (ms.map (retain keep ∘ full tau hash rho w v z b A)).Perm
      (ms.map (retain keep ∘ full tau hash rho w v z b B)) := by
  apply List.perm_iff_count.mpr
  intro t
  have h := events cfg keep ok (fun x => x == t)
  have distribute (x : Full K) : (retain keep x == t) =
      (if keep x then some x == t else none == t) := by
    unfold retain
    split <;> rfl
  simp only [List.count_eq_countP, List.countP_map, Function.comp_def,distribute]
  simpa only [List.countP_map, Function.comp_def, apply_ite] using h

include cfg ok odd once every in
/-- The entire earlier view and both subsequent pairs have the same
    distribution. This includes the probability of a common abort. -/
theorem jointView (a b' : Matrix K → PadRounds.Raw K)
    (c d : Matrix K → PadRounds.Coin K) :
    (ms.flatMap (block (retain keep ∘ full tau hash rho w v z b A) a c pads)).Perm
      (ms.flatMap (block (retain keep ∘ full tau hash rho w v z b B) b' d pads)) := by
  refine (independent pads once every odd ms _ a c).trans ?_
  refine List.Perm.trans ?_ (independent pads once every odd ms _ b' d).symm
  exact (first cfg keep ok).flatMap_right _

/-- Conditional composition for two ordered, freshly randomized views.
    The second experiment can depend on all earlier public messages.
    The premise must hold at each prefix, not just on average. -/
theorem ordered {X Y : Type} {l r : List X} (h : l.Perm r)
    (a b : X → List Y) (same : ∀ x, (a x).Perm (b x)) :
    (l.flatMap (fun x => (a x).map (Prod.mk x))).Perm
      (r.flatMap (fun x => (b x).map (Prod.mk x))) := by
  refine List.Perm.trans ?_ (h.flatMap_right (fun x => (b x).map (Prod.mk x)))
  exact rows l _ _ (fun x => (same x).map (Prod.mk x))

#print axioms independent
#print axioms first
#print axioms jointView
#print axioms ordered
end RankTwo.Phases.Combined
