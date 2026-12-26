import Sumeragi.ArithmeticPrograms
import Sumeragi.Pacemaker

/-! Correspondence between the compiled scalar projection of `Pacemaker::level`
and the level used by the conditional liveness proof. The receiver's adapted
start and cap are independent u32 inputs. Each view is an arbitrary u64. -/

namespace Sumeragi.PacemakerRefinement

open ArithmeticIR

/-- Evaluation of rustc's scalar lowering agrees with the unbounded level formula.
Both range annotations and the no-wrap narrowing are satisfied on every word input. -/
theorem level_exact {start cap view : Nat}
    (hs : start < 2^32) (hc : cap < 2^32) (hv : view < 2^64) :
    ArithmeticPrograms.pm_level.eval [start, cap, view] = some (min cap (start + view)) := by
  have collapse : min cap (min (2^64-1) (start+view)) = min cap (start+view) := by omega
  have fits : min cap (start+view) < 2^32 := Nat.lt_of_le_of_lt (Nat.min_le_left ..) hc
  simp [ArithmeticPrograms.pm_level, Expr.eval, hs, hc, hv, collapse, fits, Nat.not_le_of_gt fits,
    Nat.mod_eq_of_lt fits]

/-- Precisely the views that reach the effective cap, including a start already
at or above the cap after a configuration change. -/
theorem level_at_cap_iff {start cap view : Nat}
    (hs : start < 2^32) (hc : cap < 2^32) (hv : view < 2^64) :
    ArithmeticPrograms.pm_level.eval [start, cap, view] = some cap ↔ cap - start ≤ view := by
  rw [level_exact hs hc hv]
  simp only [Option.some.injEq]
  omega

/-- For a cap initialized from the timeout table, using the level selected in the
compiled method gives Liveness.Clock.timeout at every representable view. -/
theorem timeout_at_level (table : Nat → Pacemaker.Timer) (starts : Nat → Nat) (peer view : Nat)
    (hs : starts peer < 2^32) (hv : view < 2^64) :
    ((ArithmeticPrograms.pm_level.eval [starts peer, (table peer).levelCap, view]).map
      (table peer).timeoutAt) = some ((Pacemaker.clock table starts).timeout peer view) := by
  have fits : (table peer).levelCap < 2^32 := by have := Pacemaker.levelCapBound (table peer); omega
  rw [level_exact hs fits hv]
  rfl

/-- All timers selected by the compiled level rule use their local cap by the
mature views in the bounded-finality proof, even when start + view overflows u64. -/
theorem mature_timeout (table : Nat → Pacemaker.Timer) (starts : Nat → Nat) (peer view : Nat)
    (hs : starts peer < 2^32) (hv : view < 2^64) (mature : (table peer).levelCap ≤ view) :
    ((ArithmeticPrograms.pm_level.eval [starts peer, (table peer).levelCap, view]).map
      (table peer).timeoutAt) = some (table peer).cap := by
  rw [timeout_at_level table starts peer view hs hv, Pacemaker.timedWindow table starts peer view mature]

end Sumeragi.PacemakerRefinement
