import Sumeragi.AvailabilityExample
import Sumeragi.AvailabilityFrontier
import Sumeragi.AvailabilityLiveness

/-! Concrete acquisition traces for the §12.8 proofs. -/
namespace Sumeragi.AvailabilityExample
open Availability Progress

/-- The systematic row is lost. A parity row is refused, redelivered and duplicated.
The first reconstruction and sharing attempts also encounter resource pressure. -/
def retrySchedule : Nat → Turn
  | 0 => .row parity false
  | 1 => .row parity true
  | 2 => .row parity true
  | 3 => .reconstruct false
  | 4 => .reconstruct true
  | 5 => .share false
  | n + 6 => if n % 2 = 0 then .share true else .reconstruct true

theorem eventualRetryDelivery : ∃ t, ∀ u, t ≤ u →
    (run p src frame header g retrySchedule u).phase = .delivered body ∧
    Delivered p src frame header g (run p src frame header g retrySchedule u).slots body := by
  apply eventuallyDelivered verified
    (show Original p frame header g originalRows body from
      ⟨matchesRow, systematic, padding, rfl, rfl⟩)
    (fun s _ i _ bs eq => rowBinding s i bs eq) recovers
  · intro s hs
    have zero : s = 0 := by change s < 1 at hs; omega
    subst s
    refine ⟨[1], by decide, by decide, ?_⟩
    intro i mem
    obtain rfl := List.mem_singleton.mp mem
    exact ⟨by decide, 1, parity, rfl, validParity, rfl, rfl⟩
  · constructor
    · intro t
      exact ⟨(2*t+1)+6, by omega, by simp [retrySchedule, Nat.add_mod]⟩
    · intro t
      exact ⟨(2*t)+6, by omega, by simp [retrySchedule]⟩

/-- Two prepared receivers follow the same header and table. Permanent row withholding
at one receiver defeats unconditional totality even if its worker is always polled. -/
theorem selectiveDelivery :
    (∃ t, (run p src frame header g retrySchedule t).phase = .delivered body) ∧
    WorkerService pollsOnly ∧
    ∀ t, (run p src frame header g pollsOnly t).phase = .collecting := by
  obtain ⟨t, after⟩ := eventualRetryDelivery
  exact ⟨⟨t, (after t (Nat.le_refl t)).1⟩, pollsOnlyFair,
    fun u => congrArg State.phase (withheldForever verified u)⟩

/-- Two stripes, two of three rows required per stripe. Four distinct arrived rows
can leave one stripe short. Completing it skips the already full second stripe. -/
theorem outOfOrderFrontier :
    let chunk := fun (s i : Nat) => { parity with stripe := s, index := i }
    let buffered := [chunk 1 2, chunk 1 1, chunk 1 0, chunk 0 1]
    (Frontier.replay 3 2 2 buffered).2 = ⟨0, 1⟩ ∧
    (Frontier.replay 3 2 2 (chunk 0 2 :: buffered)).2.stripe = 2 := by decide

end Sumeragi.AvailabilityExample
