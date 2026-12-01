import Iroha.Isi.Game.PartRequest

/-! The irreversible half of the reserved transfer: `ExportReservedGameUnitV1` at the source and
`ImportReservedGameUnitV1` at the destination. -/

namespace Iroha.Isi.Game.Partition

/-- `native_game_capture::guard`: the row is live under its original completion graph. -/
def liveGuard (f : State) (r : Row) : Bool :=
  r.valid && r.capture.any (fun c => f.captureLive r.role c)

/-- `validate_partition`. -/
def partOk (f : State) (p : Part) (completing : Transfer) : Bool :=
  p.valid && capacityOk f p (some completing)

/-- Partition, row and witness of a completed custody change. -/
def commitTransfer (f : State) (p : Part) (r : Row) (ws : List Record) : State :=
  storeRow (storePart f p) r ws

/-! ## Reserved export -/

structure ReservationProof where
  record : Reservation
  evidence : Evidence
  deriving DecidableEq

def exportedRow (r : Row) (x : Reservation) (e : Export) : Row :=
  { r with reservation := some x, exported := some ⟨x, e⟩ }

/-- The successor, or the unchanged state for a repeated identical reservation. -/
def exportedReserved (ctx : Ctx) (f : State) (p : Part) (r : Row) (x : Reservation) : Option State :=
  if r.exported.isSome then (if r.reservation = some x then some f else none)
  else if liveGuard f r = true then
    (exportCandidate p r.intent.unit.id r.intent.destination r.intent.unit.owner ctx.height).bind
      fun o =>
        if decide (2 ≤ ctx.height) && o.2.unit == r.intent.unit && o.2.source == r.intent.source &&
            o.2.kernel == r.intent.kernel && (Exported.mk x o.2).valid &&
            partOk f o.1 r.intent.id && (exportedRow r x o.2).valid then
          some (commitTransfer f o.1 (exportedRow r x o.2) [.exported ⟨x, o.2⟩])
        else none
  else none

def exportReservedGuards (r : Row) (x : Reservation) : Guards :=
  [ (r.valid && r.role == .source, .policy),
    (x.intent == r.intent && r.cancel.isNone, .policy) ]

def exportReserved (ctx : Ctx) (x : ReservationProof) : Prog State Unit := do
  let w ← view
  require x.record.valid .malformed
  let r ← expect (w.fam.row x.record.intent.id) .notFound
  checkAll (exportReservedGuards r x.record)
  let p ← expect (w.fam.parts r.intent.world) .notFound
  checkAll (verifyGuards ctx p r.intent.destination x.record.height (.reservation x.record)
    x.evidence)
  let f ← expect (exportedReserved ctx w.fam p r x.record) .policy
  setFam f

theorem exportReserved_ok {ctx : Ctx} {x : ReservationProof} {w w' : World State} {u : Unit} :
    (exportReserved ctx x).run w = .ok (u, w') ↔
      x.record.valid = true ∧ ∃ r p f, w.fam.row x.record.intent.id = some r ∧
        Passed (exportReservedGuards r x.record) ∧ w.fam.parts r.intent.world = some p ∧
        Passed (verifyGuards ctx p r.intent.destination x.record.height (.reservation x.record)
          x.evidence) ∧
        exportedReserved ctx w.fam p r x.record = some f ∧ w' = { w with fam := f } := by
  simp only [exportReserved, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff,
    setFam_ok_iff, checkAll_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, r, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, p, _, ⟨h4, rfl⟩,
      _, _, ⟨h5, rfl⟩, f, _, ⟨h6, rfl⟩, rfl⟩
    exact ⟨h1, r, p, f, h2, h3, h4, h5, h6, rfl⟩
  · rintro ⟨h1, r, p, f, h2, h3, h4, h5, h6, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, r, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, p, w, ⟨h4, rfl⟩,
      (), w, ⟨h5, rfl⟩, f, w, ⟨h6, rfl⟩, rfl⟩

theorem exportReserved_within (ctx : Ctx) (x : ReservationProof) :
    (exportReserved ctx x).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ => .bind (checkAll_within _)
      fun _ => .bind (.expect _ _) fun _ => .setFam rfl _

/-- No unit leaves the source without the owner's live request and the destination's certified
reservation of exactly that intent. -/
theorem exportReserved_authority {ctx : Ctx} {x : ReservationProof} {w w' : World State}
    (h : (exportReserved ctx x).run w = .ok ((), w')) :
    ∃ r, w.fam.row x.record.intent.id = some r ∧ r.role = .source ∧ r.intent = x.record.intent ∧
      r.cancel = none ∧
      ctx.certifies r.intent.destination x.evidence (.reservation x.record) = true := by
  obtain ⟨_, r, p, f, hr, hg, _, hv, _⟩ := exportReserved_ok.1 h
  simp only [exportReservedGuards, passed_cons, Bool.and_eq_true, beq_iff_eq,
    Option.isNone_iff_eq_none] at hg
  exact ⟨r, hr, hg.1.2, hg.2.1.1.symm, hg.2.1.2, (verifyGuards_sound hv).2.2.2.1⟩

/-- Exact effect of a first export: removal, permanent receipt and row in one write. -/
theorem exportedReserved_first {ctx : Ctx} {f g : State} {p : Part} {r : Row} {x : Reservation}
    (h : exportedReserved ctx f p r x = some g) (hn : r.exported = none) :
    ∃ q e, exportCandidate p r.intent.unit.id r.intent.destination r.intent.unit.owner ctx.height =
        some (q, e) ∧ e.unit = r.intent.unit ∧ liveGuard f r = true ∧
      g = commitTransfer f q (exportedRow r x e) [.exported ⟨x, e⟩] := by
  unfold exportedReserved at h
  simp only [hn, Option.isSome_none, Bool.false_eq_true, if_false] at h
  split at h
  · rename_i hl
    simp only [Option.bind_eq_some_iff] at h
    obtain ⟨⟨q, e⟩, hx, h⟩ := h
    split at h
    · rename_i hc
      simp only [Option.some.injEq] at h
      simp only [Bool.and_eq_true, beq_iff_eq] at hc
      exact ⟨q, e, hx, hc.1.1.1.1.1.2, hl, h.symm⟩
    · cases h
  · cases h

/-- A second delivery of the accepted reservation changes nothing, another one is refused. -/
theorem exportReserved_replay {ctx : Ctx} {x : ReservationProof} {w w' : World State} {r : Row}
    (hr : w.fam.row x.record.intent.id = some r) (he : r.exported.isSome = true)
    (h : (exportReserved ctx x).run w = .ok ((), w')) : w' = w ∧ r.reservation = some x.record := by
  obtain ⟨_, r', p, f, hr', _, _, _, hx, rfl⟩ := exportReserved_ok.1 h
  rw [hr] at hr'; cases hr'
  unfold exportedReserved at hx
  rw [if_pos he] at hx
  split at hx
  · cases hx; exact ⟨rfl, by assumption⟩
  · cases hx

isi "iroha.game_partition.export_reserved.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition/captured.rs::impl Execute for ExportReservedGameUnitV1",
    "crates/iroha_core/src/runtime/native_game_capture.rs::pub(crate) fn guard(tx"]
  model := exportReserved
  characterization := [exportReserved_ok]
  effects := [exportReserved_within]
  authority := [exportReserved_authority]
  invariant := [exportReserved_replay]

/-! ## Reserved import -/

structure ExportedProof where
  record : Exported
  evidence : Evidence
  deriving DecidableEq

def importedRow (r : Row) (e : Exported) (height : Nat) : Row :=
  { r with exported := some e, ack := some ⟨r.intent.id, e, height⟩, capture := none }

def importedReserved (ctx : Ctx) (f : State) (p : Part) (r : Row) (e : Exported) : Option State :=
  if r.ack.isSome then (if r.exported = some e then some f else none)
  else if liveGuard f r = true ∧ p.imported.contains e.exported.receipt = false then
    (insertImport p e.exported).bind fun q =>
      if partOk f q r.intent.id && decide (2 ≤ ctx.height) &&
          (importedRow r e ctx.height).valid then
        some (commitTransfer f q (importedRow r e ctx.height) [.ack ⟨r.intent.id, e, ctx.height⟩])
      else none
  else none

def importReservedGuards (r : Row) (e : Exported) : Guards :=
  [ (r.valid && r.role == .destination, .policy),
    (r.reservation == some e.reservation && r.cancel.isNone, .policy) ]

def importReserved (ctx : Ctx) (x : ExportedProof) : Prog State Unit := do
  let w ← view
  require x.record.valid .malformed
  let r ← expect (w.fam.row x.record.reservation.intent.id) .notFound
  checkAll (importReservedGuards r x.record)
  let p ← expect (w.fam.parts r.intent.world) .notFound
  checkAll (verifyGuards ctx p r.intent.source x.record.exported.height (.exported x.record)
    x.evidence)
  let f ← expect (importedReserved ctx w.fam p r x.record) .policy
  setFam f

theorem importReserved_ok {ctx : Ctx} {x : ExportedProof} {w w' : World State} {u : Unit} :
    (importReserved ctx x).run w = .ok (u, w') ↔
      x.record.valid = true ∧ ∃ r p f, w.fam.row x.record.reservation.intent.id = some r ∧
        Passed (importReservedGuards r x.record) ∧ w.fam.parts r.intent.world = some p ∧
        Passed (verifyGuards ctx p r.intent.source x.record.exported.height (.exported x.record)
          x.evidence) ∧
        importedReserved ctx w.fam p r x.record = some f ∧ w' = { w with fam := f } := by
  simp only [importReserved, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff,
    setFam_ok_iff, checkAll_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, r, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, p, _, ⟨h4, rfl⟩,
      _, _, ⟨h5, rfl⟩, f, _, ⟨h6, rfl⟩, rfl⟩
    exact ⟨h1, r, p, f, h2, h3, h4, h5, h6, rfl⟩
  · rintro ⟨h1, r, p, f, h2, h3, h4, h5, h6, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, r, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, p, w, ⟨h4, rfl⟩,
      (), w, ⟨h5, rfl⟩, f, w, ⟨h6, rfl⟩, rfl⟩

theorem importReserved_within (ctx : Ctx) (x : ExportedProof) :
    (importReserved ctx x).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ => .bind (checkAll_within _)
      fun _ => .bind (.expect _ _) fun _ => .setFam rfl _

/-- Import needs this root's own live reservation and the source's certified removal of the unit. -/
theorem importReserved_authority {ctx : Ctx} {x : ExportedProof} {w w' : World State}
    (h : (importReserved ctx x).run w = .ok ((), w')) :
    ∃ r, w.fam.row x.record.reservation.intent.id = some r ∧ r.role = .destination ∧
      r.reservation = some x.record.reservation ∧ r.cancel = none ∧
      ctx.certifies r.intent.source x.evidence (.exported x.record) = true := by
  obtain ⟨_, r, p, f, hr, hg, _, hv, _⟩ := importReserved_ok.1 h
  simp only [importReservedGuards, passed_cons, Bool.and_eq_true, beq_iff_eq,
    Option.isNone_iff_eq_none] at hg
  exact ⟨r, hr, hg.1.2, hg.2.1.1, hg.2.1.2, (verifyGuards_sound hv).2.2.2.1⟩

theorem importedReserved_first {ctx : Ctx} {f g : State} {p : Part} {r : Row} {e : Exported}
    (h : importedReserved ctx f p r e = some g) (hn : r.ack = none) :
    ∃ q, insertImport p e.exported = some q ∧ liveGuard f r = true ∧
      e.exported.receipt ∉ p.imported ∧
      g = commitTransfer f q (importedRow r e ctx.height) [.ack ⟨r.intent.id, e, ctx.height⟩] := by
  unfold importedReserved at h
  simp only [hn, Option.isSome_none, Bool.false_eq_true, if_false] at h
  split at h
  · rename_i hl
    simp only [Option.bind_eq_some_iff] at h
    obtain ⟨q, hq, h⟩ := h
    split at h
    · simp only [Option.some.injEq] at h
      exact ⟨q, hq, hl.1, by simpa using hl.2, h.symm⟩
    · cases h
  · cases h

/-- A completed import is repeated without effect, and another export of it is refused. -/
theorem importReserved_replay {ctx : Ctx} {x : ExportedProof} {w w' : World State} {r : Row}
    (hr : w.fam.row x.record.reservation.intent.id = some r) (he : r.ack.isSome = true)
    (h : (importReserved ctx x).run w = .ok ((), w')) : w' = w ∧ r.exported = some x.record := by
  obtain ⟨_, r', p, f, hr', _, _, _, hx, rfl⟩ := importReserved_ok.1 h
  rw [hr] at hr'; cases hr'
  unfold importedReserved at hx
  rw [if_pos he] at hx
  split at hx
  · cases hx; exact ⟨rfl, by assumption⟩
  · cases hx

isi "iroha.game_partition.import_reserved.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition/captured.rs::impl Execute for ImportReservedGameUnitV1"]
  model := importReserved
  characterization := [importReserved_ok]
  effects := [importReserved_within]
  authority := [importReserved_authority]
  invariant := [importReserved_replay]

end Iroha.Isi.Game.Partition
