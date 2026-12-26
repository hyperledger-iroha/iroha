import Iroha.Isi.Game.PartCommit

/-! `AcknowledgeGameUnitImportV1`, `CancelGameUnitExportRequestV1` and
`CancelReservedGameUnitImportV1`. None of them moves a unit. -/

namespace Iroha.Isi.Game.Partition

/-! ## Acknowledgement -/

structure AckProof where
  record : Ack
  evidence : Evidence
  deriving DecidableEq

def ackRow (r : Row) (a : Ack) : Row := { r with ack := some a, capture := none }

def acknowledged (f : State) (r : Row) (a : Ack) : Option State :=
  match r.ack with
  | some b => if b = a then some f else none
  | none => if liveGuard f r = true ∧ (ackRow r a).valid = true then
      some (storeRow f (ackRow r a) []) else none

def ackGuards (r : Row) (a : Ack) : Guards :=
  [ (r.valid && r.role == .source, .policy),
    (r.exported.isSome, .policy),
    (a.height != 0 && r.exported == some a.digest, .verification) ]

def acknowledge (ctx : Ctx) (x : AckProof) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.row x.record.transfer) .notFound
  checkAll (ackGuards r x.record)
  let p ← expect (w.fam.parts r.intent.world) .notFound
  checkAll (verifyGuards ctx p r.intent.destination x.record.height (.ack x.record) x.evidence)
  let f ← expect (acknowledged w.fam r x.record) .policy
  setFam f

/-- The common shape of the closing handlers. -/
theorem close_ok {t : Transfer} {gs : Row → Guards} {vs : Part → Row → Guards}
    {next : State → Part → Row → Option State} {w w' : World State} {u : Unit} :
    (do let w ← view
        let r ← expect (w.fam.row t) .notFound
        checkAll (gs r)
        let p ← expect (w.fam.parts r.intent.world) .notFound
        checkAll (vs p r)
        let f ← expect (next w.fam p r) .policy
        setFam f : Prog State Unit).run w = .ok (u, w') ↔
      ∃ r p f, w.fam.row t = some r ∧ Passed (gs r) ∧ w.fam.parts r.intent.world = some p ∧
        Passed (vs p r) ∧ next w.fam p r = some f ∧ w' = { w with fam := f } := by
  simp only [bind_ok_iff, view_ok_iff, expect_ok_iff, setFam_ok_iff, checkAll_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, r, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, p, _, ⟨h4, rfl⟩, _, _, ⟨h5, rfl⟩,
      f, _, ⟨h6, rfl⟩, rfl⟩
    exact ⟨r, p, f, h2, h3, h4, h5, h6, rfl⟩
  · rintro ⟨r, p, f, h2, h3, h4, h5, h6, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, r, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, p, w, ⟨h4, rfl⟩, (), w, ⟨h5, rfl⟩,
      f, w, ⟨h6, rfl⟩, rfl⟩

theorem close_within {t : Transfer} {gs : Row → Guards} {vs : Part → Row → Guards}
    {next : State → Part → Row → Option State} :
    (do let w ← view
        let r ← expect (w.fam.row t) .notFound
        checkAll (gs r)
        let p ← expect (w.fam.parts r.intent.world) .notFound
        checkAll (vs p r)
        let f ← expect (next w.fam p r) .policy
        setFam f : Prog State Unit).Within Effects.tables :=
  .bind .view fun _ => .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ => .bind (.expect _ _)
      fun _ => .setFam rfl _

theorem acknowledge_ok {ctx : Ctx} {x : AckProof} {w w' : World State} {u : Unit} :
    (acknowledge ctx x).run w = .ok (u, w') ↔
      ∃ r p f, w.fam.row x.record.transfer = some r ∧ Passed (ackGuards r x.record) ∧
        w.fam.parts r.intent.world = some p ∧
        Passed (verifyGuards ctx p r.intent.destination x.record.height (.ack x.record)
          x.evidence) ∧
        acknowledged w.fam r x.record = some f ∧ w' = { w with fam := f } :=
  close_ok (gs := fun r => ackGuards r x.record) (vs := fun p r => verifyGuards ctx p
    r.intent.destination x.record.height (.ack x.record) x.evidence)
    (next := fun f _ r => acknowledged f r x.record)

theorem acknowledge_within (ctx : Ctx) (x : AckProof) :
    (acknowledge ctx x).Within Effects.tables :=
  close_within (gs := fun r => ackGuards r x.record) (vs := fun p r => verifyGuards ctx p
    r.intent.destination x.record.height (.ack x.record) x.evidence)
    (next := fun f _ r => acknowledged f r x.record)

theorem acknowledge_authority {ctx : Ctx} {x : AckProof} {w w' : World State}
    (h : (acknowledge ctx x).run w = .ok ((), w')) :
    ∃ r, w.fam.row x.record.transfer = some r ∧ r.role = .source ∧
      r.exported = some x.record.digest ∧
      ctx.certifies r.intent.destination x.evidence (.ack x.record) = true := by
  obtain ⟨r, p, f, hr, hg, _, hv, _⟩ := acknowledge_ok.1 h
  simp only [ackGuards, passed_cons, Bool.and_eq_true, beq_iff_eq] at hg
  exact ⟨r, hr, hg.1.2, hg.2.2.1.2, (verifyGuards_sound hv).2.2.2.1⟩

theorem acknowledged_parts {f g : State} {r : Row} {a : Ack} (h : acknowledged f r a = some g) :
    g.parts = f.parts ∧ (∀ b, r.ack = some b → a = b ∧ g = f) := by
  unfold acknowledged at h
  split at h
  · rename_i b hb
    split at h
    · cases h
      rename_i e
      exact ⟨rfl, fun c hc => by rw [hb] at hc; cases hc; exact ⟨e.symm, rfl⟩⟩
    · cases h
  · rename_i hb
    split at h
    · cases h; exact ⟨rfl, fun c hc => by rw [hb] at hc; cases hc⟩
    · cases h

theorem acknowledge_inert {ctx : Ctx} {x : AckProof} {w w' : World State}
    (h : (acknowledge ctx x).run w = .ok ((), w')) : w'.fam.parts = w.fam.parts := by
  obtain ⟨r, p, f, _, _, _, _, ha, rfl⟩ := acknowledge_ok.1 h
  exact (acknowledged_parts ha).1

isi "iroha.game_partition.acknowledge_import.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition/captured.rs::impl Execute for AcknowledgeGameUnitImportV1"]
  model := acknowledge
  characterization := [acknowledge_ok]
  effects := [acknowledge_within]
  authority := [acknowledge_authority]
  invariant := [acknowledge_inert]

/-! ## Source cancellation -/

def cancelRow (r : Row) (height : Nat) : Row :=
  { r with cancel := some ⟨r.intent, height⟩, capture := none }

def cancelGuards (r : Row) (who : AccountId) : Guards :=
  [ (r.valid && r.role == .source, .policy),
    (r.intent.unit.owner == who && r.exported.isNone, .unauthorized) ]

/-- The locked unit must still be exactly the one the intent froze. -/
def cancelled (ctx : Ctx) (f : State) (r : Row) (who : AccountId) : Option State :=
  if r.cancel.isSome then some f
  else if liveGuard f r = true then
    (f.parts r.intent.world).bind fun p => (p.unit? r.intent.unit.id).bind fun u =>
      if u.owner = who ∧ u = { r.intent.unit with seq := r.intent.unit.seq - 1 } ∧
          2 ≤ ctx.height ∧ (cancelRow r ctx.height).valid = true then
        some (storeRow f (cancelRow r ctx.height) [.cancel ⟨r.intent, ctx.height⟩])
      else none
  else none

def cancelRequest (ctx : Ctx) (who : AccountId) (t : Transfer) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.row t) .notFound
  checkAll (cancelGuards r who)
  let f ← expect (cancelled ctx w.fam r who) .policy
  setFam f

theorem cancelRequest_ok {ctx : Ctx} {who : AccountId} {t : Transfer} {w w' : World State}
    {u : Unit} :
    (cancelRequest ctx who t).run w = .ok (u, w') ↔
      ∃ r f, w.fam.row t = some r ∧ Passed (cancelGuards r who) ∧
        cancelled ctx w.fam r who = some f ∧ w' = { w with fam := f } := by
  simp only [cancelRequest, bind_ok_iff, view_ok_iff, expect_ok_iff, setFam_ok_iff, checkAll_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, r, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, f, _, ⟨h4, rfl⟩, rfl⟩
    exact ⟨r, f, h2, h3, h4, rfl⟩
  · rintro ⟨r, f, h2, h3, h4, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, r, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, f, w, ⟨h4, rfl⟩, rfl⟩

theorem cancelRequest_within (ctx : Ctx) (who : AccountId) (t : Transfer) :
    (cancelRequest ctx who t).Within Effects.tables :=
  .bind .view fun _ => .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ =>
    .bind (.expect _ _) fun _ => .setFam rfl _

/-- Only the original owner cancels, and never after the unit left. -/
theorem cancelRequest_authority {ctx : Ctx} {who : AccountId} {t : Transfer} {w w' : World State}
    (h : (cancelRequest ctx who t).run w = .ok ((), w')) :
    ∃ r, w.fam.row t = some r ∧ r.role = .source ∧ r.intent.unit.owner = who ∧
      r.exported = none := by
  obtain ⟨r, f, hr, hg, _⟩ := cancelRequest_ok.1 h
  simp only [cancelGuards, passed_cons, Bool.and_eq_true, beq_iff_eq,
    Option.isNone_iff_eq_none] at hg
  exact ⟨r, hr, hg.1.2, hg.2.1.1, hg.2.1.2⟩

theorem cancelled_parts {ctx : Ctx} {f g : State} {r : Row} {who : AccountId}
    (h : cancelled ctx f r who = some g) : g.parts = f.parts := by
  unfold cancelled at h
  split at h
  · cases h; rfl
  · split at h
    · simp only [Option.bind_eq_some_iff] at h
      obtain ⟨p, _, u, _, h⟩ := h
      split at h
      · cases h; rfl
      · cases h
    · cases h

/-- Cancellation leaves the unit where it was. -/
theorem cancelRequest_inert {ctx : Ctx} {who : AccountId} {t : Transfer} {w w' : World State}
    (h : (cancelRequest ctx who t).run w = .ok ((), w')) : w'.fam.parts = w.fam.parts := by
  obtain ⟨r, f, _, _, hc, rfl⟩ := cancelRequest_ok.1 h
  exact cancelled_parts hc

isi "iroha.game_partition.cancel_export_request.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition/captured.rs::impl Execute for CancelGameUnitExportRequestV1"]
  model := cancelRequest
  characterization := [cancelRequest_ok]
  effects := [cancelRequest_within]
  authority := [cancelRequest_authority]
  invariant := [cancelRequest_inert]

/-! ## Destination cancellation -/

structure CancelProof where
  record : Cancel
  evidence : Evidence
  deriving DecidableEq

def releasedRow (r : Row) (c : Cancel) : Row := { r with cancel := some c, capture := none }

def releasedReservation (f : State) (r : Row) (c : Cancel) : Option State :=
  match r.cancel with
  | some b => if b = c then some f else none
  | none => if liveGuard f r = true ∧ (releasedRow r c).valid = true then
      some (storeRow f (releasedRow r c) []) else none

def releaseGuardsOf (r : Row) (c : Cancel) : Guards :=
  [ (r.valid && r.role == .destination, .policy),
    (r.intent == c.intent && r.exported.isNone && c.height != 0, .policy) ]

def cancelReservation (ctx : Ctx) (x : CancelProof) : Prog State Unit := do
  require x.record.intent.valid .malformed
  let w ← view
  let r ← expect (w.fam.row x.record.intent.id) .notFound
  checkAll (releaseGuardsOf r x.record)
  let p ← expect (w.fam.parts r.intent.world) .notFound
  checkAll (verifyGuards ctx p r.intent.source x.record.height (.cancel x.record) x.evidence)
  let f ← expect (releasedReservation w.fam r x.record) .policy
  setFam f

theorem cancelReservation_ok {ctx : Ctx} {x : CancelProof} {w w' : World State} {u : Unit} :
    (cancelReservation ctx x).run w = .ok (u, w') ↔
      x.record.intent.valid = true ∧
      ∃ r p f, w.fam.row x.record.intent.id = some r ∧ Passed (releaseGuardsOf r x.record) ∧
        w.fam.parts r.intent.world = some p ∧
        Passed (verifyGuards ctx p r.intent.source x.record.height (.cancel x.record)
          x.evidence) ∧
        releasedReservation w.fam r x.record = some f ∧ w' = { w with fam := f } := by
  unfold cancelReservation
  rw [bind_ok_iff]
  simp only [require_ok_iff]
  rw [← close_ok (t := x.record.intent.id) (gs := fun r => releaseGuardsOf r x.record)
    (vs := fun p r => verifyGuards ctx p r.intent.source x.record.height (.cancel x.record)
      x.evidence) (next := fun f _ r => releasedReservation f r x.record) (u := u)]
  constructor
  · rintro ⟨_, _, ⟨h, rfl⟩, hr⟩; exact ⟨h, hr⟩
  · rintro ⟨h, hr⟩; exact ⟨(), w, ⟨h, rfl⟩, hr⟩

theorem cancelReservation_within (ctx : Ctx) (x : CancelProof) :
    (cancelReservation ctx x).Within Effects.tables :=
  .bind (.require _ _) fun _ => close_within (gs := fun r => releaseGuardsOf r x.record)
    (vs := fun p r => verifyGuards ctx p r.intent.source x.record.height (.cancel x.record)
      x.evidence) (next := fun f _ r => releasedReservation f r x.record)

/-- A reservation is released only by the source's certified cancellation of the same intent, and
only before import. -/
theorem cancelReservation_authority {ctx : Ctx} {x : CancelProof} {w w' : World State}
    (h : (cancelReservation ctx x).run w = .ok ((), w')) :
    ∃ r, w.fam.row x.record.intent.id = some r ∧ r.role = .destination ∧
      r.intent = x.record.intent ∧ r.exported = none ∧
      ctx.certifies r.intent.source x.evidence (.cancel x.record) = true := by
  obtain ⟨_, r, p, f, hr, hg, _, hv, _⟩ := cancelReservation_ok.1 h
  simp only [releaseGuardsOf, passed_cons, Bool.and_eq_true, beq_iff_eq,
    Option.isNone_iff_eq_none] at hg
  exact ⟨r, hr, hg.1.2, hg.2.1.1.1, hg.2.1.1.2, (verifyGuards_sound hv).2.2.2.1⟩

theorem cancelReservation_inert {ctx : Ctx} {x : CancelProof} {w w' : World State}
    (h : (cancelReservation ctx x).run w = .ok ((), w')) : w'.fam.parts = w.fam.parts := by
  obtain ⟨_, r, p, f, _, _, _, _, hc, rfl⟩ := cancelReservation_ok.1 h
  unfold releasedReservation at hc
  split at hc
  · split at hc <;> cases hc; rfl
  · split at hc <;> cases hc; rfl

isi "iroha.game_partition.cancel_import_reservation.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition/captured.rs::impl Execute for CancelReservedGameUnitImportV1"]
  model := cancelReservation
  characterization := [cancelReservation_ok]
  effects := [cancelReservation_within]
  authority := [cancelReservation_authority]
  invariant := [cancelReservation_inert]

end Iroha.Isi.Game.Partition
