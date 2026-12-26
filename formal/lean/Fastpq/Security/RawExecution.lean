import Fastpq.Security.RawSequence

/-! A single execution for Appendix C.5. Each comparison partitions one
global sample space into its local history and fresh operand. Permuting
the fibers preserves their multiplicities. Replacing a gate advances the
cut by one instruction, so the two measurements at an internal boundary
have equal averages without an equality of probabilities as an input. -/

-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn build_unobserved<
-- Rust: crates/fastpq_prover/src/backend/deep_prover.rs::fn open_quotient_masks(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.RawExecution
open Std Lean.Grind Hybrid RawSequence RawExperiment RawTargets MaskLawEndpoint
open QuerySampler (modulus)
noncomputable section
variable {R I J Ω S : Type} [CommRing R]

private theorem perm {as bs : List I} (p : as.Perm bs) (f : I → R) :
    total as f = total bs f := by
  induction p with
  | nil => rfl
  | cons _ _ ih => rw [total,total,ih]
  | swap => simp only [total]; grind
  | trans _ _ u v => exact u.trans v

private theorem flatten (xs : List I) (part : I → List J) (f : J → R) :
    total (xs.flatMap part) f = total xs (fun i => total (part i) f) := by
  have add (a b : List J) : total (a++b) f = total a f + total b f := by
    induction a <;> simp only [List.nil_append,List.cons_append,total, *,AddCommMonoid.zero_add,
      AddCommMonoid.add_assoc]
  induction xs <;> simp only [List.flatMap_cons,List.flatMap_nil,total, *]

private theorem constant (xs : List I) (f w : I → R) (a : R) (h : ∀ i ∈ xs, f i = a) :
    total xs (fun i => w i * f i) = total xs w * a := by
  induction xs with
  | nil => simp only [total, Semiring.zero_mul]
  | cons i xs ih =>
    rw [total,total,h i (.head _),ih (fun j hj => h j (.tail _ hj)),Semiring.right_distrib]

variable [LE R]

/-- The fibers are indexed by a branch and its own coin type. All
conditions refer to samples and their masses, never to a distinguisher. -/
structure Partition (d : Law R Ω) (c : Comparison R) where
  fiber : ∀ y, (c.edit y).Coin → List Ω
  full : (c.branches.atoms.flatMap fun y =>
    (c.edit y).d.atoms.flatMap (fiber y)).Perm d.atoms
  weight : ∀ y i, total (fiber y i) d.w = c.branches.w y * (c.edit y).d.w i

theorem average {d : Law R Ω} {c : Comparison R} (p : Partition d c)
    (localScore : ∀ y, (c.edit y).Coin → R) (f : Ω → R)
    (same : ∀ y i w, w ∈ p.fiber y i → f w = localScore y i) :
    d.avg f = c.branches.avg (fun y => (c.edit y).d.avg (localScore y)) := by
  rw [Law.avg,← perm p.full,flatten]
  simp only [flatten, Law.avg, constant _ f d.w _ (same _ _),p.weight,
    Semiring.mul_assoc,total_mul]

/-- A program is evaluated twice at each cut. Instructions to its left
use the replacement and those to its right use the original operation. -/
structure Program (Ω S : Type) where
  gate : Nat → Bool → Ω → S → S

variable (p : Program Ω S) (start : Ω → S) (out : Ω → S → R) {n : Nat}

def advance : Nat → Ω → S
  | 0 => start
  | i+1 => fun w => p.gate i true w (advance i w)

def suffix (i len : Nat) (w : Ω) (s : S) :=
  (List.range' i len).foldl (fun x j => p.gate j false w x) s

def view (n i : Nat) (w : Ω) :=
  out w (suffix p i (n-i) w (advance p start i w))

omit [CommRing R] [LE R] in
theorem next (i : Fin n) (w : Ω) :
    view p start out n (i.val+1) w =
      out w (suffix p (i.val+1) (n-(i.val+1)) w (p.gate i true w (advance p start i w))) := rfl

omit [CommRing R] [LE R] in
theorem current (i : Fin n) (w : Ω) :
    view p start out n i.val w =
      out w (suffix p (i.val+1) (n-(i.val+1)) w (p.gate i false w (advance p start i w))) := by
  unfold view suffix
  rw [show n-i.val = (n-(i.val+1))+1 by omega, List.range'_succ,List.foldl_cons]

/-- Represent each instruction on its own local basis. A common decoder
takes both output vectors back to the same work space. The equalities
are on vectors, before taking the expectation over the global draws. -/
structure Cut (d : Law R Ω) (p : Program Ω S) (start : Ω → S) (out : Ω → S → R)
    (i : Fin n) (c : Comparison R) extends Partition d c where
  readout : ∀ y, Ω → S → (c.edit y).Out → R
  measure : ∀ y j w, w ∈ fiber y j → ∀ s, out w s =
    prob (c.edit y).ys (c.edit y).accept (readout y w s)
  run : ∀ y j w, w ∈ fiber y j → ∀ b,
    readout y w (suffix p (i.val+1) (n-(i.val+1)) w
      (p.gate i b w (advance p start i w))) =
    ((if b then (c.edit y).right j else (c.edit y).left j).run (c.edit y).x)

variable {p start out} {d : Law R Ω} {i : Fin n} {c : Comparison R}

theorem Cut.before (cut : Cut d p start out i c) :
    d.avg (view p start out n i.val) = left c := by
  unfold left
  apply average cut.toPartition
  intro y j w h
  rw [current p start out i,cut.measure y j w h,cut.run y j w h false]
  rfl

theorem Cut.after (cut : Cut d p start out i c) :
    d.avg (view p start out n (i.val+1)) = right c := by
  unfold right
  apply average cut.toPartition
  intro y j w h
  rw [next p start out i,cut.measure y j w h,cut.run y j w h true]
  rfl

variable {steps : Fin n → Comparison R}

theorem position (cuts : ∀ i, Cut d p start out i (steps i)) (j : Nat) (hj : j ≤ n) :
    score steps (d.avg fun w => out w (advance p start n w)) j =
      d.avg (view p start out n j) := by
  by_cases small : j < n
  · rw [score,dif_pos small]
    exact (cuts ⟨j,small⟩).before.symm
  have eq : j = n := by omega
  subst j
  rw [RawSequence.endpoint]
  apply congrArg d.avg
  funext w
  simp only [view,Nat.sub_self,suffix,List.range'_zero,List.foldl_nil]

theorem joined (cuts : ∀ i, Cut d p start out i (steps i)) :
    RawSequence.Joined steps (d.avg fun w => out w (advance p start n w)) := by
  intro i
  rw [position cuts _ i.isLt]
  exact (cuts i).after.symm


/-- History and the raw block are supplemented by independent auxiliary
coins. The intermediate state can include private registers. Only the
terminal report is exposed to the observer. -/
abbrev Sample (I J : Type) := (I × Raw) × J

structure Run (I J S K : Type) where
  initial : Sample I J → S
  swaps : Program (Sample I J) S
  reads : Program (Sample I J) S
  report : Sample I J → S → MaskLawSchedule.Observation K

variable {B K : Type} [Field B] [Field K] [IsCharP B modulus] [IsCharP K modulus]
  [DecidableEq B] [DecidableEq K] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]
  {t : Nat}
variable (e : HybridExample.Embedding R) (a : Request B K R I)
  (w : Witness a) (b : Fin batchCount → Batch R a.m t) (r : Fin t → ReadStep R B K)
  (extra : Law R J) (z : Run I J S K)

def population := product (product a.prior (draws e)) extra

def readStart := advance z.swaps z.initial batchCount

def observe (u : Sample I J) (s : S) :=
  success a u.1.1 (z.report u s) + rejection a false u.1

def afterSwaps (t : Nat) (u : Sample I J) (s : S) :=
  observe a z u (suffix z.reads 0 t u s)

def actual (t : Nat) :=
  (population e a extra).avg (fun u =>
    afterSwaps a z t u (suffix z.swaps 0 batchCount u (z.initial u)))

/-- One factorization of the execution per location. The fully switched
program must return the raw producer report, including failure. Neither
the intermediate probabilities nor a proposed hybrid bound occurs here. -/
structure Realizes where
  early : ∀ i, Cut (population e a extra) z.swaps z.initial (afterSwaps a z t) i (prior e a b i)
  late : ∀ i, Cut (population e a extra) z.reads (readStart z) (observe a z) i (later e a r i)
  terminal : ∀ u, z.report u (advance z.reads (readStart z) t u) = source a w u.1.1 u.1.2

variable {e a w b r extra z}

theorem Realizes.end_eq (ok : Realizes e a w b r extra z) :
    (population e a extra).avg (fun u =>
      observe a z u (advance z.reads (readStart z) t u)) = real e a w := by
  rw [population,RawExperiment.average,real]
  apply congrArg (product a.prior (draws e)).avg
  funext x
  simp only [observe,ok.terminal,Law.const,payoff]

theorem Realizes.center (ok : Realizes e a w b r extra z) :
    middle e a w r = (population e a extra).avg (fun u =>
      afterSwaps a z t u (advance z.swaps z.initial batchCount u)) := by
  rw [middle,← ok.end_eq,position ok.late _ (Nat.zero_le _)]
  rfl

theorem Realizes.consistent (ok : Realizes e a w b r extra z) :
    Consistent e a w b r := by
  constructor
  · rw [ok.center]
    exact joined ok.early
  · rw [← ok.end_eq]
    exact joined ok.late

theorem Realizes.start_eq (ok : Realizes e a w b r extra z) :
    original e a w b r = actual e a extra z t := by
  rw [original,ok.center,position ok.early _ (Nat.zero_le _)]
  rfl

theorem one_request {b : Fin batchCount → Batch R a.m (2^40)}
    {r : Fin (2^40) → ReadStep R B K} (ok : Realizes e a w b r extra z) :
    -e.f (1/2^72) < actual e a extra z (2^40) - simulated e a ∧
    actual e a extra z (2^40) - simulated e a < e.f (1/2^72) := by
  rw [← ok.start_eq]
  exact RawSequence.one_request e a w b r ok.consistent

end
end Fastpq.Security.RawExecution
