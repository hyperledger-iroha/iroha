import Fastpq.Security.OracleStep

/-! Uniform access to commitment leaves in a recovered transcript.
The reader checks the context and node at each turn. It follows digest
references only, so selecting an earlier challenge cutoff does not change
a read. The depth budget covers all allowed routes even at the oldest root.
This invariance includes absent leaves and malformed views. -/

-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn hash_parent(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn chain(
-- Rust: crates/fastpq_prover/src/backend/deep_binding.rs::fn commit_digest(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn authenticate(
-- Rust: crates/fastpq_prover/src/backend/deep_engine.rs::fn walk_chains(

namespace Fastpq.Security.LeafReader
open OracleStep
open Oracle (Table View output recover earlier refs)

structure Key where
  pos : Nat
  path : Route
  height : path.length ≤ 23

abbrev Message := Key → Option Nat

def read (ctx : Nat) (v : View) : Message := fun k => readLeaf ctx k.pos k.path v

def fixed (ctx : Nat) (d : Table) (l : Link) : Message :=
  read ctx (recover d 10 44 (.digest,l.root))

/-- One digest lookup. Only a parent can continue a nonempty path.
No uniqueness assumption is needed to compare two reads of the same table. -/
theorem independent (ctx pos : Nat) (d : Table) (path : Route) (root i j : Nat)
    {n m : Nat} (left : path.length < n) (right : path.length < m) :
    readLeaf ctx pos path (recover d i n (.digest,root)) =
      readLeaf ctx pos path (recover d j m (.digest,root)) := by
  induction path generalizing root n m with
  | nil =>
    cases n with
    | zero => contradiction
    | succ n =>
      cases m with
      | zero => contradiction
      | succ m =>
        simp only [recover,earlier,↓reduceIte]
        cases d.find? (fun c => decide (output c = (.digest,root))) with
        | none => rfl
        | some cell =>
          obtain ⟨a,y⟩ := cell
          cases a <;> rfl
  | cons edge path ih =>
    obtain ⟨q,b⟩ := edge
    cases n with
    | zero => contradiction
    | succ n =>
      cases m with
      | zero => contradiction
      | succ m =>
        simp only [List.length_cons,Nat.succ_lt_succ_iff] at left right
        simp only [recover,earlier,↓reduceIte]
        cases d.find? (fun c => decide (output c = (.digest,root))) with
        | none => rfl
        | some cell =>
          obtain ⟨a,y⟩ := cell
          cases a with
          | parent c p l r =>
            cases b <;> simp only [refs,List.map_cons,List.map_nil,readLeaf,
              Bool.false_eq_true,↓reduceIte,ih _ left right]
          | _ => rfl

private theorem stable_aux (ctx : Nat) (d : Table) (ls : List Link) (round fuel : Nat)
    (room : 2*ls.length + 23 ≤ fuel) :
    (roots d round ls fuel).map (fun z => (z.1, read ctx z.2)) =
      ls.map (fun l => (l, fixed ctx d l)) := by
  induction ls generalizing fuel with
  | nil => rfl
  | cons l ls ih =>
    rw [List.length_cons] at room
    have same : read ctx (recover d round (fuel-1) (.digest,l.root)) = fixed ctx d l := by
      funext k
      have height := k.height
      exact independent ctx k.pos d k.path l.root round 10 (n := fuel-1) (m := 44)
        (by omega) (by omega)
    rw [roots,List.map_cons,List.map_cons,ih (fuel-2) (by omega)]
    exact congrArg (fun x => (l,x) :: ls.map (fun h => (h,fixed ctx d h))) same

/-- All nine commitment readers are unchanged when viewed from any
permitted transcript prefix. The older roots spend more fuel on links. -/
theorem stable (ctx : Nat) (d : Table) (ls : List Link) (size : ls.length ≤ 9) :
    (roots d (ls.length+1) ls 44).map (fun z => (z.1, read ctx z.2)) =
      ls.map (fun l => (l, fixed ctx d l)) :=
  stable_aux ctx d ls (ls.length+1) 44 (by omega)

/-- A recorded authentication path pins the exact leaf, including zero.
Only this recovery result needs uniqueness of the tagged outputs. -/
theorem authenticated {ctx : Nat} {d : Table} {l : Link} {k : Key} {data : Nat}
    (unique : (d.map output).Nodup) (checked : Authenticated d ctx k.pos data l.root k.path) :
    fixed ctx d l k = some data := by
  have height := k.height
  exact OracleStep.descend unique checked 10 (fuel := 44) (by omega)

end Fastpq.Security.LeafReader
