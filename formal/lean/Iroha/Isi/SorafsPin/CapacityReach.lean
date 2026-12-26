import Iroha.Isi.SorafsPin.Reliability

/-!
# Capacity accounting over every reachable state, and its defects

The induction permits any sequence of successful declarations, reports and external writes
that leave fee ledgers intact. Both report selections preserve the same ledger invariants.
The catalog and its counterexamples use the original owner-reporting selection.
-/

namespace Iroha.Isi.SorafsPin.Capacity
open Pricing

/-- Fee components always sum to the accrued fee, and the last window is well formed. -/
def LedgerOk (l : FeeLedger) : Prop :=
  l.accrued = l.storageFee + l.egressFee ∧ (l.lastEnd = 0 ∨ l.lastStart < l.lastEnd)

def Ok (s : State) : Prop := ∀ p, LedgerOk (s.ledger p)

theorem Declare.preserves {a d} {w w' : World State}
    (h : (Declare.exec a d).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨b, c, g, rfl⟩ := (Declare.exec_ok_iff ..).1 h
  intro p
  by_cases hp : p = d.provider
  · subst hp
    have := ok d.provider
    simpa [declared, State.ledger, LedgerOk] using this
  · have := ok p
    simpa [declared, State.ledger, hp, LedgerOk] using this

private theorem recorded_preserves {s k r x} (h : settle s k r = some x) (ok : Ok s) :
    Ok (recorded s r x) := by
  intro p
  by_cases hp : p = r.provider
  · subst hp
    obtain ⟨fe, _, l, hl, h1, h2, h3, h4, h5, _⟩ := settle_some h
    obtain ⟨ha, rfl, h6, _⟩ := accrue_some hl
    have hx : (recorded s r x).ledger r.provider = x.1 := by simp [recorded, State.ledger]
    unfold LedgerOk
    rw [hx, h1, h2, h3, h4, h5]
    exact ⟨by simp only; omega, Or.inr h6⟩
  · have := ok p
    simpa [recorded, State.ledger, hp] using this

theorem Telemetry.preserves {a r} {w w' : World State}
    (h : (Telemetry.exec a r).run w = .ok ((), w')) (ok : Ok w.fam) : Ok w'.fam := by
  obtain ⟨row, c, ⟨_, _, rfl⟩ | ⟨k, x, f, rfl⟩⟩ := (Telemetry.exec_ok_iff ..).1 h
  · exact ok
  · exact recorded_preserves f.settled ok

inductive Step : World State → World State → Prop
  | declare {a d w w'} (h : (Declare.exec a d).run w = .ok ((), w')) : Step w w'
  | telemetry {a r w w'} (h : (Telemetry.exec a r).run w = .ok ((), w')) : Step w w'
  | metered {a r w w'} (h : (Reliability.recordTelemetry a r).run w = .ok ((), w')) : Step w w'
  /-- A renewal under the reliability rules after the first window keeps the totals. -/
  | renewed {p t} {w w' : World State}
      (h : w'.fam.ledgers = Pin.upd w.fam.ledgers p (some { w.fam.ledger p with updated := t })) :
      Step w w'
  /-- Any write outside the fee ledgers: credit, reserve, owners, orders, pricing, time. -/
  | other {w w' : World State} (h : w'.fam.ledgers = w.fam.ledgers) : Step w w'

theorem Step.selected {count total same a r w w'}
    (h : (Reliability.selectedTelemetry count total same a r).run w = .ok ((), w')) :
    Step w w' := by
  rcases (Reliability.selectedTelemetry_ok_iff ..).1 h with ⟨_, owner⟩ | ⟨_, _, _, meter⟩
  · exact .telemetry owner
  · exact .metered meter

theorem Step.preserves {w w' : World State} (h : Step w w') (ok : Ok w.fam) : Ok w'.fam := by
  cases h with
  | declare h => exact Declare.preserves h ok
  | telemetry h => exact Telemetry.preserves h ok
  | metered h =>
    rename_i r
    obtain ⟨_, _, _, k, x, _, paid, rfl⟩ := (Reliability.recordTelemetry_ok_iff ..).1 h
    have before : Ok (Reliability.meteringState w.fam k r) := by
      intro p
      by_cases hp : p = r.provider
      · subst hp
        rw [Reliability.metering_ledger]
        exact ok r.provider
      · have := ok p
        simpa [Reliability.meteringState, State.ledger, hp] using this
    intro p
    have after := recorded_preserves paid before p
    rwa [Reliability.recorded_ledger] at after
  | renewed h =>
    rename_i q t
    intro p
    have := ok p
    unfold State.ledger at this ⊢
    rw [h]
    by_cases hp : p = q
    · subst hp; simpa [State.ledger, LedgerOk] using this
    · simpa [hp] using this
  | other h => intro p; have := ok p; unfold State.ledger at this ⊢; rw [h]; exact this

inductive Reachable (init : World State) : World State → Prop
  | refl : Reachable init init
  | step {w w'} : Reachable init w → Step w w' → Reachable init w'

theorem Reachable.ok {init w : World State} (hi : Ok init.fam) (h : Reachable init w) :
    Ok w.fam := by
  induction h with
  | refl => exact hi
  | step _ hs ih => exact hs.preserves ih

/-- Progress of one provider's ledger: the window cursor, fees and penalties never move back. -/
structure Later (l m : FeeLedger) : Prop where
  cursor : l.lastEnd ≤ m.lastEnd
  accrued : l.accrued ≤ m.accrued
  utilised : l.utilised ≤ m.utilised
  penalty : l.penalty ≤ m.penalty

private theorem recorded_later {s k r x} (h : settle s k r = some x) (p : Nat) :
    Later (s.ledger p) ((recorded s r x).ledger p) := by
  by_cases hp : p = r.provider
  · subst hp
    obtain ⟨fe, _, l, hl, h1, _, _, h4, _, _, h7, _, h9, _⟩ := settle_some h
    obtain ⟨_, rfl, h6, h8, _⟩ := accrue_some hl
    have hx : (recorded s r x).ledger r.provider = x.1 := by simp [recorded, State.ledger]
    constructor
    · rw [hx, h4]; simp only; rcases h8 with h8 | h8 <;> omega
    · rw [hx, h1]; simp only; omega
    · rw [hx, h7]; simp only; omega
    · rw [hx]; exact h9
  · constructor <;> simp [recorded, State.ledger, hp]

theorem Step.later {w w' : World State} (h : Step w w') (p : Nat) :
    Later (w.fam.ledger p) (w'.fam.ledger p) := by
  cases h with
  | declare h =>
    obtain ⟨b, c, g, rfl⟩ := (Declare.exec_ok_iff ..).1 h
    rename_i d
    by_cases hp : p = d.provider
    · subst hp; constructor <;> simp [declared, State.ledger]
    · constructor <;> simp [declared, State.ledger, hp]
  | telemetry h =>
    obtain ⟨row, c, ⟨_, _, rfl⟩ | ⟨k, x, f, rfl⟩⟩ := (Telemetry.exec_ok_iff ..).1 h
    · exact ⟨Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, Nat.le_refl _⟩
    · exact recorded_later f.settled p
  | metered h =>
    rename_i r
    obtain ⟨_, _, _, k, x, _, paid, rfl⟩ := (Reliability.recordTelemetry_ok_iff ..).1 h
    have after := recorded_later paid p
    rw [Reliability.recorded_ledger] at after
    by_cases hp : p = r.provider
    · subst hp
      rw [Reliability.metering_ledger] at after
      exact ⟨after.cursor, after.accrued, after.utilised, after.penalty⟩
    · have same : (Reliability.meteringState w.fam k r).ledger p = w.fam.ledger p := by
        simp [Reliability.meteringState, State.ledger, hp]
      rwa [same] at after
  | renewed h =>
    rename_i q t
    unfold State.ledger
    rw [h]
    by_cases hp : p = q
    · subst hp; constructor <;> simp [State.ledger]
    · constructor <;> simp [hp]
  | other h => unfold State.ledger; rw [h]; constructor <;> exact Nat.le_refl _

theorem Reachable.later {init w : World State} (h : Reachable init w) (p : Nat) :
    Later (init.fam.ledger p) (w.fam.ledger p) := by
  induction h with
  | refl => exact ⟨Nat.le_refl _, Nat.le_refl _, Nat.le_refl _, Nat.le_refl _⟩
  | step _ hs ih =>
    have := hs.later p
    exact ⟨Nat.le_trans ih.1 this.1, Nat.le_trans ih.2 this.2, Nat.le_trans ih.3 this.3,
      Nat.le_trans ih.4 this.4⟩

/-! ## Defect: renewing a declaration forgets the accumulated declared capacity -/

/-- `RegisterCapacityDeclaration` resets the accumulated declared total to the new commitment but
keeps the accumulated utilised total. Once more than twice the commitment was utilised, every later
report except an exact replay is refused: the provider can never report, pay or be penalized again
under this declaration. -/
theorem Declare.bricks_telemetry_counterexample {a : AccountId} {d : Declaration}
    {w w' : World State} (h : (Declare.exec a d).run w = .ok ((), w'))
    (hu : 2 * d.committed < (w.fam.ledger d.provider).utilised)
    (b : AccountId) (r : Report) (hr : r.provider = d.provider)
    (hn : sameNonce r (w'.fam.ledger r.provider) = false) :
    ¬ ∃ v, (Telemetry.exec b r).run w' = .ok ((), v) := by
  rintro ⟨v, hv⟩
  obtain ⟨_, _, hutil, hdecl, _⟩ := Declare.frame h
  obtain ⟨bb, c, g, hw⟩ := (Declare.exec_ok_iff ..).1 h
  obtain ⟨row, cm, ⟨h1, _⟩ | ⟨k, x, f, _⟩⟩ := (Telemetry.exec_ok_iff ..).1 hv
  · rw [hn] at h1; cases h1
  obtain ⟨fe, _, l, hl, _⟩ := settle_some f.settled
  obtain ⟨_, _, _, _, hle⟩ := accrue_some hl
  have hrow : row.committed = d.committed := by
    have hs := cm.stored
    rw [hw, hr] at hs
    simp [declared] at hs
    rw [← hs]; rfl
  have hb := cm.bounded
  simp only [Report.bounded, Bool.and_eq_true, decide_eq_true_eq] at hb
  have hd : r.declared ≤ d.committed := by rw [← hrow]; exact hb.1.1.1.1.1.2
  rw [hr, hutil, hdecl] at hle
  omega

/-- The defect violates the ledger's own bound that utilisation never exceeds declaration. -/
theorem Declare.ratio_counterexample {a : AccountId} {d : Declaration} {w w' : World State}
    (h : (Declare.exec a d).run w = .ok ((), w'))
    (hu : d.committed < (w.fam.ledger d.provider).utilised) :
    (w'.fam.ledger d.provider).declared < (w'.fam.ledger d.provider).utilised := by
  obtain ⟨_, _, h1, h2, _⟩ := Declare.frame h
  omega

/-! ## Original owner-reporting selection only: reported windows are not bound to consensus time -/

/-- A report that succeeds at one block time succeeds at every block time: a window may lie wholly in
the future, up to the largest second. -/
theorem Telemetry.future_window_counterexample {a : AccountId} {r : Report} {w w' : World State}
    (h : (Telemetry.exec a r).run w = .ok ((), w')) (t : Nat) :
    ∃ v, (Telemetry.exec a r).run
      { w with fam := { w.fam with pin := { w.fam.pin with nowMs := t } } } = .ok ((), v) := by
  obtain ⟨row, c, ⟨h1, h2, _⟩ | ⟨k, x, f, _⟩⟩ := (Telemetry.exec_ok_iff ..).1 h
  · exact ⟨_, (Telemetry.exec_ok_iff ..).2 ⟨row, ⟨c.1, c.2, c.3, c.4, c.5, c.6⟩, Or.inl ⟨h1, h2, rfl⟩⟩⟩
  · exact ⟨_, (Telemetry.exec_ok_iff ..).2 ⟨row, ⟨c.1, c.2, c.3, c.4, c.5, c.6⟩,
      Or.inr ⟨k, x, ⟨f.1, f.2, f.3, f.4⟩, rfl⟩⟩⟩

/-- After a window ending at the largest second, no different report is ever accepted. -/
theorem Telemetry.exhausted_counterexample {a b : AccountId} {r q : Report} {w w' : World State}
    (h : (Telemetry.exec a r).run w = .ok ((), w')) (he : r.windowEnd = u64Max)
    (hq : q.provider = r.provider) (hmax : q.windowEnd ≤ u64Max) :
    ∀ v, (Telemetry.exec b q).run w' = .ok ((), v) → v = w' := by
  intro v hv
  rcases Telemetry.advance hv with hv | ⟨_, _, h1, h2⟩
  · exact hv
  · exfalso
    have hend : (w'.fam.ledger r.provider).lastEnd = u64Max := by
      obtain ⟨row, c, ⟨_, h5, hw⟩ | ⟨k, x, f, rfl⟩⟩ := (Telemetry.exec_ok_iff ..).1 h
      · rw [hw]
        simp only [sameWindow, Bool.and_eq_true, beq_iff_eq] at h5
        omega
      · obtain ⟨fe, _, l, hl, _, _, _, h4, _⟩ := settle_some f.settled
        obtain ⟨_, rfl, _⟩ := accrue_some hl
        have hx : (recorded w.fam r x).ledger r.provider = x.1 := by simp [recorded, State.ledger]
        rw [hx, h4]; exact he
    rw [hq] at h1
    omega

isi "iroha.instruction.v1::sorafs::RegisterCapacityDeclaration" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::RegisterCapacityDeclaration",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn ensure_capacity_covers_active_automatic_allocations(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::pub(crate) fn validate_stored_capacity_declaration(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::fn enforce_provider_owner(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reserve.rs::pub(super) fn verified_provider_bond("]
  model := Declare.exec
  characterization := [Declare.exec_ok_iff]
  effects := [Declare.exec_within]
  authority := [Declare.authority]
  invariant := [Declare.preserves, Declare.funded, Declare.covers_orders]
  property := [Declare.frame, Declare.bricks_telemetry_counterexample, Declare.ratio_counterexample]

isi "iroha.instruction.v1::sorafs::RecordCapacityTelemetry" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::RecordCapacityTelemetry",
    "crates/iroha_data_model/src/sorafs/capacity.rs::pub fn accrue(&mut self, accrual: &CapacityAccrual)",
    "crates/iroha_data_model/src/sorafs/pricing.rs::pub fn apply_charge(",
    "crates/iroha_data_model/src/sorafs/pricing.rs::pub fn apply_penalty(",
    "crates/iroha_data_model/src/sorafs/pricing.rs::pub fn storage_charge(",
    "crates/iroha_data_model/src/sorafs/pricing.rs::pub fn required_collateral("]
  model := Telemetry.exec
  characterization := [Telemetry.exec_ok_iff]
  effects := [Telemetry.exec_within]
  authority := [Telemetry.authority]
  conservation := [Telemetry.custody]
  invariant := [Telemetry.preserves, Telemetry.advance, Telemetry.no_replay]
  property := [Telemetry.future_window_counterexample, Telemetry.exhausted_counterexample]

end Iroha.Isi.SorafsPin.Capacity
