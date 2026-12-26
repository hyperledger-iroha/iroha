import Iroha.Isi.SorafsPin.CapacityDeclare

/-!
# Capacity telemetry

The catalog's `Telemetry.exec` describes the original owner-reporting selection of
`RecordCapacityTelemetry`. The independently metered selection in `Reliability.lean` shares
the fee, credit and recorded-state functions below. Both projections omit the consensus-visible
proof-health alert event and describe the ledger and credit effects.
-/

namespace Iroha.Isi.SorafsPin.Capacity
open Pricing

/-- Submitter allow-lists. -/
def Config.submitterOk (g : Config) (a : AccountId) (p : Nat) : Bool :=
  !g.requireSubmitter ||
    (match g.perProvider p with
      | some l => l.contains a
      | none => g.submitters.contains a)

/-- Capacity and window bounds of one report against the committed capacity. -/
def Report.bounded (g : Config) (r : Report) (committed : Nat) : Bool :=
  !(g.rejectZero && (r.declared == 0 || r.effective == 0 || r.utilised == 0)) &&
  decide (r.declared ≤ committed) && decide (r.effective ≤ committed) &&
  decide (r.utilised ≤ committed) && decide (r.effective ≤ r.declared) &&
  decide (r.utilised ≤ r.declared) && decide (r.windowStart < r.windowEnd)

def sameNonce (r : Report) (l : FeeLedger) : Bool := decide (r.nonce ≠ 0) && l.nonce == r.nonce

def sameWindow (r : Report) (l : FeeLedger) : Bool :=
  r.windowStart == l.lastStart && r.windowEnd == l.lastEnd

/-- The window follows the last accepted one without overlap and within the allowed gap. -/
def follows (g : Config) (r : Report) (l : FeeLedger) : Bool :=
  decide (l.lastEnd = 0) || (decide (l.lastEnd ≤ r.windowStart) && decide (l.lastEnd < r.windowEnd) &&
    decide (r.windowStart - l.lastEnd ≤ g.maxGap))

def settle (s : State) (k : Cls) (r : Report) : Option (FeeLedger × Option Credit) := do
  let f ← fees s.pin.schedule k r
  let l ← (s.ledger r.provider).accrue r f
  match s.credit r.provider with
  | none => some (l, none)
  | some c => (settleCredit s.cfg s.pin.schedule k r f c l).map (fun x => (x.2, some x.1))

def recorded (s : State) (r : Report) (x : FeeLedger × Option Credit) : State :=
  { s with
    ledgers := Pin.upd s.ledgers r.provider (some x.1)
    credit := match x.2 with
      | some c => Pin.upd s.credit r.provider (some c)
      | none => s.credit }

/-- `RecordCapacityTelemetry`. -/
def Telemetry.exec (a : AccountId) (r : Report) : Prog State Unit := do
  let w ← view
  let s := w.fam
  require (s.cfg.submitterOk a r.provider) .unauthorized
  require (!(s.cfg.requireNonce && r.nonce == 0)) .malformed
  let row ← expect (s.pin.capacity.get r.provider) .notFound
  let d ← expect (s.decls r.provider) .notFound
  require (d.ownerMeta == a) .unauthorized
  require ((s.pin.owners r.provider).all (· == a)) .unauthorized
  require (r.bounded s.cfg row.committed) .policy
  if sameNonce r (s.ledger r.provider) = true then
    require (sameWindow r (s.ledger r.provider)) .policy
  else do
    require (follows s.cfg r (s.ledger r.provider)) .policy
    let k ← expect row.cls .malformed
    let x ← expect (settle s k r) .arithmetic
    setFam (recorded s r x)

structure Telemetry.Common (s : State) (a : AccountId) (r : Report) (row : Pin.Capacity) : Prop where
  submitter : s.cfg.submitterOk a r.provider = true
  nonce : (s.cfg.requireNonce && r.nonce == 0) = false
  stored : s.pin.capacity.get r.provider = some row
  declared : ∃ d, s.decls r.provider = some d ∧ d.ownerMeta = a
  owner : ((s.pin.owners r.provider).all (· == a)) = true
  bounded : r.bounded s.cfg row.committed = true

structure Telemetry.Fresh (s : State) (r : Report) (row : Pin.Capacity) (k : Cls)
    (x : FeeLedger × Option Credit) : Prop where
  fresh : sameNonce r (s.ledger r.provider) = false
  follows : follows s.cfg r (s.ledger r.provider) = true
  cls : row.cls = some k
  settled : settle s k r = some x

theorem Telemetry.exec_ok_iff (a : AccountId) (r : Report) (w w' : World State) :
    (Telemetry.exec a r).run w = .ok ((), w') ↔
      ∃ row, Telemetry.Common w.fam a r row ∧
        ((sameNonce r (w.fam.ledger r.provider) = true ∧
            sameWindow r (w.fam.ledger r.provider) = true ∧ w' = w) ∨
         (∃ k x, Telemetry.Fresh w.fam r row k x ∧ w' = { w with fam := recorded w.fam r x })) := by
  isi_ok [Telemetry.exec, ite_ok_iff]
  constructor
  · rintro ⟨h1, h2, row, h3, d, h4, h5, h6, h7, h⟩
    refine ⟨row, ⟨h1, h2, h3, ⟨d, h4, h5⟩, h6, h7⟩, ?_⟩
    rcases h with ⟨h8, h9, h10⟩ | ⟨h8, h9, k, h10, x, h11, h12⟩
    · exact Or.inl ⟨h8, h9, h10⟩
    · exact Or.inr ⟨k, x, ⟨by simpa using h8, h9, h10, h11⟩, h12⟩
  · rintro ⟨row, ⟨h1, h2, h3, ⟨d, h4, h5⟩, h6, h7⟩, h⟩
    refine ⟨h1, h2, row, h3, d, h4, h5, h6, h7, ?_⟩
    rcases h with ⟨h8, h9, h10⟩ | ⟨k, x, ⟨h8, h9, h10, h11⟩, h12⟩
    · exact Or.inl ⟨h8, h9, h10⟩
    · exact Or.inr ⟨by simpa using h8, h9, k, h10, x, h11, h12⟩

theorem Telemetry.exec_within (a : AccountId) (r : Report) :
    (Telemetry.exec a r).Within Effects.tables := by
  unfold Telemetry.exec; effects

variable {a : AccountId} {r : Report} {w w' : World State}

/-- Under the original selection only the declared owner reports, and never against another
registered owner. -/
theorem Telemetry.authority (h : (Telemetry.exec a r).run w = .ok ((), w')) :
    (∃ d, w.fam.decls r.provider = some d ∧ d.ownerMeta = a) ∧
    ∀ o, w.fam.pin.owners r.provider = some o → o = a := by
  obtain ⟨row, c, _⟩ := (Telemetry.exec_ok_iff ..).1 h
  refine ⟨c.declared, fun o ho => ?_⟩
  have := c.owner
  rw [ho] at this; simpa using this

theorem accrue_some {l l' : FeeLedger} {f : Fees} (h : l.accrue r f = some l') :
    l.storageFee + l.egressFee = l.accrued ∧
    l' = { l with
      declared := l.declared + r.declared, utilised := l.utilised + r.utilised,
      storageFee := l.storageFee + f.storage, egressFee := l.egressFee + f.egress,
      accrued := l.accrued + (f.storage + f.egress), expected := f.expected,
      lastStart := r.windowStart, lastEnd := r.windowEnd, nonce := r.nonce, updated := r.windowEnd } ∧
    r.windowStart < r.windowEnd ∧ (l.lastEnd = 0 ∨ (l.lastEnd < r.windowEnd ∧ l.lastEnd ≤ r.windowStart)) ∧
    l.utilised + r.utilised ≤ l.declared + r.declared := by
  unfold FeeLedger.accrue at h
  split at h
  · rename_i hc
    cases h
    exact ⟨hc.2.2.2.2.1, rfl, hc.1, hc.2.2.1, hc.2.2.2.2.2.2.2.1⟩
  · cases h

/-- What one accepted window did to the ledger and to the provider credit. -/
theorem settle_some {s : State} {k : Cls} {x : FeeLedger × Option Credit}
    (h : settle s k r = some x) : ∃ f, fees s.pin.schedule k r = some f ∧
      ∃ l, (s.ledger r.provider).accrue r f = some l ∧
      x.1.accrued = l.accrued ∧ x.1.storageFee = l.storageFee ∧ x.1.egressFee = l.egressFee ∧
      x.1.lastEnd = l.lastEnd ∧ x.1.lastStart = l.lastStart ∧ x.1.declared = l.declared ∧
      x.1.utilised = l.utilised ∧ x.1.nonce = l.nonce ∧ l.penalty ≤ x.1.penalty ∧
      (∀ c, s.credit r.provider = some c → ∃ c', x.2 = some c' ∧
        c'.bonded + c'.slashed = c.bonded + c.slashed ∧ c.slashed ≤ c'.slashed) ∧
      (s.credit r.provider = none → x.2 = none) := by
  simp only [settle, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨f, hf, l, hl, h⟩ := h
  refine ⟨f, hf, l, hl, ?_⟩
  cases hc : s.credit r.provider with
  | none =>
    rw [hc] at h; cases h
    exact ⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl, rfl, Nat.le_refl _, by simp, by simp⟩
  | some c =>
    rw [hc] at h
    simp only [Option.map_eq_some_iff] at h
    obtain ⟨y, hy, rfl⟩ := h
    obtain ⟨c', l'⟩ := y
    obtain ⟨h1, h2⟩ := settleCredit_custody hy
    simp only [settleCredit, Option.bind_eq_bind, Option.bind_eq_some_iff] at hy
    obtain ⟨_, _, _, _, _, _, _, _, hy⟩ := hy
    obtain ⟨g1, g2, g3, g4, g5, g6, g7, g8, g9⟩ := penalize_ledger hy
    refine ⟨g1, g2, g3, g4, g5, g6, g7, g8, g9, fun d hd => ?_, by simp⟩
    cases hd
    exact ⟨c', rfl, h1, h2⟩

/-- Accepted windows never overlap and strictly advance; a replay changes nothing. -/
theorem Telemetry.advance (h : (Telemetry.exec a r).run w = .ok ((), w')) :
    w' = w ∨ ((w'.fam.ledger r.provider).lastEnd = r.windowEnd ∧
      (w'.fam.ledger r.provider).lastStart = r.windowStart ∧
      (w.fam.ledger r.provider).lastEnd ≤ r.windowStart ∧ r.windowStart < r.windowEnd) := by
  obtain ⟨row, c, ⟨_, _, h⟩ | ⟨k, x, f, rfl⟩⟩ := (Telemetry.exec_ok_iff ..).1 h
  · exact Or.inl h
  · right
    obtain ⟨fe, _, l, hl, _, _, _, h4, h5, _⟩ := settle_some f.settled
    obtain ⟨_, rfl, h6, h7, _⟩ := accrue_some hl
    have hx : (recorded w.fam r x).ledger r.provider = x.1 := by simp [recorded, State.ledger]
    refine ⟨by rw [hx, h4], by rw [hx, h5], ?_, h6⟩
    rcases h7 with h7 | h7
    · omega
    · exact h7.2

/-- A window that was accepted is never accepted again. -/
theorem Telemetry.no_replay (h : (Telemetry.exec a r).run w = .ok ((), w')) (b : AccountId) :
    ∀ v, (Telemetry.exec b r).run w' = .ok ((), v) → v = w' := by
  intro v hv
  rcases Telemetry.advance hv with hv | ⟨_, _, h1, h2⟩
  · exact hv
  · exfalso
    rcases Telemetry.advance h with rfl | ⟨h3, _, _, _⟩
    · obtain ⟨row, c, ⟨h4, h5, _⟩ | ⟨k, x, f, hw⟩⟩ := (Telemetry.exec_ok_iff ..).1 h
      · simp only [sameWindow, Bool.and_eq_true, beq_iff_eq] at h5
        omega
      · obtain ⟨fe, _, l, hl, _, _, _, h4, h5, _⟩ := settle_some f.settled
        obtain ⟨_, rfl, h6, _, _⟩ := accrue_some hl
        have hx : (recorded w'.fam r x).ledger r.provider = x.1 := by simp [recorded, State.ledger]
        have hw' : w'.fam = recorded w'.fam r x := congrArg World.fam hw
        rw [hw', hx, h4] at h1
        simp only at h1
        omega
    · omega

/-- Slashing preserves the custody total across both governed selections. -/
theorem recorded_custody {s : State} {k : Cls} {x : FeeLedger × Option Credit}
    (h : settle s k r = some x) {p : Nat} {c : Credit}
    (hc : s.credit p = some c) : ∃ c', (recorded s r x).credit p = some c' ∧
      c'.bonded + c'.slashed = c.bonded + c.slashed ∧ c.slashed ≤ c'.slashed := by
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, hk, _⟩ := settle_some h
  by_cases hp : p = r.provider
  · subst hp
    obtain ⟨c', h1, h2, h3⟩ := hk c hc
    exact ⟨c', by simp [recorded, h1], h2, h3⟩
  · refine ⟨c, ?_, rfl, Nat.le_refl _⟩
    simp only [recorded]
    cases x.2 <;> simp [hp, hc]

/-- Slashing only relabels custody: bonded plus slashed is unchanged, and slashing is irreversible. -/
theorem Telemetry.custody (h : (Telemetry.exec a r).run w = .ok ((), w')) {p : Nat} {c : Credit}
    (hc : w.fam.credit p = some c) : ∃ c', w'.fam.credit p = some c' ∧
      c'.bonded + c'.slashed = c.bonded + c.slashed ∧ c.slashed ≤ c'.slashed := by
  obtain ⟨row, _, ⟨_, _, rfl⟩ | ⟨k, x, f, rfl⟩⟩ := (Telemetry.exec_ok_iff ..).1 h
  · exact ⟨c, hc, rfl, Nat.le_refl _⟩
  · exact recorded_custody f.settled hc

end Iroha.Isi.SorafsPin.Capacity
