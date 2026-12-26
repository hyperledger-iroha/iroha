import Fastpq.Security.Attempt

/-! Sampling for Appendix C.5. Construct the probability space explicitly
from the experiment up to the request and the independent block of entropy.
This gives the marginal law even when two histories or draws yield the
same visible result. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample_base(
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<

namespace Fastpq.Security.RawExperiment
open Std Lean.Grind Hybrid SimulatorLaw
attribute [local instance] Semiring.natCast
variable {R I J : Type} [CommRing R]

private theorem nested (xs : List I) (ys : List J) (v : I × J → R) :
    total (xs.flatMap fun i => ys.map (i, ·)) v =
    total xs (fun i => total ys fun j => v (i,j)) := by
  have append (as bs : List (I × J)) : total (as ++ bs) v = total as v + total bs v := by
    induction as with
    | nil => simp only [List.nil_append,total,AddCommMonoid.zero_add]
    | cons _ _ ih => simp only [List.cons_append,total,ih,AddCommMonoid.add_assoc]
  have row (i : I) : total (ys.map (i, ·)) v = total ys fun j => v (i,j) := by
    induction ys <;> simp only [List.map_nil,List.map_cons,total, *]
  induction xs <;> simp only [List.flatMap_nil,List.flatMap_cons,total, *]

private theorem indicators (xs : List I) (p : I → Bool) :
    total xs (fun i => mark R (p i)) = (xs.countP p:R) := by
  induction xs with
  | nil => simp only [List.countP_nil,total,Semiring.natCast_zero]
  | cons i xs ih =>
    rw [total,ih,List.countP_cons]
    cases p i <;> simp [mark,Semiring.natCast_succ,AddCommMonoid.add_comm,Semiring.add_zero]

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

def product (d : Law R I) (s : Law R J) : Law R (I × J) where
  atoms := d.atoms.flatMap fun i => s.atoms.map (i, ·)
  w x := d.w x.1 * s.w x.2
  nonneg x := OrderedRing.mul_nonneg (d.nonneg _) (s.nonneg _)
  normalized := by
    rw [nested]
    simp only [total_mul,s.normalized,Semiring.mul_one,d.normalized]

theorem average (d : Law R I) (s : Law R J) (f : I × J → R) :
    (product d s).avg f = d.avg (fun i => s.avg fun j => f (i,j)) := by
  simp only [product, Law.avg, nested, Semiring.mul_assoc, total_mul]

variable (e : HybridExample.Embedding R)

private theorem positive (blocks : List DrawBlock) : 0 < (space blocks).length := by
  have mem : ∃ l, l ∈ space blocks := by
    induction blocks with
    | nil => exact ⟨[],.head _⟩
    | cons x xs ih =>
      obtain ⟨l,hl⟩ := ih
      obtain ⟨raw,hraw⟩ := List.exists_mem_of_length_pos (show 0 < (Sampling.rawTapes x.width).length by
        rw [Sampling.size]; exact Nat.pow_pos (by decide))
      exact ⟨raw::l,List.mem_flatMap.mpr ⟨raw,hraw,List.mem_map.mpr ⟨l,hl,rfl⟩⟩⟩
  exact mem.elim fun _ h => List.length_pos_of_mem h

def uniform (xs : List I) (pos : 0 < xs.length) : Law R I where
  atoms := xs
  w _ := e.f (1/(xs.length:Rat))
  nonneg _ := by
    have h := e.le (Rat.le_of_lt (Rat.inv_pos.mpr (Rat.natCast_pos.mpr pos)))
    rw [Rat.div_def, Rat.one_mul]
    have z := e.natural 0
    simp only [Semiring.natCast_zero] at z
    rwa [z] at h
  normalized := by
    let c := 1/(xs.length:Rat)
    have constant (ys : List I) : total ys (fun _ => e.f c) = (ys.length:R)*e.f c := by
      induction ys with
      | nil => rw [total,List.length_nil,Semiring.natCast_zero]; grind
      | cons _ _ ih => rw [total,ih,List.length_cons,Semiring.natCast_succ]; grind
    change total xs (fun _ => e.f c) = 1
    rw [constant,← e.natural,← e.mul]
    have unit := e.natural 1
    simp only [Semiring.natCast_one] at unit
    unfold c
    rw [Rat.mul_comm,Rat.div_mul_cancel (Rat.ne_of_gt (Rat.natCast_pos.mpr pos)),unit]

abbrev Raw := List (List Nat)
def blocks := streamSchedule HybridAbort.maskCount 6
def draws := uniform e (space blocks) (positive blocks)

omit [OrderedRing R] in
theorem frequency (f : Raw → Bool) :
    (draws e).avg (fun x => mark R (f x)) = e.f (Attempt.frequency blocks f) := by
  unfold draws Law.avg
  simp only [uniform,total_mul,indicators,← e.natural,← e.mul,Attempt.frequency]
  rw [Rat.mul_comm,Rat.div_def,Rat.one_mul,Rat.div_def]

def failed (x : I × Raw) := !(check blocks x.2)

/-- Keep the history and every raw word until the final observation.
Forgetting either is just composition with the event tested here. -/
def projection (prior : Law R I) :
    Attempt.Projection e (product prior (draws e)) failed where
  History := I
  prior := prior
  observe i raw := (i,raw)
  marginal f := by
    rw [average]
    simp only [frequency,blocks,Function.comp_def]
  decode _ _ _ := rfl

theorem failure (prior : Law R I) :
    (product prior (draws e)).avg (fun x => mark R (failed x)) = e.f HybridAbort.failure :=
  (projection e prior).failure

end Fastpq.Security.RawExperiment
