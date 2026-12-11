import Lean
import Sumeragi.AvailabilityNativeFrontier

/-! Replay the observed occupancy of a real daemon's flat row buffer. The Rust
daemon authenticated and stored the bytes before it logged each admission.
The readiness counter reads only the presence of a slot. -/
namespace Sumeragi.Availability.DaemonReplay
open Lean Elab Term

structure Capture where
  k : Nat
  width : Nat
  stripes : Nat
  held : List Nat
  released : Nat
  accepted : Nat
  deriving FromJson, ToExpr

def states (c : Capture) (indices : List Nat) : List NativeFrontier.State :=
  indices.scanl (fun st i => NativeFrontier.push c.k (c.width - c.k) i [] true false st)
    (NativeFrontier.initial c.stripes c.k (c.width - c.k))

def systematicPrefix (c : Capture) : List Nat :=
  (List.range c.stripes).flatMap fun s =>
    (List.range (if s + 1 == c.stripes then c.k - 1 else c.k)).map (s * c.width + ·)

/-- The daemon admitted exactly the systematic prefix in any arrival order.
The extracted Rust guard was closed after every prior admission. Exactly one
fresh terminal parity coordinate then opened it on the same buffer. -/
def threshold (c : Capture) : Bool :=
  let before := states c c.held
  let atHold := before.getLastD (NativeFrontier.initial c.stripes c.k (c.width - c.k))
  let after := NativeFrontier.push c.k (c.width - c.k) c.released [] true false atHold
  c.k > 0 && c.k < c.width && c.stripes > 0 &&
    c.held.length == (systematicPrefix c).length &&
    (systematicPrefix c).all c.held.contains &&
    c.released == (c.stripes - 1) * c.width + c.k &&
    before.all (fun st => NativeRules.incomplete st.cursor.stripe c.stripes) &&
    atHold.cursor.stripe == c.stripes - 1 && atHold.cursor.rows + 1 == c.k &&
    !NativeRules.incomplete after.cursor.stripe c.stripes &&
    after.rows.countP Option.isSome == c.accepted && c.accepted == c.held.length + 1

elab "daemonCapture%" : term => do
  let some path ← IO.getEnv "SUMERAGI_LEAN_DAEMON_ROWS" | throwError "missing daemon row capture"
  match Json.parse (← IO.FS.readFile path) >>= (fromJson? (α := List Capture)) with
  | .error reason => throwError "invalid daemon acquisition capture: {reason}"
  | .ok captures => return toExpr captures

private def captured : List Capture := daemonCapture%

private theorem checked : captured ≠ [] ∧ captured.all threshold = true := by decide +kernel

-- Exercise a two-stripe out-of-order prefix, including the cursor's suffix scan.
example : threshold ⟨2, 3, 2, [3, 1, 0], 5, 4⟩ = true := by decide +kernel
example : threshold ⟨2, 3, 2, [0, 1, 2], 5, 4⟩ = false := by decide +kernel
example : threshold ⟨2, 3, 2, [0, 0, 3], 5, 4⟩ = false := by decide +kernel
example : threshold ⟨2, 3, 2, [0, 1, 3], 4, 4⟩ = false := by decide +kernel

open Lean Elab Command in
run_cmd do
  for ax in ← liftCoreM (collectAxioms ``checked) do
    unless [``propext, ``Classical.choice, ``Quot.sound].contains ax do
      throwError "unapproved axiom in daemon threshold replay: {ax}"

end Sumeragi.Availability.DaemonReplay
