import Fastpq.Security.DeepGeometry

/-! Adapters from indexed committed leaves to the field functions used by
interactive soundness. Initial leaves use the original LDE index. At each
FRI stage a leaf is a strided fiber. Reading a committed function at the
ordered fiber points recovers the entire indexed leaf, entry for entry.
The binding of an authenticated opening to its leaf remains separate. -/

-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn omitted_coordinate(
-- Rust: crates/fastpq_prover/src/backend/deep_proof/fri_values.rs::fn expand(&self,
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_LENGTHS:
-- Rust: crates/fastpq_prover/src/backend/deep_geometry.rs::const FRI_ARITIES:
-- Rust: crates/fastpq_prover/src/backend/deep_composition.rs::fn base_value_at(&self, point:

namespace Fastpq.Security.DeepTables
open Lean.Grind QueryPathsAlgebra OpeningPrivacy DeepVerifier FixedView
open QuerySampler (modulus)
attribute [local instance] Semiring.natCast
noncomputable section
open scoped Classical
variable {B K : Type} [Field K]

/-- A total function on the ambient field. The default is only used off
the domain, where neither the agreement argument nor a valid query reads. -/
def locate (stride n : Nat) (pos : 0 < n) (x : K) : Fin n :=
  if h : ∃ i : Fin n, point stride i.val = x then Classical.choose h else ⟨0,pos⟩

variable [IsCharP K modulus]

theorem locate_point {stride n : Nat} (size : stride*n = 8388608)
    (pos : 0 < n) (i : Fin n) : locate stride n pos (point stride i.val : K) = i := by
  have mem : ∃ j : Fin n, point stride j.val = (point stride i.val : K) := ⟨i,rfl⟩
  rw [locate,dif_pos mem]
  apply Fin.ext
  exact DeepGeometry.index_eq size (Classical.choose mem).isLt i.isLt (Classical.choose_spec mem)

abbrev Table (s : Stage) (K : Type) := Fin s.width → Fin s.arity → K

def group (s : Stage) (i : Fin (s.width*s.arity)) : Fin s.width :=
  ⟨i.val%s.width,Nat.mod_lt _ s.widthPos⟩

def lane (s : Stage) (i : Fin (s.width*s.arity)) : Fin s.arity :=
  ⟨i.val/s.width,(Nat.div_lt_iff_lt_mul s.widthPos).mpr
    (Nat.lt_of_lt_of_eq i.isLt (Nat.mul_comm _ _))⟩

def flat (s : Stage) (g : Fin s.width) (j : Fin s.arity) : Fin (s.width*s.arity) :=
  ⟨g.val + s.width*j.val,by
    have bound := Nat.mul_le_mul_left s.width (show j.val+1 ≤ s.arity from j.isLt)
    rw [Nat.mul_succ] at bound
    omega⟩

theorem flat_split (s : Stage) (i : Fin (s.width*s.arity)) :
    flat s (group s i) (lane s i) = i := Fin.ext (Nat.mod_add_div _ _)

theorem split_flat (s : Stage) (g : Fin s.width) (j : Fin s.arity) :
    group s (flat s g j) = g ∧ lane s (flat s g j) = j := by
  constructor <;> apply Fin.ext
  · simp only [flat,group,Nat.add_mul_mod_self_left,Nat.mod_eq_of_lt g.isLt]
  · simp only [flat,lane,Nat.add_mul_div_left _ _ s.widthPos,Nat.div_eq_of_lt g.isLt,Nat.zero_add]

/-- Read one of the five FRI tables by its original, ungrouped point. -/
def word (s : Stage) (table : Table s K) (x : K) :=
  let i := locate s.stride (s.width*s.arity) (Nat.mul_pos s.widthPos s.arityPos) x
  table (group s i) (lane s i)

theorem entry (s : Stage) (table : Table s K) (i : Fin (s.width*s.arity)) :
    word s table (point s.stride i.val) = table (group s i) (lane s i) := by
  rw [word,locate_point (DeepGeometry.size s) _ i]

theorem coordinate (s : Stage) (table : Table s K) (g : Fin s.width) (j : Fin s.arity) :
    word s table (point s.stride (g.val+s.width*j.val)) = table g j := by
  have read := entry s table (flat s g j)
  rw [(split_flat s g j).1,(split_flat s g j).2] at read
  exact read

/-- In particular the omitted entry reconstructed by walk_chains is
checked against the same table as every transmitted entry. -/
theorem leaf (s : Stage) (table : Table s K) (g : Fin s.width) :
    (nodes s g.val).map (word s table) = List.ofFn (table g) := by
  apply List.ext_getElem (by simp [nodes])
  intro j _ hj
  rw [List.length_ofFn] at hj
  simp only [nodes,List.getElem_map,List.getElem_range,List.getElem_ofFn]
  exact coordinate s table g ⟨j,hj⟩

theorem indexed_fold (s : Stage) (table : Table s K) (β : K) (g : Fin s.width) :
    batch (DeepGeometry.words s (word s table)) β (point (s.stride*s.arity) g.val) =
      (oracle s [] β (fun _ => true)).fold g.val (List.ofFn (table g)) := by
  rw [DeepGeometry.fold _ _ _ g.isLt,leaf]

abbrev Rows (B : Type) := Fin 8388608 → Fin 301 → B

structure Pair (K : Type) where
  low : K
  high : K
  mask : K

abbrev Pairs (K : Type) := Fin 8388608 → Pair K

def initialIndex (x : K) := locate 1 8388608 (by decide) x

def row (table : Rows B) (x : K) : Fin 301 → B := table (initialIndex x)

def commit (table : Pairs K) (answer : List Nat → K → Option (Answer K)) : Commitment K where
  quotient x := ((table (initialIndex x)).low,(table (initialIndex x)).high)
  mask x := (table (initialIndex x)).mask
  answer := answer

def prover (table : Rows B) (reply : List Nat → (Fin 923 → K) → Option (Commitment K)) :
    Prover B K := ⟨row table,reply⟩

variable [Field B] [IsCharP B modulus]

theorem initial_index (m : Map B K) (i : Fin 8388608) :
    initialIndex ((start m).position i.val) = i := by
  rw [position,initialIndex,locate_point (by decide) _ i]

theorem row_at (m : Map B K) (table : Rows B) (i : Fin 8388608) :
    row table ((start m).position i.val) = table i := by
  rw [row,initial_index]

theorem pair_at (m : Map B K) (table : Pairs K) (answer : List Nat → K → Option (Answer K))
    (i : Fin 8388608) :
    let c := commit table answer
    let x := (start m).position i.val
    c.quotient x = ((table i).low,(table i).high) ∧ c.mask x = (table i).mask := by
  simp only [commit,initial_index,and_self]

/-- The value entering the query walk reads the matching row and both
quotient openings at this same index. Neither table needs a polynomial
producer or a consistency condition with the out-of-domain answers. -/
theorem initial_value (m : Map B K) (rows : Rows B) (pairs : Pairs K)
    (reply : List Nat → (Fin 923 → K) → Option (Commitment K))
    (answer : List Nat → K → Option (Answer K)) (z zNext : K) (o : OodAnswers K)
    (r : K) (i : Fin 8388608) :
    let w := join (rowWord m (prover rows reply)) (commit pairs answer)
    let x := (start m).position i.val
    DeepColumns.value w z zNext o r x =
      (pairs i).mask + CompositionView.batched z zNext r x
        (fun j => m.apply (rows i j)) ((pairs i).low,(pairs i).high) o := by
  intro w x
  have read := joined (rowWord m (prover rows reply)) (commit pairs answer) x
  have fields := pair_at m pairs answer i
  rw [DeepColumns.value,read.1,read.2,fields.1,fields.2]
  unfold w
  rw [project_join]
  unfold rowWord
  simp only [prover,x,row_at]

end
end Fastpq.Security.DeepTables
