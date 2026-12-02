import Sumeragi.Trace

/-! Executable controls for finite trace conformance. These exercise the oracle
independently of Rust. The integration run supplies its own observed events. -/
namespace Sumeragi.Trace.Controls

private def x : Value := ⟨5, 7⟩
private def otherResult : Value := ⟨5, 8⟩
private def row (t p v : Nat) (a : Action) : Row := ⟨t, p, 1, v, a⟩
private def group (n t v : Nat) (a : Action) := (List.range n).map (fun p => row t p v a)
private def reports : List (Nat × Option Nat) := [(0,none), (1,none), (2,none)]
private def fenced := group 4 1 0 (.timeout none)
private def reset := [row 2 0 0 (.restart none)]
private def justified := group 4 3 0 (.tc none reports)
private def prepared := group 3 4 1 (.prepare x)
private def locked := group 3 5 1 (.learn x 7)
private def voted := group 3 6 1 (.commit x)
private def finished := group 4 7 1 (.install x 7)
private def pool := fenced ++ reset ++ justified ++ prepared
private def certified := pool ++ locked ++ voted
private def full := certified ++ finished

example : check full = .ok () := by rfl

/-- A post-restart Prepare in the fenced view fails the shared signing predicate. -/
example : check (fenced ++ reset ++ [row 2 0 0 (.prepare x)] ++ justified ++
    prepared ++ locked ++ voted ++ finished) = .error .signing := by rfl

/-- Commit shares without the signer's learned lock cannot authorize installation. -/
example : check (pool ++ voted ++ finished) = .error .signing := by rfl

/-- Both the result and block hash are bound to the original shares. -/
example : check (certified ++ [row 7 0 1 (.install otherResult 7)]) = .error .missingShare := by rfl
example : check (pool ++ [row 5 0 1 (.learn ⟨6, 7⟩ 7)]) = .error .missingShare := by rfl

/-- A short quorum, a signer superset or a substituted third key fails. -/
example : check (pool ++ [row 5 0 1 (.learn x 3)]) = .error .signers := by rfl
example : check (certified ++ [row 7 0 1 (.install x 15)]) = .error .signers := by rfl
example : check (certified ++ [row 7 0 1 (.install x 11)]) = .error .missingShare := by rfl

/-- A TC needs independent signers whose carried-view reports match their messages. -/
example : check (fenced ++ reset ++ [row 3 0 0 (.tc none [(0,none),(0,none),(2,none)])]) =
    .error .signers := by rfl
example : check (fenced ++ reset ++ [row 3 0 0 (.tc none [(0,none),(1,some 0),(2,none)])]) =
    .error .tcReport := by rfl
example : check (fenced ++ reset ++ prepared) = .error .justification := by rfl
example : check (fenced ++ [row 2 0 0 (.restart (some 0))]) = .error .restore := by rfl

/-- Mixing heights, installing after the bound, or omitting one live peer fails. -/
example : check (certified ++ [⟨7, 0, 2, 1, .install x 7⟩]) = .error .context := by rfl
example : check (certified ++ group 4 (deadline+1) 1 (.install x 7)) = .error .clock := by rfl
example : check (certified ++ group 3 7 1 (.install x 7)) = .error .incomplete := by rfl
example : check [] = .error .incomplete := by rfl

/-- Check parser failures for actual input strings using Lean's string runtime. -/
private def parserRejects (input : String) (expected : Failure) : Bool :=
  match parse input with
  | .error err => err == expected
  | .ok _ => false

#guard parserRejects "committee 1 1\ndeadline 60000" .header
#guard parserRejects "committee 4 1\ndeadline 60001" .deadline
#guard parserRejects "committee 4 1\n3 prepare 0 1 1 01 02\ndeadline 60000" .digest

end Sumeragi.Trace.Controls
