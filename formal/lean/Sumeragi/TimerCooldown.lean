import Sumeragi.NodeTiming

/-! Progress when deadlines become due during input selection. Count the twelve
slots serviced across a window, independently of which other timers are due. -/
namespace Sumeragi.TimerCooldown

open DriverFeedback DriverFairness DriverTick NodeTiming

/-- `served i k` observes the native service of deadline slot `k` at turn `i`.
A busy turn must service at least one due slot. A serviced slot can reappear
in the due set while other slots are serviced. -/
structure Service (ts : Stream) (served : Nat → Slot → Prop) (through : Nat) : Prop where
  clock : ∀ i, i < through → (ts i).now.val < maxMillis
  tick : ∀ i, i < through → dueSlots (ts i) ≠ [] →
    ∃ k ∈ dueSlots (ts i), served i k
  spacing : ∀ {i j k}, i < j → j < through → served i k → served j k → i + slots.length < j

/-- Each busy turn consumes one distinct member of the finite remaining
slot list. The due set on the next turn can contain previously unseen slots. -/
private theorem capacity (s : Service ts served through) (turns start : Nat) (remaining : List Slot)
    (within : start + turns ≤ through) (short : turns ≤ slots.length + 1)
    (busy : ∀ i, start ≤ i → i < start+turns → ¬free (ts i))
    (cover : ∀ i, start ≤ i → i < start+turns → ∀ k, served i k → k ∈ remaining) :
    turns ≤ remaining.length := by
  induction turns generalizing start remaining with
  | zero => omega
  | succ turns ih =>
    have hs : start < through := by omega
    have due : dueSlots (ts start) ≠ [] := fun eq =>
      busy start (by omega) (by omega) ((free_iff _ (s.clock start hs)).mpr eq)
    obtain ⟨k,_,first⟩ := s.tick start hs due
    have mem := cover start (by omega) (by omega) k first
    have rest := ih (start+1) (remaining.erase k) (by omega) (by omega)
      (fun j lo hi => busy j (by omega) (by omega)) (by
        intro j lo hi next later
        have distinct : next ≠ k := by
          rintro rfl
          have apart := s.spacing (by omega : start < j) (by omega) first later
          omega
        exact (List.mem_erase_of_ne distinct).mpr (cover j (by omega) (by omega) next later))
    rw [List.length_erase_of_mem mem] at rest
    have := List.length_pos_of_mem mem
    omega

/-- Every thirteen consecutive samples contain an input opportunity, including
windows in which a new subsystem's timer becomes due after every tick. -/
theorem Service.frequent (s : Service ts served through) :
    Frequent ts (slots.length+1) through := by
  intro start within
  apply Classical.byContradiction
  intro absent
  have busy (i) (lo : start ≤ i) (hi : i < start + (slots.length+1)) : ¬free (ts i) :=
    fun hit => absent ⟨i,lo,hi,hit⟩
  have cap := capacity s (slots.length+1) start slots within (by omega) busy
    (fun _ _ _ k _ => by cases k <;> decide)
  omega

/-- If the scheduler samples at most `latency` milliseconds apart and a
serviced slot cannot become due again for its rearm interval, derive the
turn-based spacing obligation. Rearming from other protocol activity must
respect the same interval for that slot. -/
theorem ofRearm (ts : Stream) (served : Nat → Slot → Prop) (through latency : Nat)
    (period : Slot → Nat)
    (clock : ∀ i, i < through → (ts i).now.val < maxMillis)
    (step : ∀ i, i+1 < through → (ts (i+1)).now.val ≤ (ts i).now.val + latency)
    (tick : ∀ i, i < through → dueSlots (ts i) ≠ [] → ∃ k ∈ dueSlots (ts i), served i k)
    (due : ∀ i, i < through → ∀ k, served i k → k ∈ dueSlots (ts i))
    (long : ∀ k, slots.length * latency < period k)
    (rearm : ∀ {i j k}, i < j → j < through → served i k → k ∈ dueSlots (ts j) →
      (ts i).now.val + period k ≤ (ts j).now.val) :
    Service ts served through := by
  refine ⟨clock,tick,?_⟩
  intro i j k before bounded first second
  have elapsed (count : Nat) (bound : i+count < through) :
      (ts (i+count)).now.val ≤ (ts i).now.val + count * latency := by
    induction count with
    | zero => simp
    | succ count ih =>
      have next := step (i+count) (by omega)
      have prev := ih (by omega)
      rw [Nat.succ_mul]
      rw [Nat.add_assoc] at next
      omega
  have gap := rearm before bounded first (due j bounded k second)
  have endAt : i + (j-i) = j := by omega
  have latest := elapsed (j-i) (by omega)
  rw [endAt] at latest
  apply Classical.byContradiction
  intro close
  have maxGap := Nat.mul_le_mul_right latency (show j-i ≤ slots.length by omega)
  have minGap := long k
  omega

/-- The status timer becomes due on the second turn after a view timer was
serviced. One more turn lets the local queue run. -/
private def alternating : Stream
  | 0 => { now := 0, deadlines := fun k =>
      if k == .view then some 0 else if k == .status then some 1 else none }
  | 1 => { now := 1, deadlines := fun k => if k == .status then some 1 else none }
  | _ => { now := 2 }

private def observed (i : Nat) (k : Slot) : Prop :=
  (i = 0 ∧ k = .view) ∨ (i = 1 ∧ k = .status)

example : dueSlots (alternating 0) = [.view] ∧ dueSlots (alternating 1) = [.status] ∧
    free (alternating 2) := by unfold free; decide

example : Service alternating observed 13 := by
  constructor
  · intro i _
    cases i with
    | zero => decide
    | succ j =>
      cases j with
      | zero => decide
      | succ _ => exact (by decide : 2 < maxMillis)
  · intro i _ busy
    cases i with
    | zero => exact ⟨.view,by decide,Or.inl ⟨rfl,rfl⟩⟩
    | succ j =>
      cases j with
      | zero => exact ⟨.status,by decide,Or.inr ⟨rfl,rfl⟩⟩
      | succ j => exact False.elim (busy (by rfl))
  · intro i j k before _ a b
    rcases a with ⟨rfl,rfl⟩ | ⟨rfl,rfl⟩ <;> rcases b with ⟨rfl,h⟩ | ⟨rfl,h⟩ <;>
      first | contradiction | omega

/-- The second due set contains a new timer, so this execution lies outside
the decreasing-due-set hypothesis. -/
example : ¬ NodeTiming.Serviced alternating 13 := by
  intro shrinks
  have old := (shrinks.tick 0 (by decide) (by decide)).1 .status (by decide)
  exact (by decide : Slot.status ∉ dueSlots (alternating 0)) old

/-- Charging the same timer at turns zero and twelve would occupy both
ends of a single thirteen-sample window. -/
example {ts : Stream} {served : Nat → Slot → Prop}
    (first : served 0 .view) (last : served 12 .view) : ¬Service ts served 13 := by
  intro s
  have gap := s.spacing (by decide : 0 < 12) (by decide) first last
  exact (by decide : ¬ 0 + slots.length < 12) gap

end Sumeragi.TimerCooldown
