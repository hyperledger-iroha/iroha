import WeightedWires
import WeightedCount

/-!
The endpoint is a linear functional of the pad words and the wire
classes. The verifier subtracts the publicly known constant contribution.
These are algebraic identities, conditional on the exact private read.
-/
namespace Weighted
open Setup Lean.Grind RankTwo.Rows
variable {K : Type} [Field K]

/-- The private mask weights are consecutive powers starting at X. -/
def powers (x b : K) : (d : Nat) → K → Vec K d
  | 0, _ => PUnit.unit
  | d+1, y => (y-b,powers x b d (y*x))

theorem readPowers (d : Nat) (x b y : K) (a : Vec K d) :
    JointQuery.linear d a (powers x b d y) =
      y * horner x (entries d a) - b * horner 1 (entries d a) := by
  induction d generalizing y with
  | zero => simp only [JointQuery.linear,horner,entries]; grind
  | succ d ih =>
    cases a
    rw [powers,JointQuery.linear,ih,entries,horner,horner]
    grind

def readPads (d : Nat) : (n : Nat) → Vec K n → Vec K n → Tape K d n → K
  | 0, _, _, _ => 0
  | n+1, (b,β), (x,r), (p,a) =>
    JointQuery.linear d p (powers x b d x) + readPads d n β r a

theorem padRead (d n : Nat) (β r : Vec K n) (a : Tape K d n) :
    readPads d n β r a = pads d n β r a := by
  induction n with
  | zero => rfl
  | succ n ih =>
    cases β; cases r; cases a
    rw [readPads,pads,ih,readPowers,jump]

/-- Extension words are stored as the two basis coordinates (1, ω). -/
theorem components (c u v ω : K) :
    c * (u+ω*v) = c*u + (c*ω)*v := by grind

theorem offset (w : Nat) (c : K) (v u γ : Vec K w) :
    JointQuery.linear w (wires w c v u) γ = JointQuery.linear w v γ + c * JointQuery.linear w u γ := by
  unfold wires
  induction w with
  | zero => simp only [JointQuery.linear]; grind
  | succ w ih =>
    cases v; cases u; cases γ
    simp only [blend,JointQuery.linear,ih]
    grind

/-- A nonconstant occurrence adds to its own private class. -/
def addAt {I : Type} [DecidableEq I] (v : I → K) (i : I) (c : K) : I → K :=
  fun j => if i = j then v j + c else v j

/-- Repeated occurrences of the same class accumulate their weights. -/
def scatter {I : Type} [DecidableEq I] : List (I × K) → I → K
  | [] => fun _ => 0
  | (i,c)::rows => addAt (scatter rows) i c

def read {I : Type} (v : I → K) : List (I × K) → K
  | [] => 0
  | (i,c)::rows => c*v i + read v rows

def dotList {I : Type} (v w : I → K) : List I → K
  | [] => 0
  | i::is => w i*v i + dotList v w is

theorem delta {I : Type} [DecidableEq I] (v w : I → K) (idx : List I)
    (i : I) (c : K) (nd : idx.Nodup) :
    dotList v (addAt w i c) idx =
      (if i ∈ idx then c*v i else 0) + dotList v w idx := by
  induction idx with
  | nil => simp only [dotList,List.not_mem_nil,if_false]; grind
  | cons j js ih =>
    obtain ⟨hj,hnd⟩ := List.nodup_cons.mp nd
    rw [dotList,ih hnd,dotList]
    by_cases h : i = j
    · subst j
      simp only [addAt,List.mem_cons,hj,if_true,if_false,true_or]
      grind
    · simp only [addAt,List.mem_cons,h,if_false,false_or]
      grind

theorem scatterRead {I : Type} [DecidableEq I] (v : I → K) (idx : List I)
    (nd : idx.Nodup) (full : ∀ i, i ∈ idx) (rows : List (I × K)) :
    dotList v (scatter rows) idx = read v rows := by
  induction rows with
  | nil =>
    rw [scatter,read]
    clear nd full
    induction idx with
    | nil => rfl
    | cons j js ih =>
      rw [dotList,ih]
      grind
  | cons row rows ih =>
    cases row
    rw [scatter,delta _ _ _ _ _ nd,if_pos (full _),ih,read]

/-- `known` is the sum of public and fixed wire terms. `raw` is the
    multiset of (private class, χ_r(row) * γ_wire) occurrences. -/
theorem query {I : Type} [DecidableEq I] (d n w : Nat) (β r : Vec K n)
    (a : Tape K d n) (u v γ sent : Vec K w) (known state claim : K)
    (z : I → K) (idx : List I) (nd : idx.Nodup) (full : ∀ i, i ∈ idx)
    (raw : List (I × K)) (split : JointQuery.linear w v γ = read z raw + known) :
    (pads d n β r a + JointQuery.linear w (wires w (weight n r) v u) γ =
      state - claim + JointQuery.linear w sent γ) ↔
      dotList z (scatter raw) idx + readPads d n β r a + weight n r * JointQuery.linear w u γ =
        state - claim + JointQuery.linear w sent γ - known := by
  rw [offset,split,scatterRead _ _ nd full,padRead]
  grind

#print axioms readPowers
#print axioms padRead
#print axioms components
#print axioms offset
#print axioms delta
#print axioms scatterRead
#print axioms query
end Weighted
