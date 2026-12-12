import Sumeragi.Rotation
import Lean.Data.Json

/-! Generate Rust replay cases from the committee and rotation used by the Sumeragi proofs.
Use `lake env lean --run tools/SumeragiConformance.lean --check` in `formal/lean`.
Run with `--write` to regenerate the fixture after reviewing a model change. -/

open Lean Sumeragi

namespace Sumeragi.Conformance

private def committee (n : Nat) (positive : 0 < n) : Committee where
  members := List.range n
  unique := List.nodup_range
  nonempty := by simpa using positive
  faulty := fun _ => false
  faultBound := by simp

/-- Precisely the bitmap acceptance condition in `Quorum.exactSize`. -/
private def accepts (c : Committee) (bits : Nat → Bool) : Bool :=
  decide (c.members.countP bits = c.q)

private theorem accepts_iff_quorum (c : Committee) (bits : Nat → Bool) :
    accepts c bits = true ↔ ∃ q : Quorum c, q.bitmap = bits := by
  constructor
  · exact fun h => ⟨⟨bits, of_decide_eq_true h⟩, rfl⟩
  · rintro ⟨⟨bitmap, exactCount⟩, rfl⟩
    exact decide_eq_true exactCount

private def signerSet (c : Committee) (members : List Nat) : Json :=
  Json.mkObj [("members", toJson members), ("accepts", toJson (accepts c members.contains))]

private def cyclic (xs : List Nat) (offset : Nat) : List Nat :=
  xs.drop (offset % xs.length) ++ xs.take (offset % xs.length)

private def maxU64 : Nat := 2^64 - 1

private def vector (n height : Nat) (demote : Bool) : Except String Json := do
  if positive : 0 < n then
    let c := committee n positive
    -- Interleave canonical indices, so topology slots and certificate signer indices differ.
    let permutation := c.members.filter (fun p => p % 2 == 1) ++
      (c.members.filter (fun p => p % 2 == 0)).reverse
    let atHeight := cyclic permutation height
    let demoted := if demote then atHeight.take c.f else []
    let active := permutation.filter (fun p => !demoted.contains p)
    let some first := atHeight.find? (fun p => !demoted.contains p)
      | throw "no eligible leader"
    if unique : active.Nodup then
      if subset : active ⊆ c.members then
        if retained : c.q ≤ active.length then
          let rotation : Rotation c := ⟨active, unique, subset, retained, active.idxOf first⟩
          -- Two complete wraps and unsigned machine-counter boundary views.
          let views := List.range (2 * active.length + 1) ++ [maxU64-1, maxU64]
          -- The alternate exact quorum uses a different subset whenever f > 0.
          let sets := [permutation.take (c.q-1), permutation.take c.q,
                      (cyclic permutation 1).take c.q, permutation.take (c.q+1)]
          return Json.mkObj [
            ("height", toJson height), ("permutation", toJson permutation), ("demoted", toJson demoted),
            ("f", toJson c.f), ("q", toJson c.q), ("views", toJson views),
            ("leaders", toJson (views.map rotation.leader)),
            ("signers", toJson ((sets.eraseDups).map (signerSet c)))]
    throw "invalid rotation input"
  else
    throw "empty committee"

def fixture : Except String String := do
  let mut rows := #[]
  -- All ten production sizes, plus generic core sizes where q differs from 2f+1.
  for n in [1, 2, 3, 4, 5, 6, 7, 10, 13, 16, 19, 20, 22, 25, 28, 31] do
    rows := rows.push (← vector n (n-1) false).compress
    rows := rows.push (← vector n maxU64 true).compress
  return "{\"schema\":\"sumeragi.lean.conformance.v1\",\"cases\":[\n" ++
    String.intercalate ",\n" rows.toList ++ "\n]}\n"

end Sumeragi.Conformance

def main (args : List String) : IO Unit := do
  let path := "sumeragi_vectors.json"
  let fixture ← IO.ofExcept Sumeragi.Conformance.fixture
  match args with
  | ["--write"] => IO.FS.writeFile path fixture
  | ["--check"] =>
    unless (← IO.FS.readFile path) == fixture do
      throw (IO.userError s!"stale {path}; review the changes and regenerate with --write")
    IO.println s!"{path} matches the Sumeragi Lean models."
  | _ => throw (IO.userError "expected --check or --write")
