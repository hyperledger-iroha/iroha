import FastpqDispatchScope

/-! Ordered normal and unwind targets for every lifecycle MIR block.
A bare bb14 on resume_unwind is an unwind target. -/
open Fastpq.Security.DispatchScope

#eval IO.println (String.intercalate "\n" ((List.range 31).map fun bb =>
  let (normal, unwind) := successors bb
  let dest := if normal.isEmpty then "-" else String.intercalate "," (normal.map toString)
  s!"{bb} {dest} {(unwind.map toString).getD "-"}"))

-- The callback took the journal and left an intact transfer seal.
-- These match the two State transaction tests in trigger_lifecycle_tests.rs.
-- Rust's ordinary Err is the inner result and returns through the Ok arm.
section
variable {σ E R P : Type} {s : State σ} {o old : Origin}
  {run : Callback σ (Except E R) P} {rest : σ}

example (saved : s.origin = some old) (err : E)
    (taken : run (s.setOrigin o) = (⟨none,some false,true,rest⟩,.ok (.error err))) :
    (mir s o run).map (fun r => (r.result,r.state.origin,r.state.failure,r.state.allowsApply)) =
      some (.ok (.error err),none,none,true) := by
  rw [returned saved taken]
  rfl

example (saved : s.origin = some old) (payload : P)
    (taken : run (s.setOrigin o) = (⟨none,some false,true,rest⟩,.error payload)) :
    (mir s o run).map (fun r => (r.result,r.state.origin,r.state.failure,r.state.allowsApply)) =
      some (.error payload,none,some (.refused "lifecycle mutation after output transfer"),false) := by
  rw [panicked saved taken]
  rfl
end
