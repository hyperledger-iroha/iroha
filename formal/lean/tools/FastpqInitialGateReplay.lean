import FastpqInitialGate

/-! Print every normal and unwind edge of the Initial authority gate.
The controls distinguish early unwind, denial, permission error and a
returned call to the handler for the original authority. -/
open Fastpq.Security.InitialGate

example : finish (· == 295) (direct ⟨7⟩ ⟨8⟩ (.ok true)) = .unwind 355 := by rfl
example : finish (· == 303) (direct ⟨7⟩ ⟨8⟩ (.ok true)) = .unwind 329 := by rfl
example : finish (· == 308) (direct ⟨7⟩ ⟨8⟩ (.ok false)) = .unwind 329 := by rfl
example : finish (fun _ => false) (direct ⟨7⟩ ⟨8⟩ (.ok false)) = .denied := by rfl
example : finish (fun _ => false) (direct ⟨7⟩ ⟨8⟩ (.error .notFound)) =
    .residual .notFound := by rfl
example : finish (fun _ => false) (direct ⟨7⟩ ⟨8⟩ (.ok true)) = .handoff ⟨7⟩ := by rfl

#eval IO.println (String.intercalate "\n" ((List.range 18).map fun offset =>
    let pc := offset + 295
    let (normal, unwind) := successors pc
    let edges := String.intercalate "," (normal.map toString)
    toString pc ++ " " ++ edges ++ " " ++ (unwind.map toString).getD "-"))
