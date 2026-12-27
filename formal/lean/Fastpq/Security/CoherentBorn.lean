import Fastpq.Security.CoherentCuts

/-! Appendix C.5. Measure a coherent state only at the end of the
computation. The outcome becomes the classical history for the next
request. The switched operations use only the public report, pre-reply
history and auxiliary sample. The original operations can use all draws. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.Coherent
open Std Lean.Grind Hybrid RawOperations RawExecution RawExperiment QuerySampler
open MaskLawSchedule (Observation)
noncomputable section
variable {R X I J B K H Ω : Type} [CommRing R] {xs : List X}

private theorem nested (us : List Ω) (xs : List X) (f : Ω × X → R) :
    total (us.flatMap (fun u => xs.map (u,·))) f =
      total us (fun u => total xs (fun x => f (u,x))) := by
  have append (as bs : List (Ω × X)) : total (as ++ bs) f = total as f + total bs f := by
    induction as <;> simp only [List.nil_append,List.cons_append,total, *,
      AddCommMonoid.zero_add,AddCommMonoid.add_assoc]
  have row (u : Ω) : total (xs.map (u,·)) f = total xs (fun x => f (u,x)) := by
    induction xs <;> simp only [List.map_cons,List.map_nil,total, *]
  induction us <;> simp only [List.flatMap_nil,List.flatMap_cons,total, *]

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

def born (d : Law R Ω) (xs : List X) (v : Ω → X → R) (norm : ∀ u, mass xs (v u) = 1) :
    Law R (Ω × X) where
  atoms := d.atoms.flatMap fun u => xs.map (u,·)
  w z := d.w z.1 * (v z.1 z.2)^2
  nonneg z := OrderedRing.mul_nonneg (d.nonneg _) OrderedRing.sq_nonneg
  normalized := by
    rw [nested]
    unfold mass at norm
    simp only [total_mul,norm,Semiring.mul_one,d.normalized]

theorem born_event (d : Law R Ω) (v : Ω → X → R) (norm : ∀ u, mass xs (v u) = 1)
    (event : Ω → X → Bool) :
    (born d xs v norm).avg (fun z => mark R (event z.1 z.2)) =
      d.avg (fun u => prob xs (event u) (v u)) := by
  simp only [born,Law.avg,nested,prob,Semiring.mul_assoc,total_mul]
  apply Workspace.sum_equal
  intro u _
  apply congrArg (d.w u * ·)
  apply Workspace.sum_equal
  intro x _
  unfold mark
  split <;> grind only

theorem interval (v : X → R) (norm : mass xs v = 1) (event : X → Bool) :
    0 ≤ prob xs event v ∧ prob xs event v ≤ 1 := by
  constructor
  · apply total_nonneg
    intro x
    split
    · exact OrderedRing.sq_nonneg
    · exact le_refl _
  · rw [← norm]
    apply total_mono
    intro x
    split
    · exact le_refl _
    · exact OrderedRing.sq_nonneg

abbrev PublicDraw (I J K : Type) := (I × Observation K) × J

/-- A coherent response circuit. Preparation and labelling may depend on
all public tapes and answers, including failure. Only the two private
operations have access to the raw sampling tape. -/
structure Machine (R I J K H : Type) [CommRing R] [LE R] (xs : List X) where
  extra : Law R J
  prepare : PublicDraw I J K → Matrix R [()] xs
  replace : Nat → PublicDraw I J K → Matrix R xs xs
  lookup : Nat → PublicDraw I J K → Matrix R xs xs
  label : PublicDraw I J K → X → H
  write : Nat → Sample I J → Matrix R xs xs
  query : Nat → Sample I J → Matrix R xs xs

variable (m : Machine R I J K H xs)

def Machine.publicCircuit : Circuit R (PublicDraw I J K) H xs :=
  ⟨m.prepare,fun j _ => m.replace j,fun j _ => m.lookup j,m.label⟩

def expose (reply : I → Raw → Observation K) (u : Sample I J) : PublicDraw I J K :=
  ((u.1.1,reply u.1.1 u.1.2),u.2)

def Machine.compile (reply : I → Raw → Observation K) : Circuit R (Sample I J) H xs :=
  ⟨m.prepare ∘ expose reply,
   fun j b u => if b then m.replace j (expose reply u) else m.write j u,
   fun j b u => if b then m.lookup j (expose reply u) else m.query j u,
   m.label ∘ expose reply⟩

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] [LE R] in
private theorem advance_public {V : Type} (start : Ω → X → R)
    (p : Gates R Ω xs) (r : Nat → V → Matrix R xs xs)
    (map : Ω → V) (u : Ω) (n : Nat) (switch : ∀ j, p j true u = r j (map u)) :
    advance (program p) start n u =
      suffix (program (fun j _ => r j)) 0 n (map u) (start u) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    change (p n true u).gate.run (advance (program p) start n u) = _
    rw [ih,switch]
    simp only [suffix,List.range'_concat,List.foldl_append,List.foldl_cons,List.foldl_nil,
      Nat.one_mul,Nat.zero_add]
    rfl

omit [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R] in
theorem Machine.switched (reply : I → Raw → Observation K) (u : Sample I J) (q : Nat) :
    let g := m.compile reply
    advance (program g.reads) (advance (program g.swaps) g.init batchCount) q u =
      m.publicCircuit.final q (expose reply u) := by
  let g := m.compile reply
  have reads := advance_public (advance (program g.swaps) g.init batchCount)
    g.reads m.lookup (expose reply) u q (fun _ => rfl)
  have swaps := advance_public g.init g.swaps m.replace (expose reply) u batchCount (fun _ => rfl)
  rw [swaps] at reads
  exact reads

def Machine.score (q : Nat) (test : H → Bool) (i : I) (obs : Observation K) :=
  m.extra.avg fun j => m.publicCircuit.measure test ((i,obs),j)
    (m.publicCircuit.final q ((i,obs),j))

theorem Machine.bounds (q : Nat) (test : H → Bool) (i : I) (obs : Observation K) :
    0 ≤ m.score q test i obs ∧ m.score q test i obs ≤ 1 := by
  let f := fun j => m.publicCircuit.measure test ((i,obs),j)
    (m.publicCircuit.final q ((i,obs),j))
  have h (j : J) : 0 ≤ f j ∧ f j ≤ 1 :=
    interval _ (m.publicCircuit.normalized q ((i,obs),j)) _
  have lo := m.extra.mono (f := fun _ => 0) (g := f) (fun j => (h j).1)
  have hi := m.extra.mono (f := f) (g := fun _ => 1) (fun j => (h j).2)
  rw [Law.const] at lo hi
  exact ⟨lo,hi⟩

end
end Fastpq.Security.Coherent
