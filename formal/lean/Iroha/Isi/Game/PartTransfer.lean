import Iroha.Isi.Game.PartPlain

/-! `export_candidate`, `check_import`, `insert_import` and the plain transfer instructions, which
only exist while the reserved-transfer service is not selected. -/

namespace Iroha.Isi.Game.Partition

/-- The exported unit carries the next sequence. -/
def departing (u : GameUnit) : GameUnit := { u with seq := u.seq + 1 }

def exportOf (p : Part) (u : GameUnit) (dst height : Nat) : Export :=
  ⟨p.world, p.inst, dst, p.kernel, departing u, height⟩

/-- `export_candidate`: irreversible removal and permanent receipt. -/
def exportCandidate (p : Part) (id dst : Nat) (owner : AccountId) (height : Nat) :
    Option (Part × Export) :=
  if (p.peer? dst).isSome = true ∧ p.exports.length < maxReceipts ∧ height ≠ 0 then
    (p.unit? id).bind fun u =>
      if u.owner = owner ∧ u.seq + 1 ≤ u64Max then
        (setWatermark { p with units := p.units.filter fun x => x.id != id } id (u.seq + 1)).bind
          fun q =>
            let r : Part := { q with exports := q.exports ++ [exportOf p u dst height] }
            if r.valid then some (r, exportOf p u dst height) else none
      else none
  else none

theorem exportCandidate_eq {p q : Part} {id dst height : Nat} {owner : AccountId} {e : Export}
    (h : exportCandidate p id dst owner height = some (q, e)) :
    ∃ u r, p.unit? id = some u ∧ u.owner = owner ∧ (p.peer? dst).isSome = true ∧
      p.exports.length < maxReceipts ∧ height ≠ 0 ∧ e = exportOf p u dst height ∧
      setWatermark { p with units := p.units.filter fun x => x.id != id } id (u.seq + 1) = some r ∧
      q = { r with exports := r.exports ++ [e] } ∧ q.valid = true := by
  unfold exportCandidate at h
  split at h
  · rename_i hc
    simp only [Option.bind_eq_some_iff] at h
    obtain ⟨u, hu, h⟩ := h
    split at h
    · rename_i ho
      simp only [Option.bind_eq_some_iff] at h
      obtain ⟨r, hr, h⟩ := h
      split at h
      · rename_i hv
        simp only [Option.some.injEq, Prod.mk.injEq] at h
        obtain ⟨rfl, rfl⟩ := h
        exact ⟨u, r, hu, ho.1, hc.1, hc.2.1, hc.2.2, rfl, hr, rfl, hv⟩
      · cases h
    · cases h
  · cases h

/-! ## Plain export -/

structure ExportArgs where
  world : Nat
  unit : Nat
  destination : Nat
  deriving DecidableEq

/-- The plain export stores the validated candidate without a second capacity check. -/
def exportedState (f : State) (q : Part) (e : Export) : State :=
  { storePart f q with written := f.written ++ [.plain e] }

def exportUnit (ctx : Ctx) (who : AccountId) (a : ExportArgs) : Prog State Unit := do
  let w ← view
  require (!w.fam.captured) .policy
  let p ← expect (w.fam.parts a.world) .notFound
  let x ← expect (exportCandidate p a.unit a.destination who ctx.height) .policy
  setFam (exportedState w.fam x.1 x.2)

theorem exportUnit_ok {ctx : Ctx} {who : AccountId} {a : ExportArgs} {w w' : World State} {u : Unit} :
    (exportUnit ctx who a).run w = .ok (u, w') ↔
      w.fam.captured = false ∧ ∃ p q e, w.fam.parts a.world = some p ∧
        exportCandidate p a.unit a.destination who ctx.height = some (q, e) ∧
        w' = { w with fam := exportedState w.fam q e } := by
  simp only [exportUnit, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, setFam_ok_iff,
    Bool.not_eq_true']
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, p, _, ⟨h2, rfl⟩, x, _, ⟨h3, rfl⟩, rfl⟩
    exact ⟨h1, p, x.1, x.2, h2, h3, rfl⟩
  · rintro ⟨h1, p, q, e, h2, h3, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, p, w, ⟨h2, rfl⟩, (q, e), w, ⟨h3, rfl⟩, rfl⟩

theorem exportUnit_within (ctx : Ctx) (who : AccountId) (a : ExportArgs) :
    (exportUnit ctx who a).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .setFam rfl _

/-- Only the unit's owner exports it, to a registered foreign root. -/
theorem exportUnit_authority {ctx : Ctx} {who : AccountId} {a : ExportArgs} {w w' : World State}
    (h : (exportUnit ctx who a).run w = .ok ((), w')) :
    ∃ p u, w.fam.parts a.world = some p ∧ p.unit? a.unit = some u ∧ u.owner = who ∧
      (p.peer? a.destination).isSome = true := by
  obtain ⟨_, p, q, e, hp, hx, _⟩ := exportUnit_ok.1 h
  obtain ⟨u, r, hu, ho, hd, _⟩ := exportCandidate_eq hx
  exact ⟨p, u, hp, hu, ho, hd⟩

/-- Removal and receipt are one write: the receipt is certified and the unit is no longer stored. -/
theorem exportUnit_removes {ctx : Ctx} {who : AccountId} {a : ExportArgs} {w w' : World State}
    (h : (exportUnit ctx who a).run w = .ok ((), w')) :
    ∃ p q e, w.fam.parts a.world = some p ∧ w'.fam.parts q.world = some q ∧
      q.unit? a.unit = none ∧ e ∈ q.exports ∧ Record.plain e ∈ w'.fam.written ∧
      q.valid = true := by
  obtain ⟨_, p, q, e, hp, hx, rfl⟩ := exportUnit_ok.1 h
  obtain ⟨u, r, _, _, _, _, _, he, hr, rfl, hv⟩ := exportCandidate_eq hx
  refine ⟨p, _, e, hp, by simp [exportedState, storePart], ?_, by simp, by simp [exportedState], hv⟩
  have : r.units = p.units.filter fun x => x.id != a.unit := by
    unfold setWatermark at hr
    split at hr
    · simp only [Option.some.injEq] at hr; subst hr; rfl
    · split at hr
      · simp only [Option.some.injEq] at hr; subst hr; rfl
      · cases hr
  unfold Part.unit?
  simp only [this]
  simp [List.find?_eq_none]

isi "iroha.game_partition.export.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition.rs::impl Execute for ExportGameUnitV1",
    "crates/iroha_core/src/smartcontracts/isi/game_partition.rs::fn export_candidate"]
  model := exportUnit
  characterization := [exportUnit_ok]
  effects := [exportUnit_within]
  authority := [exportUnit_authority]
  invariant := [exportUnit_removes]

/-! ## Plain import -/

structure ImportProof where
  record : Export
  evidence : Evidence
  deriving DecidableEq

/-- The identity, finality and inclusion checks of `check_import`. -/
def importGuards (ctx : Ctx) (p : Part) (x : ImportProof) : Guards :=
  let e := x.record
  [ (e.world == p.world && e.destination == p.inst && e.source != p.inst && e.kernel == p.kernel &&
      e.unit.seq != 0 && decide (e.unit.work ≤ maxWork), .policy),
    ((p.peer? e.source).isSome, .notFound),
    (x.evidence.bounded, .malformed),
    (ctx.certifies e.source x.evidence (.plain e) && x.evidence.height == e.height, .verification) ]

/-- Replay, duplicate and capacity rejections for a receipt that is not retained yet. -/
def importFresh (p : Part) (e : Export) : Bool :=
  decide (p.imported.length < maxReceipts) && decide (p.units.length < maxUnits) &&
  (p.unit? e.unit.id).isNone &&
  (p.seq? e.unit.id).all (fun s => decide (s < e.unit.seq)) &&
  (decide (p.known.length < maxReceipts) || (p.seq? e.unit.id).isSome)

/-- `insert_import`. -/
def insertImport (p : Part) (e : Export) : Option Part :=
  if (p.unit? e.unit.id).isSome then none
  else (setWatermark p e.unit.id e.unit.seq).bind fun q =>
    let r : Part := { q with
      units := insertUnit e.unit q.units
      imported := q.imported ++ [e.receipt] }
    if r.valid then some r else none

/-- An exactly retained receipt is accepted again without effect. -/
def imported (f : State) (p : Part) (e : Export) : Option (Option Part) :=
  if p.imported.contains e.receipt then some none
  else if importFresh p e then
    (insertImport p e).bind fun q =>
      if q.valid && capacityOk f q none then some (some q) else none
  else none

def importUnit (ctx : Ctx) (x : ImportProof) : Prog State Unit := do
  let w ← view
  require (!w.fam.captured) .policy
  let p ← expect (w.fam.parts x.record.world) .notFound
  checkAll (importGuards ctx p x)
  let o ← expect (imported w.fam p x.record) .policy
  setFam (o.elim w.fam (storePart w.fam))

theorem importUnit_ok {ctx : Ctx} {x : ImportProof} {w w' : World State} {u : Unit} :
    (importUnit ctx x).run w = .ok (u, w') ↔
      w.fam.captured = false ∧ ∃ p o, w.fam.parts x.record.world = some p ∧
        Passed (importGuards ctx p x) ∧ imported w.fam p x.record = some o ∧
        w' = { w with fam := o.elim w.fam (storePart w.fam) } := by
  simp only [importUnit, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, setFam_ok_iff,
    checkAll_ok, Bool.not_eq_true']
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, p, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, o, _, ⟨h4, rfl⟩,
      rfl⟩
    exact ⟨h1, p, o, h2, h3, h4, rfl⟩
  · rintro ⟨h1, p, o, h2, h3, h4, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, p, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, o, w,
      ⟨h4, rfl⟩, rfl⟩

theorem importUnit_within (ctx : Ctx) (x : ImportProof) :
    (importUnit ctx x).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ => .setFam rfl _

/-- Authority is the source root's finality alone: a registered peer certified this exact export at
its recorded height. The submitter is not consulted. -/
theorem importUnit_authority {ctx : Ctx} {x : ImportProof} {w w' : World State}
    (h : (importUnit ctx x).run w = .ok ((), w')) :
    ∃ p, w.fam.parts x.record.world = some p ∧ x.record.destination = p.inst ∧
      x.record.source ≠ p.inst ∧ (p.peer? x.record.source).isSome = true ∧
      ctx.certifies x.record.source x.evidence (.plain x.record) = true := by
  obtain ⟨_, p, o, hp, hg, _⟩ := importUnit_ok.1 h
  simp only [importGuards, passed_cons, Bool.and_eq_true, beq_iff_eq, bne_iff_ne] at hg
  exact ⟨p, hp, hg.1.1.1.1.1.2, hg.1.1.1.1.2, hg.2.1, hg.2.2.2.1.1⟩

/-- An import either leaves the state alone or admits a strictly newer sequence of an absent unit. -/
theorem imported_fresh {f : State} {p q : Part} {e : Export}
    (h : imported f p e = some (some q)) :
    p.unit? e.unit.id = none ∧ (∀ s, p.seq? e.unit.id = some s → s < e.unit.seq) ∧
      e.receipt ∉ p.imported ∧ insertImport p e = some q ∧ q.valid = true := by
  unfold imported at h
  split at h
  · cases h
  · rename_i hc
    split at h
    · rename_i hf
      simp only [importFresh, Bool.and_eq_true, Option.isNone_iff_eq_none, decide_eq_true_eq] at hf
      simp only [Option.bind_eq_some_iff] at h
      obtain ⟨r, hr, h⟩ := h
      split at h
      · rename_i hv
        simp only [Option.some.injEq] at h
        subst h
        refine ⟨hf.1.1.2, fun s hs => ?_, by simpa using hc, hr, by simpa using (Bool.and_eq_true _ _ ▸ hv).1⟩
        have := hf.1.2
        simpa [hs] using this
      · cases h
    · cases h

/-- A receipt is consumed once: repeating the same import leaves the state unchanged. -/
theorem importUnit_replay {ctx : Ctx} {x : ImportProof} {w w₂ : World State} {p : Part}
    (hp : w.fam.parts x.record.world = some p) (hr : x.record.receipt ∈ p.imported)
    (h : (importUnit ctx x).run w = .ok ((), w₂)) : w₂ = w := by
  obtain ⟨_, p', o, hp', _, ho, rfl⟩ := importUnit_ok.1 h
  rw [hp] at hp'; cases hp'
  unfold imported at ho
  rw [if_pos (by simpa using hr)] at ho
  cases ho; rfl

isi "iroha.game_partition.import.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition.rs::impl Execute for ImportGameUnitV1",
    "crates/iroha_core/src/smartcontracts/isi/game_partition.rs::fn check_import",
    "crates/iroha_core/src/smartcontracts/isi/game_partition.rs::fn insert_import"]
  model := importUnit
  characterization := [importUnit_ok]
  effects := [importUnit_within]
  authority := [importUnit_authority]
  invariant := [importUnit_replay]

end Iroha.Isi.Game.Partition
