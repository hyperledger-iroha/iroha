import Sumeragi.ProfileSites
import Sumeragi.CompiledEnter

/-! The `enter_height` profile verdicts restated over `CompiledEnter`'s own
definitions: its `Capacity` premise holds for vector-sized committees, and the
release path extends the dev observation `CompiledEnter.outcome`, agreeing with
`HeightResume.enter` exactly where the dev build stops at the debug assertion. -/
namespace Sumeragi.ProfileSites

open AppliedNotice

/-- `CompiledEnter.Capacity` from Rust's allocation limit. -/
theorem capacity_of_vec (c : Config) {size : Nat}
    (vec : VecFits c.committee.length size) (wide : 4 ≤ size) : CompiledEnter.Capacity c :=
  enter_capacity_of_vec c vec wide

/-- `CompiledEnter.Capacity` from `MAX_COMMITTEE_SIZE`. -/
theorem capacity_of_max (c : Config) (max : c.committee.length ≤ 1024) : CompiledEnter.Capacity c :=
  enter_capacity_of_max c max

/-- Every normal dev observation is also the release observation. -/
theorem release_extends_dev (a g t : UInt64) (slot : Option Slot) (x : HeightResume.Action)
    (dev : CompiledEnter.outcome a g t slot = some x) : outcome a g t slot = some x := by
  have hrel := release_gate a g t slot
  unfold CompiledEnter.outcome at dev
  unfold outcome
  rw [hrel]
  rcases slot with _ | (c | _)
  · cases hg : CompiledEnter.gate a g t none <;> simp_all [relabel]
  · cases hg : CompiledEnter.gate a g t (some (.ready c)) <;>
      simp_all [relabel, CompiledEnter.initial_eq, initial_eq, CompiledEnter.Capacity]
  · cases hg : CompiledEnter.gate a g t (some (.pending _ _)) <;> simp_all [relabel]

/-- Where the dev build stops at the debug assertion, the release build returns
`HeightResume.enter`'s action. -/
theorem release_on_debug_panic (a g t : UInt64) (c : Config)
    (panic : CompiledEnter.gate a g t (some (.ready c)) = .panic) (fits : CompiledEnter.Capacity c) :
    CompiledEnter.outcome a g t (some (.ready c)) = none ∧
      outcome a g t (some (.ready c)) = some (HeightResume.enter a g t (some (.ready c))) := by
  refine ⟨by simp [CompiledEnter.outcome, panic], outcome_eq a g t _ fun c' e => ?_⟩
  cases e
  exact fits

end Sumeragi.ProfileSites
