import Kotodama.PaymentWindow

/-!
Boundary arithmetic for the finite payment model. These are synthetic ledger
and metering witnesses. They provide no source refinement or certificate.
-/
namespace Kotodama.PaymentWindow.Cases

open Kotodama.DirectBudget Kotodama.TraceBudget

def rate : Tariff := ⟨1, 0, 0, 1⟩
def retry : Attempt := ⟨rate, 8, 7, ⟨6, .trap⟩, .skipped, false, true, .funded⟩
def paid : Attempt := ⟨rate, 17, 0, ⟨0, .success⟩, .accepted, false, true, .funded⟩
def first : Slot := ⟨20, 8, 28, [.debit 2 true], 7, []⟩
def second : Slot := ⟨20, 17, 21,
  [.debit 4 false,
   .scall fun _ => ⟨false, .active, false, some (.ok 8), some (.ok 3), false⟩,
   .debit 5 false], 0, []⟩

theorem metered : Measured retry first ∧ Measured paid second ∧
    ¬ Measured retry {first with limit := 27} ∧
    ¬ Measured paid {second with limit := 20} := by
  refine ⟨⟨rfl, by decide, .inl ⟨rfl, by simp [Attempt.aligned, retry]⟩, rfl, by decide, by decide⟩,
    ⟨rfl, by decide, .inl ⟨rfl, by simp [Attempt.aligned, paid]⟩, rfl, by decide, by decide⟩, ?_, ?_⟩
  · intro low
    exact (by decide : ¬ amount rate (20 + 7) ≤ 27) low.covered
  · intro low
    exact (by decide : ¬ amount rate (20 + 0) ≤ 20) low.covered

/-- Five units from the refund fund the final debit. One less unit
before SCALL makes the reservation fail before the callback runs. -/
theorem reservation :
    paid.committed = true ∧ trace 16 second.events 16 = some ⟨7, .trap⟩ ∧
    ¬ Path second.events 16 := by
  have good : Path second.events 17 :=
    ⟨by decide, rfl, by decide, 8, 3, by decide, by decide, rfl, by decide, rfl, trivial⟩
  have short : trace 16 second.events 16 = some ⟨7, .trap⟩ := rfl
  refine ⟨published metered.2.1 (by decide) good (by decide) rfl rfl, short, ?_⟩
  intro path
  obtain ⟨_, success⟩ := run_path _ 16 16 (by decide) (by decide) path
  rw [short] at success
  cases success

/-- Kept, funded and with room for output, this attempt has no application
rejection because a VM trap prevented application. The successful dispatch path
is a separate requirement for publication. -/
theorem skipped_trap :
    Measured retry first ∧ budget first ≤ NativeGas.ceiling ∧
    retry.application ≠ .rejected ∧ retry.abandoned = false ∧ retry.fits = true ∧
    ¬ Path first.events (budget first) ∧ retry.vm.outcome = .trap ∧
    retry.committed = false ∧ retry.fee = 10 := by
  refine ⟨metered.1, by decide, by decide, rfl, rfl, ?_, by decide⟩
  simp [first, Path]

theorem classifications :
    retry.committed = false ∧ retry.fee = 10 ∧ rejectedBurn retry = 10 ∧
    rejectedBurn {retry with tail := .uncharged} = 0 ∧
    rejectedBurn {retry with tail := .deferred} = 0 ∧
    rejectedBurn {retry with abandoned := true} = 0 ∧
    rejectedBurn {paid with fits := false} = 0 ∧
    paid.fee = 18 ∧ rejectedBurn paid = 0 := by decide +kernel

def attempts (i : Nat) : Attempt :=
  if i = 0 then retry else if i = 1 then paid else {paid with abandoned := true}

def sourcePays : History :=
  ⟨attempts, fun i => if i = 0 then 38 else if i = 1 then 28 else 3,
    fun i => if i < 2 then 0 else 7,
    fun i => if i = 0 then 38 else if i = 1 then 28 else 10⟩

def receiverPays : History :=
  ⟨attempts, fun i => if i < 2 then 7 else 0,
    fun i => if i = 0 then 31 else if i = 1 then 21 else 10,
    fun i => if i = 0 then 38 else if i = 1 then 28 else 10⟩

/-- Opening fee funding of 31 covers the measured retry burn of 10 and
the next signed limit of 21. The two-limit envelope is 49. -/
theorem exact_boundary :
    envelope (fun i => if i = 0 then first.limit else second.limit) 2 = 49 ∧
    prior sourcePays 1 + second.limit = 31 ∧
    Funds sourcePays .source 7 0 31 ∧ Funds sourcePays .source 7 1 21 ∧
    ¬ Funds sourcePays .source 7 0 32 ∧ ¬ Funds sourcePays .source 7 1 22 ∧
    ¬ Funds sourcePays .source 7 0 49 ∧
    Funds receiverPays .destination 7 0 31 ∧ Funds receiverPays .destination 7 1 21 ∧
    ¬ Funds receiverPays .destination 7 0 32 ∧ ¬ Funds receiverPays .destination 7 1 22 ∧
    ¬ Funds receiverPays .source 7 0 31 ∧ ¬ Funds sourcePays .separate 7 0 0 := by
  unfold Funds
  decide +kernel

/-- Gross payment of seven. A receiver paying 28 in fees still has a
lower ending balance. Swapping the payer makes both reconciliations fail. -/
theorem settlement :
    burns sourcePays 2 = 28 ∧ burns receiverPays 2 = 28 ∧
    Settled sourcePays .source 7 2 ∧ Settled receiverPays .destination 7 2 ∧
    ¬ Settled sourcePays .destination 7 2 ∧ ¬ Settled receiverPays .source 7 2 ∧
    receiverPays.destination 2 < receiverPays.destination 0 := by
  unfold Settled
  decide +kernel

/-- The first observed attempt is included and charged but fails. Only
the second has the nonmonetary resources to serve a pending driver. -/
def scenario : Liveness.Trace where
  rank i := if i < 2 then 1 else 0
  outcome i := if i = 0 then .chargedFailure else if i = 1 then .driverCommit else .idle
  ready _ := True
  submitted i := i < 2
  included i := i < 2
  resources i := i = 1

def schedule (i : Nat) := if i = 0 then first else second

theorem linked_both : Linked scenario sourcePays .source 7 ∧
    Linked scenario receiverPays .destination 7 := by
  constructor <;> constructor
  all_goals
    first
    | decide +kernel
    | intro i
      cases i with
      | zero => decide +kernel
      | succ i =>
        cases i with
        | zero => decide +kernel
        | succ n =>
          simp [scenario, sourcePays, receiverPays, attempts, Attempt.committed,
            Attempt.fee, Attempt.row, project, paid] <;> omega

theorem cover_both : Covered scenario sourcePays .source 7 schedule 2 ∧
    Covered scenario receiverPays .destination 7 schedule 2 := by
  constructor <;> intro i before _
  all_goals
    have : i = 0 ∨ i = 1 := by omega
    rcases this with rfl | rfl <;> unfold Funds <;> decide +kernel

theorem measured_both :
    (∀ i < 2, Measured (sourcePays.attempt i) (schedule i)) ∧
    (∀ i < 2, Measured (receiverPays.attempt i) (schedule i)) := by
  constructor <;> intro i before
  all_goals
    have : i = 0 ∨ i = 1 := by omega
    rcases this with rfl | rfl
    · exact metered.1
    · exact metered.2.1

variable {certified : Nat → Slot → Prop}

/-- The certificate remains an external premise. -/
theorem opportunity {h : History} {payer : Payer} {slots : Nat → Slot}
    (identical : h.attempt 1 = paid) (same : slots 1 = second) (cert : certified 1 second) :
    Service scenario h payer 7 slots 2 certified (fun i => i = 1) := by
  refine ⟨fun _ _ => ⟨1, by decide, (by decide : 1 < 2), by rw [same]; exact cert, rfl⟩,
    fun _ before _ _ => before, fun _ _ _ only _ => only, ?_⟩
  intro i _ _ live _
  change i = 1 at live
  subst i
  rw [identical, same]
  have good : Path second.events 17 :=
    ⟨by decide, rfl, by decide, 8, 3, by decide, by decide, rfl, by decide, rfl, trivial⟩
  exact ⟨by decide, good, by decide, rfl, rfl⟩

/-- Both pre-funded thresholds follow from the exact prefix theorem even
though neither opening fee balance covers the full two-limit envelope.
The calls need separate source and certificate justification. -/
theorem both_payers {book : List (Obligation × Certificate)}
    (checked : Liveness.Checked book) (refines : Liveness.Refinement book scenario)
    (cert : certified 1 second) :
    Delivered scenario sourcePays .source 7 schedule 2 ∧
    Delivered scenario receiverPays .destination 7 schedule 2 :=
  ⟨deliver checked refines linked_both.1 measured_both.1 cover_both.1 (opportunity rfl rfl cert),
   deliver checked refines linked_both.2 measured_both.2 cover_both.2 (opportunity rfl rfl cert)⟩

/-- Two successful SCALLs spend 8 and 9, leaving 3 of 20. Validation
or application of the staged work then deterministically rejects. -/
def staged : Slot := ⟨24, 20, 29,
  [.scall fun _ => ⟨false, .active, false, some (.ok 15), some (.ok 3), false⟩,
   .scall fun _ => ⟨false, .active, false, some (.ok 7), some (.ok 4), false⟩], 4, []⟩

def rolledBack : Attempt := ⟨rate, 20, 4, ⟨3, .success⟩, .rejected, false, true, .funded⟩

theorem staged_trace : Measured rolledBack staged ∧ Path staged.events 20 ∧
    rolledBack.vm.outcome = .success ∧ rolledBack.committed = false ∧
    rolledBack.row = some ⟨false, 21, some 21, 22, true⟩ ∧ rejectedBurn rolledBack = 22 := by
  refine ⟨⟨rfl, by decide, .inl ⟨rfl, rfl⟩, rfl, by decide, by decide⟩, ?_, by decide⟩
  exact ⟨by decide, 15, 3, by decide, by decide, rfl,
    by decide, 7, 4, by decide, by decide, rfl, trivial⟩

/-- Neither a VM trap followed by application nor a non-abandoned VM
success missing an application verdict is valid evidence. -/
theorem mismatched_stage :
    ¬ Measured {retry with application := .rejected} first ∧
    ¬ Measured {paid with application := .skipped} second := by
  constructor <;> intro m <;> rcases m.observed with ⟨_, phase⟩ | ⟨_, stop, _⟩
  all_goals simp [Attempt.aligned, retry, paid] at *

/-- Synthetic counterpart of Core's meter test. After 70 VM units a
30-unit controller write fits, then one more unit is denied. Only the four
authority units are priced above the signed work limit. -/
def recordSlot : Slot := ⟨100, 100, 105, [.debit 70 false], 4, [30, 1]⟩
def recordAttempt : Attempt :=
  ⟨rate, 100, 34, ⟨30, .success⟩, .rejected, false, true, .funded⟩

theorem retained_prefix :
    Measured recordAttempt recordSlot ∧ recordAttempt.fee = 105 ∧
    recordAttempt.row = some ⟨false, 104, some 104, 105, true⟩ ∧
    rejectedBurn recordAttempt = 105 ∧ recordAttempt.vm.balance = 30 ∧
    recordAttempt.committed = false ∧
    ({recordAttempt with tail := .uncharged} : Attempt).row =
      some ⟨false, 104, none, 0, false⟩ ∧
    ({recordAttempt with tail := .deferred} : Attempt).row = none := by
  exact ⟨⟨rfl, by decide, .inl ⟨rfl, rfl⟩, rfl, by decide, by decide⟩, by decide +kernel⟩

/-- Either cap can bind independently. An earlier admitted prefix survives,
and even a smaller request after the first denied one never runs. -/
theorem reservation_boundaries :
    reserveWrites 100 110 70 [30] = ⟨[30], none⟩ ∧
    reserveWrites 100 110 70 [31] = ⟨[], some 31⟩ ∧
    reserveWrites 110 100 70 [31] = ⟨[], some 31⟩ ∧
    reserveWrites 100 110 70 [20, 10, 1] = ⟨[20, 10], some 1⟩ ∧
    reserveWrites 110 100 70 [20, 11, 1] = ⟨[20], some 11⟩ ∧
    Measured recordAttempt {recordSlot with blockWork := 110} ∧
    Measured recordAttempt {recordSlot with signed := 110, limit := 115} ∧
    Measured {recordAttempt with application := .accepted} {recordSlot with requests := [30]} := by
  refine ⟨by decide, by decide, by decide, by decide, by decide, ?_, ?_, ?_⟩
  all_goals exact ⟨rfl, by decide, .inl ⟨rfl, rfl⟩, rfl, by decide, by decide⟩

/-- Reject inconsistent metering and verdicts, including an invented
instruction reservation on a VM trap. -/
theorem invalid_records :
    ¬ Measured {recordAttempt with recordGas := 4} recordSlot ∧
    ¬ Measured {recordAttempt with recordGas := 35} recordSlot ∧
    ¬ Measured recordAttempt {recordSlot with limit := 104} ∧
    ¬ Measured {recordAttempt with application := .accepted} recordSlot ∧
    ¬ Measured {retry with recordGas := 8} {first with requests := [1]} := by
  refine ⟨fun m => ?_, fun m => ?_, fun m => ?_, fun m => ?_, fun m => ?_⟩
  · exact (by decide : (4 : Nat) ≠ 4 + 30) m.records
  · exact (by decide : (35 : Nat) ≠ 4 + 30) m.records
  · exact (by decide : ¬ amount rate (100 + 4) ≤ 104) m.covered
  · exact (by decide : Application.accepted ≠ .rejected) (m.refusal (by decide))
  · exact (by decide : [(1 : Nat)] ≠ []) (m.skipped rfl)

def afterRejection (h : History) (sender receiver : Int) : History :=
  ⟨fun i => if i = 0 then rolledBack else h.attempt i,
   fun i => if i = 0 then sender else h.source i,
   fun i => if i = 0 then receiver else h.destination i,
   fun i => if i = 0 then 50 else h.supply i⟩

def fromSender := afterRejection sourcePays 50 0
def fromReceiver := afterRejection receiverPays 7 43
def retrySlots (i : Nat) := if i = 0 then staged else second

/-- Twenty-two burned on rejection and a next cap of 21 require 43
fee units. The actual second burn is 18. -/
theorem retry_funding :
    prior fromSender 1 + second.limit = 43 ∧ prior fromReceiver 1 + second.limit = 43 ∧
    Funds fromSender .source 7 0 43 ∧ ¬ Funds fromSender .source 7 0 44 ∧
    Funds fromReceiver .destination 7 0 43 ∧ ¬ Funds fromReceiver .destination 7 0 44 ∧
    burns fromSender 2 = 40 ∧ burns fromReceiver 2 = 40 ∧
    Settled fromSender .source 7 2 ∧ Settled fromReceiver .destination 7 2 := by
  unfold Funds Settled
  decide +kernel

theorem linked_retry : Linked scenario fromSender .source 7 ∧
    Linked scenario fromReceiver .destination 7 := by
  constructor <;> constructor
  all_goals
    first
    | decide +kernel
    | intro i
      cases i with
      | zero => decide +kernel
      | succ i =>
        cases i with
        | zero => decide +kernel
        | succ n =>
          simp [scenario, fromSender, fromReceiver, afterRejection, sourcePays, receiverPays,
            attempts, Attempt.committed, Attempt.fee, Attempt.row, project, paid] <;> omega

private def withFirst (opening : Slot) (i : Nat) :=
  if i = 0 then opening else second

private theorem delivery_after {book : List (Obligation × Certificate)}
    (checked : Liveness.Checked book) (refines : Liveness.Refinement book scenario)
    (cert : certified 1 second) (opening : Slot) (m : Measured rolledBack opening)
    (limit : opening.limit ≤ 43) :
    Delivered scenario fromSender .source 7 (withFirst opening) 2 ∧
    Delivered scenario fromReceiver .destination 7 (withFirst opening) 2 := by
  have charge : rejectedBurn rolledBack = 22 := by decide +kernel
  have cap : second.limit = 21 := rfl
  refine ⟨deliver checked refines linked_retry.1 ?_ ?_ (opportunity rfl rfl cert),
    deliver checked refines linked_retry.2 ?_ ?_ (opportunity rfl rfl cert)⟩
  all_goals
    intro i before
    have : i = 0 ∨ i = 1 := by omega
    rcases this with rfl | rfl
    all_goals
      first
      | exact m
      | exact metered.2.1
      | intro _
        simp [withFirst, Funds, fromSender, fromReceiver, afterRejection, prior] <;> omega

theorem retry_delivery {book : List (Obligation × Certificate)}
    (checked : Liveness.Checked book) (refines : Liveness.Refinement book scenario)
    (cert : certified 1 second) :
    Delivered scenario fromSender .source 7 retrySlots 2 ∧
    Delivered scenario fromReceiver .destination 7 retrySlots 2 :=
  delivery_after checked refines cert staged staged_trace.1 (by decide)

/-- The same 22-unit burn also arises from one first-use unit and three
admitted post-VM units. The next one fits the signed cap but exceeds block
room. The rejected business leaves the same two payer histories. -/
def recordRetry : Slot := { staged with authority := 1, requests := [3, 1], limit := 26 }

theorem record_retry_measured : Measured rolledBack recordRetry ∧
    reservations rolledBack recordRetry = ⟨[3], some 1⟩ ∧
    rejectedBurn rolledBack + second.limit = 43 := by
  exact ⟨⟨rfl, by decide, .inl ⟨rfl, rfl⟩, rfl, by decide, by decide⟩, rfl, rfl⟩

theorem record_retry_delivery {book : List (Obligation × Certificate)}
    (checked : Liveness.Checked book) (refines : Liveness.Refinement book scenario)
    (cert : certified 1 second) :
    let slots := fun i : Nat => if i = 0 then recordRetry else second
    Delivered scenario fromSender .source 7 slots 2 ∧
    Delivered scenario fromReceiver .destination 7 slots 2 :=
  delivery_after checked refines cert recordRetry record_retry_measured.1 (by decide)

end Kotodama.PaymentWindow.Cases
