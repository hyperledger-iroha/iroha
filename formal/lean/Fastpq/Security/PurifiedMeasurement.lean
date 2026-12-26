import Fastpq.Security.PurifiedCircuit
import Fastpq.Security.QueryRealization
import Fastpq.Security.Verifier

/-! Project the terminal circuit on its classical work label and the
logged answers. Repeated calls select only one tensor factor. A label
determines both its whole log and its acceptance bit independently of
the unread table. Prove the partition identities by expanding the
actual basis coordinates, including the rejected outcomes. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn verify_bound(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn challenge_owned(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)

namespace Fastpq.Security.Purified
open Std Lean.Grind Hybrid Quantum Oracle Workspace XorQuery CompressedRecord OracleStep
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {R : Type} [CommRing R] {o : Alphabet}

/-- Uncontracted calls in their original order, including deterministic re-reads. -/
structure Log (o : Alphabet) where
  calls : Table
  possible : ∀ z ∈ calls, z.2 ∈ o.values z.1
  consistent : ∀ a ∈ calls, ∀ b ∈ calls, a.1 = b.1 → a = b

private theorem oneCopy (xs : Table) : xs.eraseDups.Nodup := by
  cases xs with
  | nil => simp
  | cons x xs =>
    rw [List.eraseDups_cons,List.nodup_cons]
    exact ⟨by simp [List.mem_eraseDups],oneCopy (xs.filter (fun y => !(y == x)))⟩
termination_by xs.length
decreasing_by have := List.length_filter_le (fun y => !(y == x)) xs; simp; omega

private theorem unique (xs : Table) (l : Log o) (sub : xs ⊆ l.calls) (nd : xs.Nodup) :
    (xs.map Prod.fst).Nodup := by
  induction xs with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨fresh,rest⟩ := List.nodup_cons.mp nd
    rw [List.map_cons,List.nodup_cons]
    refine ⟨?_,ih (fun z hz => sub (.tail _ hz)) rest⟩
    intro mem
    obtain ⟨y,hy,eq⟩ := List.mem_map.mp mem
    have same := l.consistent y (sub (.tail _ hy)) x (sub (.head _)) eq
    exact fresh (same ▸ hy)

def Log.factors (dev : Device R o) (l : Log o) : List (Factor R o) :=
  l.calls.eraseDups.attach.map fun z =>
    ⟨z.val.1,z.val.2,l.possible z.val (List.mem_eraseDups.mp z.property),
      dev.axis z.val.1,dev.axisWeights z.val.1⟩

theorem Log.values (dev : Device R o) (l : Log o) :
    answers (l.factors dev) = l.calls.eraseDups := by
  rw [answers,factors,List.map_map]
  change l.calls.eraseDups.attach.map Subtype.val = _
  exact List.attach_map_subtype_val _

theorem Log.addresses (dev : Device R o) (l : Log o) :
    (l.factors dev).map Factor.address = l.calls.eraseDups.map Prod.fst := by
  rw [← l.values dev,answers,List.map_map]
  rfl

/-- An explicit register for every unmeasured table cell. The same work
label always selects the same factors, regardless of these cells. -/
structure Outcome (R : Type) (logs : Nat → Log o) where
  work : Nat
  other : Table
  separate : (other.map Prod.fst).Nodup
  omitted : ∀ a ∈ other.map Prod.fst, a ∉ (logs work).calls.map Prod.fst
  input : Index → R

variable (dev : Device R o) {logs : Nat → Log o} (b : Outcome R logs)

def Outcome.fs := (logs b.work).factors dev

theorem Outcome.distinct :
    (b.other.map Prod.fst ++ (b.fs dev).map Factor.address).Nodup := by
  rw [fs,Log.addresses,List.nodup_append]
  refine ⟨b.separate,unique _ (logs b.work) (fun _ h => List.mem_eraseDups.mp h) (oneCopy _),?_⟩
  intro a ha c hc eq
  obtain ⟨y,hy,rfl⟩ := List.mem_map.mp hc
  exact b.omitted a ha (List.mem_map.mpr ⟨y,List.mem_eraseDups.mp hy,eq.symm⟩)

def Outcome.entries : State R :=
  (product (b.fs dev)).map fun i =>
    ⟨b.work,FiatShamir.rebuild b.other (b.fs dev) i,b.input i⟩

def Outcome.row (p : Parser o) : Record R Index :=
  CompressedRecord.record (b.fs dev) b.input (FiatShamir.check p b.other (b.fs dev))

/-- Undo each addressed change of basis and select its recorded answer. -/
def Outcome.probability : R := (QueryRealization.project (b.fs dev) b.input)^2

theorem Outcome.project (p : Parser o) :
    (b.row dev p).accept = b.probability dev :=
  QueryRealization.record_readout _ _ _

theorem Outcome.norm (p : Parser o) :
    total (b.entries dev) weight = mass (b.row dev p).xs (b.row dev p).input :=
  map_total _ _ _

theorem Outcome.flag (p : Parser o) :
    total (b.entries dev) (marked (frontierTest p)) = (b.row dev p).flagged := by
  rw [entries,map_total]
  unfold Record.flagged mass
  apply sum_equal (product (b.fs dev))
  intro i _
  simp only [marked,row,CompressedRecord.record,part,restrictTo,FiatShamir.check]
  split <;> simp_all <;> grind only

def wires (bs : List (Outcome R logs)) : State R := bs.flatMap (Outcome.entries dev)

def rows (p : Parser o) (keep : Nat → Bool) (bs : List (Outcome R logs)) :=
  (bs.filter (fun b => keep b.work)).map (fun b => b.row dev p)

def probability (keep : Nat → Bool) (bs : List (Outcome R logs)) :=
  total (bs.filter (fun b => keep b.work)) (Outcome.probability dev)

theorem projection (p : Parser o) (keep : Nat → Bool) (bs : List (Outcome R logs)) :
    total (rows dev p keep bs) Record.accept = probability dev keep bs := by
  rw [rows,map_total,probability]
  exact sum_equal _ (fun b _ => b.project dev p)

variable [LE R] [LT R] [LawfulOrderLT R] [IsLinearOrder R] [OrderedRing R]

/-- Derive both global mass equalities and inclusion of retained rows
from circuit evolution and a work-register predicate. -/
def partition {n : Nat} {bs : List (Outcome R logs)}
    (run : Circuit dev n (wires dev bs)) (p : Parser o) (keep : Nat → Bool) :
    Partition R (total (wires dev bs) (marked (frontierTest p))) (rows dev p keep bs) where
  all := bs.map (fun b => b.row dev p)
  normalized := by
    rw [map_total,← run.norm,wires,flat_total]
    exact sum_equal _ (fun c _ => (c.norm dev p).symm)
  marked := by
    rw [map_total,wires,flat_total]
    exact sum_equal _ (fun c _ => (c.flag dev p).symm)
  kept := by
    unfold rows
    apply List.Sublist.map
    exact List.filter_sublist

end
end Fastpq.Security.Purified
