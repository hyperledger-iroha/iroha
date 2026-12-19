import Iroha.Isi.Game.PartTransfer

/-! The opening half of the reserved transfer: `RequestGameUnitExportV1` (source lock) and
`ReserveGameUnitImportV1` (destination capacity). -/

namespace Iroha.Isi.Game.Partition

/-- `verify`: exact registered peer finality and ordinary-write inclusion of one record. -/
def verifyGuards (ctx : Ctx) (p : Part) (peer height : Nat) (r : Record) (v : Evidence) : Guards :=
  [ (decide (2 ≤ height) && peer != p.inst && v.bounded, .policy),
    ((p.peer? peer).isSome, .notFound),
    (ctx.certifies peer v r && v.height == height, .verification) ]

theorem verifyGuards_sound {ctx : Ctx} {p : Part} {peer height : Nat} {r : Record} {v : Evidence}
    (h : Passed (verifyGuards ctx p peer height r v)) :
    2 ≤ height ∧ peer ≠ p.inst ∧ (p.peer? peer).isSome = true ∧ ctx.certifies peer v r = true ∧
      v.height = height := by
  simp only [verifyGuards, passed_cons, Bool.and_eq_true, decide_eq_true_eq, bne_iff_ne,
    beq_iff_eq] at h
  exact ⟨h.1.1.1, h.1.1.2, h.2.1, h.2.2.1.1, h.2.2.1.2⟩

/-- Rows of a world: terminal rows are never removed. -/
def rowsOf (f : State) (w : Nat) : Nat := (f.rows.filter fun r => r.intent.world == w).length

def room (f : State) (w : Nat) : Bool := decide (rowsOf f w < maxReceipts)

/-- Store a row and publish its witness records. -/
def storeRow (f : State) (r : Row) (ws : List Record) : State :=
  { f with rows := putRow f.rows r, written := f.written ++ ws }

/-! ## Source request -/

structure RequestArgs where
  world : Nat
  unit : Nat
  destination : Nat
  nonce : Nat
  deriving DecidableEq

def intentOf (p : Part) (u : GameUnit) (a : RequestArgs) (height : Nat) : Intent :=
  ⟨a.world, p.inst, a.destination, p.kernel, departing u, a.nonce, height⟩

def requestRow (p : Part) (u : GameUnit) (a : RequestArgs) (height capture : Nat) : Row :=
  ⟨.source, intentOf p u a height, none, none, none, none, some capture⟩

def requestGuards (ctx : Ctx) (f : State) (p : Part) (u : GameUnit) (who : AccountId)
    (a : RequestArgs) : Guards :=
  [ (u.owner == who, .unauthorized),
    (a.destination != p.inst && (p.peer? a.destination).isSome, .notFound),
    (decide (u.seq + 1 ≤ u64Max), .arithmetic),
    (decide (2 ≤ ctx.height), .policy),
    ((intentOf p u a ctx.height).valid, .malformed),
    ((f.row (intentOf p u a ctx.height).id).isNone, .alreadyExists),
    (room f a.world, .policy),
    (decide (p.exports.length + (requestsOut f a.world none).length < maxReceipts), .policy) ]

def request (ctx : Ctx) (who : AccountId) (a : RequestArgs) : Prog State Unit := do
  let w ← view
  require w.fam.captured .policy
  let c ← expect (w.fam.captureFor .source) .policy
  let p ← expect (w.fam.parts a.world) .notFound
  require (unlocked w.fam a.world a.unit) .policy
  let u ← expect (p.unit? a.unit) .notFound
  checkAll (requestGuards ctx w.fam p u who a)
  require (requestRow p u a ctx.height c).valid .policy
  setFam (storeRow w.fam (requestRow p u a ctx.height c) [.intent (intentOf p u a ctx.height)])

theorem request_ok {ctx : Ctx} {who : AccountId} {a : RequestArgs} {w w' : World State} {x : Unit} :
    (request ctx who a).run w = .ok (x, w') ↔
      w.fam.captured = true ∧ ∃ c p u, w.fam.captureFor .source = some c ∧
        w.fam.parts a.world = some p ∧ unlocked w.fam a.world a.unit = true ∧
        p.unit? a.unit = some u ∧ Passed (requestGuards ctx w.fam p u who a) ∧
        (requestRow p u a ctx.height c).valid = true ∧
        w' = { w with
          fam := storeRow w.fam (requestRow p u a ctx.height c)
            [.intent (intentOf p u a ctx.height)] } := by
  simp only [request, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, setFam_ok_iff,
    checkAll_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, c, _, ⟨h2, rfl⟩, p, _, ⟨h3, rfl⟩, _, _, ⟨h4, rfl⟩,
      u, _, ⟨h5, rfl⟩, _, _, ⟨h6, rfl⟩, _, _, ⟨h7, rfl⟩, rfl⟩
    exact ⟨h1, c, p, u, h2, h3, h4, h5, h6, h7, rfl⟩
  · rintro ⟨h1, c, p, u, h2, h3, h4, h5, h6, h7, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, c, w, ⟨h2, rfl⟩, p, w, ⟨h3, rfl⟩, (), w, ⟨h4, rfl⟩,
      u, w, ⟨h5, rfl⟩, (), w, ⟨h6, rfl⟩, (), w, ⟨h7, rfl⟩, rfl⟩

theorem request_within (ctx : Ctx) (who : AccountId) (a : RequestArgs) :
    (request ctx who a).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
      .bind (checkAll_within _) fun _ => .bind (.require _ _) fun _ => .setFam rfl _

/-- Only the owner locks its own unit, once, for a registered foreign root. -/
theorem request_authority {ctx : Ctx} {who : AccountId} {a : RequestArgs} {w w' : World State}
    (h : (request ctx who a).run w = .ok ((), w')) :
    ∃ p u, w.fam.parts a.world = some p ∧ p.unit? a.unit = some u ∧ u.owner = who ∧
      unlocked w.fam a.world a.unit = true ∧ a.destination ≠ p.inst ∧
      (p.peer? a.destination).isSome = true := by
  obtain ⟨_, c, p, u, _, hp, hl, hu, hg, _⟩ := request_ok.1 h
  simp only [requestGuards, passed_cons, Bool.and_eq_true, beq_iff_eq, bne_iff_ne] at hg
  exact ⟨p, u, hp, hu, hg.1, hl, hg.2.1.1, hg.2.1.2⟩

theorem putRow_new {rs : List Row} {r : Row} (h : (rs.find? fun x => x.intent.id == r.intent.id) = none) :
    putRow rs r = rs ++ [r] := by
  unfold putRow
  rw [if_neg]
  simpa [List.find?_eq_none] using h

/-- The unit stays where it is, locked until export or cancellation. -/
theorem request_locks {ctx : Ctx} {who : AccountId} {a : RequestArgs} {w w' : World State}
    (h : (request ctx who a).run w = .ok ((), w')) :
    w'.fam.parts = w.fam.parts ∧ unlocked w'.fam a.world a.unit = false := by
  obtain ⟨_, c, p, u, _, hp, hl, hu, hg, hv, rfl⟩ := request_ok.1 h
  refine ⟨rfl, ?_⟩
  simp only [requestGuards, passed_cons, Option.isNone_iff_eq_none] at hg
  have hn : w.fam.row (intentOf p u a ctx.height).id = none := hg.2.2.2.2.2.1
  have hid : u.id = a.unit := by
    have := List.find?_some hu
    simpa using this
  unfold unlocked storeRow
  simp only
  rw [putRow_new (by exact hn)]
  simp [requestRow, intentOf, departing, hid]

isi "iroha.game_partition.request_export.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition/captured.rs::impl Execute for RequestGameUnitExportV1",
    "crates/iroha_core/src/runtime/native_game_capture.rs::pub(crate) fn prepare(",
    "crates/iroha_core/src/runtime/native_game_capture.rs::pub(crate) fn ensure_unlocked"]
  model := request
  characterization := [request_ok]
  effects := [request_within]
  authority := [request_authority]
  invariant := [request_locks]

/-! ## Destination reservation -/

structure IntentProof where
  record : Intent
  evidence : Evidence
  deriving DecidableEq

def reserveRow (i : Intent) (height capture : Nat) : Row :=
  ⟨.destination, i, some ⟨i, height⟩, none, none, none, some capture⟩

/-- Conflicts and capacity of a new reservation. -/
def reserveFresh (ctx : Ctx) (f : State) (p : Part) (i : Intent) : Guards :=
  let pend := pendingIn f i.world none
  [ (room f i.world, .policy),
    ((p.unit? i.unit.id).isNone && (p.seq? i.unit.id).all (fun s => decide (s < i.unit.seq)) &&
      !pend.any (fun r => r.intent.unit.id == i.unit.id), .alreadyExists),
    (decide (p.units.length + pend.length < maxUnits) &&
      decide (p.imported.length + pend.length < maxReceipts) &&
      decide (p.known.length + unknownTo p pend + (if (p.seq? i.unit.id).isSome then 0 else 1)
        ≤ maxReceipts), .policy),
    (decide (2 ≤ ctx.height), .policy) ]

/-- An identical retained destination row is accepted again; any other collision is refused. -/
def reserved (ctx : Ctx) (f : State) (p : Part) (i : Intent) (c : Nat) : Option State :=
  match f.row i.id with
  | some r => if r.role = .destination ∧ r.intent = i then some f else none
  | none =>
    if (reserveFresh ctx f p i).all (·.1) = true ∧ (reserveRow i ctx.height c).valid = true then
      some (storeRow f (reserveRow i ctx.height c) [.reservation ⟨i, ctx.height⟩])
    else none

def reserve (ctx : Ctx) (x : IntentProof) : Prog State Unit := do
  let w ← view
  require w.fam.captured .policy
  let c ← expect (w.fam.captureFor .destination) .policy
  require x.record.valid .malformed
  let p ← expect (w.fam.parts x.record.world) .notFound
  require (x.record.destination == p.inst && x.record.kernel == p.kernel) .policy
  checkAll (verifyGuards ctx p x.record.source x.record.height (.intent x.record) x.evidence)
  let f ← expect (reserved ctx w.fam p x.record c) .policy
  setFam f

theorem reserve_ok {ctx : Ctx} {x : IntentProof} {w w' : World State} {u : Unit} :
    (reserve ctx x).run w = .ok (u, w') ↔
      w.fam.captured = true ∧ ∃ c p f, w.fam.captureFor .destination = some c ∧
        x.record.valid = true ∧ w.fam.parts x.record.world = some p ∧
        (x.record.destination = p.inst ∧ x.record.kernel = p.kernel) ∧
        Passed (verifyGuards ctx p x.record.source x.record.height (.intent x.record) x.evidence) ∧
        reserved ctx w.fam p x.record c = some f ∧ w' = { w with fam := f } := by
  simp only [reserve, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, setFam_ok_iff,
    checkAll_ok, Bool.and_eq_true, beq_iff_eq]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, c, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, p, _, ⟨h4, rfl⟩,
      _, _, ⟨h5, rfl⟩, _, _, ⟨h6, rfl⟩, f, _, ⟨h7, rfl⟩, rfl⟩
    exact ⟨h1, c, p, f, h2, h3, h4, h5, h6, h7, rfl⟩
  · rintro ⟨h1, c, p, f, h2, h3, h4, h5, h6, h7, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, c, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, p, w, ⟨h4, rfl⟩,
      (), w, ⟨h5, rfl⟩, (), w, ⟨h6, rfl⟩, f, w, ⟨h7, rfl⟩, rfl⟩

theorem reserve_within (ctx : Ctx) (x : IntentProof) : (reserve ctx x).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ => .bind (.require _ _) fun _ =>
      .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ => .setFam rfl _

/-- A reservation rests on the source root's certified intent naming this root. -/
theorem reserve_authority {ctx : Ctx} {x : IntentProof} {w w' : World State}
    (h : (reserve ctx x).run w = .ok ((), w')) :
    ∃ p, w.fam.parts x.record.world = some p ∧ x.record.destination = p.inst ∧
      x.record.source ≠ p.inst ∧
      ctx.certifies x.record.source x.evidence (.intent x.record) = true := by
  obtain ⟨_, c, p, f, _, _, hp, hd, hg, _⟩ := reserve_ok.1 h
  have := verifyGuards_sound hg
  exact ⟨p, hp, hd.1, this.2.1, this.2.2.2.1⟩

/-- A reservation neither creates nor removes a unit, and repeating it changes nothing. -/
theorem reserve_inert {ctx : Ctx} {x : IntentProof} {w w' : World State}
    (h : (reserve ctx x).run w = .ok ((), w')) :
    w'.fam.parts = w.fam.parts ∧
    ((w.fam.row x.record.id).isSome = true → w' = w) := by
  obtain ⟨_, c, p, f, _, _, _, _, _, hr, rfl⟩ := reserve_ok.1 h
  unfold reserved at hr
  split at hr
  · rename_i r hrow
    split at hr
    · cases hr; exact ⟨rfl, fun _ => rfl⟩
    · cases hr
  · rename_i hrow
    split at hr
    · cases hr; exact ⟨rfl, fun hs => by simp [hrow] at hs⟩
    · cases hr

isi "iroha.game_partition.reserve_import.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition/captured.rs::impl Execute for ReserveGameUnitImportV1",
    "crates/iroha_core/src/smartcontracts/isi/game_partition/captured.rs::fn verify<"]
  model := reserve
  characterization := [reserve_ok]
  effects := [reserve_within]
  authority := [reserve_authority]
  invariant := [reserve_inert]

end Iroha.Isi.Game.Partition
