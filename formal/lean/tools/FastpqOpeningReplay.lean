import FastpqHeapBuild

/-! Differential test driver for the 19 vectors retained by OpeningPlans.
Starting with just the positions, derive the next groups in order. Zero
field values stand in for data that the opening planner never reads. -/
-- Rust: crates/fastpq_prover/src/backend/deep_proof.rs::fn new(queries: &[usize])
namespace Fastpq.Security.OpeningReplay
open ProofArrays
open FieldRealization (Base Extension)

def zero : Base := ⟨0,by decide⟩
def cell : Extension := ⟨⟨zero,zero⟩,⟨zero,zero⟩⟩

def make (xs : List Nat) : DeepProof :=
  let count := (layout 23 0 xs).length
  let seed : DeepProof :=
    ⟨0,0,List.replicate 6 0,⟨fun _ => cell,fun _ => cell,cell,cell⟩,
     xs.map (fun i => ⟨i,fun _ => zero⟩), xs.map (fun i => ⟨i,cell,cell,cell⟩),
     List.replicate count 0,List.replicate count 0,[],fun _ => cell⟩
  (List.range 5).foldl (fun d i =>
    let js := expected d i
    let n := (layout (shape i).1.log2 0 js).length
    let groups := js.map fun j => FriGroup.mk j (List.replicate ((shape i).2-1) cell)
    {d with rounds := d.rounds ++ [⟨groups,List.replicate n 0⟩]}) seed

def line (s : String) : Option String := do
  let xs ← (s.splitOn ",").mapM String.toNat?
  let d := make xs
  guard (preflight d)
  let qs := (HeapPlan.requests id (HeapBuild.items id d)).drop 20
  return String.intercalate "," (qs.map fun q => s!"{q.header.length}:{q.header.capacity}")

end Fastpq.Security.OpeningReplay

def main : IO Unit := do
  let input ← IO.getStdin
  repeat
    let s ← input.getLine
    if s.isEmpty then break
    IO.println ((Fastpq.Security.OpeningReplay.line (s.dropEndWhile (· == '\n')).toString).getD "reject")
