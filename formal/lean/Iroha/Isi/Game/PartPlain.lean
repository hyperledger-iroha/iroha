import Iroha.Isi.Game.PartTypes

/-! Partition installation, peers, seeding and the kernel step. -/

namespace Iroha.Isi.Game.Partition

/-- `write`: validated, within reserved capacity, stored. -/
def storePart (f : State) (p : Part) : State :=
  { f with
    parts := put f.parts p.world (some p)
    worlds := if f.worlds.contains p.world then f.worlds else f.worlds ++ [p.world] }

def writeGuards (f : State) (p : Part) : Guards :=
  [(p.valid, .policy), (capacityOk f p none, .policy)]

def writePart (p : Part) : Prog State Unit := do
  let w ← view
  checkAll (writeGuards w.fam p)
  setFam (storePart w.fam p)

theorem writePart_ok {p : Part} {w w' : World State} {u : Unit} :
    (writePart p).run w = .ok (u, w') ↔
      Passed (writeGuards w.fam p) ∧ w' = { w with fam := storePart w.fam p } := by
  isi_ok [writePart, checkAll_ok]

theorem writePart_within (p : Part) : (writePart p).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => .setFam rfl _

attribute [irreducible] writePart

/-- `require_governance`: the genesis carrier or the parameter permission. -/
def governs (ctx : Ctx) (a : Authz) (who : AccountId) : Bool :=
  ctx.genesis || a.holds who ⟨"CanSetParameters", []⟩

/-! ## Install -/

def newPart (ctx : Ctx) (who : AccountId) (world kernel : Nat) : Part :=
  ⟨world, ctx.inst, kernel, who, [], [], [], [], []⟩

def installGuards (ctx : Ctx) (w : World State) (who : AccountId) (world kernel : Nat) : Guards :=
  [ (governs ctx w.authz who, .unauthorized),
    (kernel == ctx.kernel, .policy),
    ((w.fam.parts world).isNone && decide (w.fam.worlds.length < maxWorlds), .alreadyExists),
    (ctx.globalRoot, .policy) ]

def install (ctx : Ctx) (who : AccountId) (world kernel : Nat) : Prog State Unit := do
  let w ← view
  checkAll (installGuards ctx w who world kernel)
  writePart (newPart ctx who world kernel)

theorem install_ok {ctx : Ctx} {who : AccountId} {world kernel : Nat} {w w' : World State}
    {u : Unit} :
    (install ctx who world kernel).run w = .ok (u, w') ↔
      Passed (installGuards ctx w who world kernel) ∧
      Passed (writeGuards w.fam (newPart ctx who world kernel)) ∧
      w' = { w with fam := storePart w.fam (newPart ctx who world kernel) } := by
  isi_ok [install, checkAll_ok, writePart_ok]

theorem install_within (ctx : Ctx) (who : AccountId) (world kernel : Nat) :
    (install ctx who world kernel).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => writePart_within _

theorem install_authority {ctx : Ctx} {who : AccountId} {world kernel : Nat} {w w' : World State}
    (h : (install ctx who world kernel).run w = .ok ((), w')) :
    (ctx.genesis = true ∨ w.authz.holds who ⟨"CanSetParameters", []⟩ = true) ∧
      w.fam.parts world = none ∧ w.fam.worlds.length < maxWorlds := by
  obtain ⟨hg, _⟩ := install_ok.1 h
  simp only [installGuards, passed_cons, governs, Bool.or_eq_true, Bool.and_eq_true,
    Option.isNone_iff_eq_none, decide_eq_true_eq] at hg
  exact ⟨hg.1, hg.2.2.1.1, hg.2.2.1.2⟩

isi "iroha.game_partition.install.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition.rs::impl Execute for InstallGamePartitionV1",
    "crates/iroha_core/src/smartcontracts/isi/game_partition.rs::fn require_governance",
    "crates/iroha_core/src/smartcontracts/isi/game_partition.rs::fn local_instance"]
  model := install
  characterization := [install_ok]
  effects := [install_within]
  authority := [install_authority]

/-! ## Peers -/

structure PeerArgs where
  world : Nat
  /-- The signed genesis and successor sources. -/
  source : Nat
  endpoints : Nat
  endpointsOk : Bool
  sourcesBounded : Bool
  deriving DecidableEq

def peerOf (a : PeerArgs) (t : Peer) : Peer := { t with endpoints := a.endpoints, endpointsOk := a.endpointsOk }

def withPeer (p : Part) (a : PeerArgs) (t : Peer) : Part := { p with peers := p.peers ++ [peerOf a t] }

def registerPeer (ctx : Ctx) (who : AccountId) (a : PeerArgs) : Prog State Unit := do
  let w ← view
  require (governs ctx w.authz who) .unauthorized
  let p ← expect (w.fam.parts a.world) .notFound
  checkAll [(decide (p.peers.length < maxPeers) && a.endpoints != 0 && decide (a.endpoints ≤ 4) &&
    a.endpointsOk && a.sourcesBounded, .policy)]
  let t ← expect (ctx.peer a.source) .verification
  checkAll [(t.inst != p.inst && !p.peers.any (fun q => q.inst == t.inst), .alreadyExists)]
  writePart (withPeer p a t)

theorem registerPeer_ok {ctx : Ctx} {who : AccountId} {a : PeerArgs} {w w' : World State} {u : Unit} :
    (registerPeer ctx who a).run w = .ok (u, w') ↔
      governs ctx w.authz who = true ∧ ∃ p t, w.fam.parts a.world = some p ∧
        (p.peers.length < maxPeers ∧ a.endpoints ≠ 0 ∧ a.endpoints ≤ 4 ∧ a.endpointsOk = true ∧
          a.sourcesBounded = true) ∧
        ctx.peer a.source = some t ∧
        (t.inst ≠ p.inst ∧ ∀ q ∈ p.peers, q.inst ≠ t.inst) ∧
        Passed (writeGuards w.fam (withPeer p a t)) ∧
        w' = { w with fam := storePart w.fam (withPeer p a t) } := by
  simp only [registerPeer, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, checkAll_ok,
    writePart_ok, passed_cons, passed_nil, and_true, Bool.and_eq_true, bne_iff_ne,
    decide_eq_true_eq, Bool.not_eq_true', List.any_eq_false, beq_iff_eq]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, p, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, t, _, ⟨h4, rfl⟩,
      _, _, ⟨h5, rfl⟩, h6, rfl⟩
    exact ⟨h1, p, t, h2, ⟨h3.1.1.1.1, h3.1.1.1.2, h3.1.1.2, h3.1.2, h3.2⟩, h4, h5, h6, rfl⟩
  · rintro ⟨h1, p, t, h2, ⟨a1, a2, a3, a4, a5⟩, h4, h5, h6, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, p, w, ⟨h2, rfl⟩, (), w,
      ⟨⟨⟨⟨⟨a1, a2⟩, a3⟩, a4⟩, a5⟩, rfl⟩, t, w, ⟨h4, rfl⟩, (), w, ⟨h5, rfl⟩, h6, rfl⟩

theorem registerPeer_within (ctx : Ctx) (who : AccountId) (a : PeerArgs) :
    (registerPeer ctx who a).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ => .bind (checkAll_within _)
      fun _ => writePart_within _

theorem registerPeer_authority {ctx : Ctx} {who : AccountId} {a : PeerArgs} {w w' : World State}
    (h : (registerPeer ctx who a).run w = .ok ((), w')) :
    (ctx.genesis = true ∨ w.authz.holds who ⟨"CanSetParameters", []⟩ = true) := by
  have := (registerPeer_ok.1 h).1
  simpa [governs] using this

/-- A registered peer is never the executing root and never replaces another root. -/
theorem registerPeer_foreign {ctx : Ctx} {who : AccountId} {a : PeerArgs} {w w' : World State}
    (h : (registerPeer ctx who a).run w = .ok ((), w')) :
    ∃ p t, w.fam.parts a.world = some p ∧ t.inst ≠ p.inst ∧ (∀ q ∈ p.peers, q.inst ≠ t.inst) ∧
      w'.fam.parts p.world = some (withPeer p a t) := by
  obtain ⟨_, p, t, hp, _, _, hn, _, rfl⟩ := registerPeer_ok.1 h
  exact ⟨p, t, hp, hn.1, hn.2, by simp [storePart, withPeer]⟩

isi "iroha.game_partition.register_peer.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition.rs::impl Execute for RegisterGamePartitionPeerV1",
    "crates/iroha_core/src/sumeragi/amx/native.rs::pub(crate) fn authenticate_game_peer"]
  model := registerPeer
  characterization := [registerPeer_ok]
  effects := [registerPeer_within]
  authority := [registerPeer_authority]
  invariant := [registerPeer_foreign]

/-! ## Seeding -/

structure SeedArgs where
  world : Nat
  nonce : Nat
  owner : AccountId
  hp : Nat
  x : Int
  work : Nat
  deriving DecidableEq

def seedUnit (ctx : Ctx) (p : Part) (a : SeedArgs) : GameUnit :=
  ⟨ctx.unitId a.world p.inst a.nonce, p.inst, a.owner, a.hp, a.x, 0, a.work⟩

def seedGuards (ctx : Ctx) (w : World State) (p : Part) (a : SeedArgs) : Guards :=
  [ (decide (p.units.length < maxUnits) && decide (a.work ≤ maxWork) && a.work != 0 && a.hp != 0 &&
      w.ledger.account a.owner, .policy),
    ((p.seq? (seedUnit ctx p a).id).isNone, .alreadyExists) ]

/-- The partition after seeding. -/
def seeded (ctx : Ctx) (p : Part) (a : SeedArgs) : Option Part :=
  (setWatermark p (seedUnit ctx p a).id 0).map fun q =>
    { q with units := insertUnit (seedUnit ctx p a) q.units }

def seed (ctx : Ctx) (who : AccountId) (a : SeedArgs) : Prog State Unit := do
  let w ← view
  require (governs ctx w.authz who) .unauthorized
  let p ← expect (w.fam.parts a.world) .notFound
  checkAll (seedGuards ctx w p a)
  let q ← expect (seeded ctx p a) .policy
  writePart q

theorem seed_ok {ctx : Ctx} {who : AccountId} {a : SeedArgs} {w w' : World State} {u : Unit} :
    (seed ctx who a).run w = .ok (u, w') ↔
      governs ctx w.authz who = true ∧ ∃ p q, w.fam.parts a.world = some p ∧
        Passed (seedGuards ctx w p a) ∧ seeded ctx p a = some q ∧ Passed (writeGuards w.fam q) ∧
        w' = { w with fam := storePart w.fam q } := by
  simp only [seed, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, checkAll_ok,
    writePart_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, p, _, ⟨h2, rfl⟩, _, _, ⟨h3, rfl⟩, q, _, ⟨h4, rfl⟩,
      h5, rfl⟩
    exact ⟨h1, p, q, h2, h3, h4, h5, rfl⟩
  · rintro ⟨h1, p, q, h2, h3, h4, h5, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, p, w, ⟨h2, rfl⟩, (), w, ⟨h3, rfl⟩, q, w,
      ⟨h4, rfl⟩, h5, rfl⟩

theorem seed_within (ctx : Ctx) (who : AccountId) (a : SeedArgs) :
    (seed ctx who a).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ => writePart_within _

theorem seed_authority {ctx : Ctx} {who : AccountId} {a : SeedArgs} {w w' : World State}
    (h : (seed ctx who a).run w = .ok ((), w')) :
    (ctx.genesis = true ∨ w.authz.holds who ⟨"CanSetParameters", []⟩ = true) ∧
      ∃ p, w.fam.parts a.world = some p ∧ p.seq? (ctx.unitId a.world p.inst a.nonce) = none := by
  obtain ⟨hg, p, q, hp, hs, _⟩ := seed_ok.1 h
  simp only [seedGuards, passed_cons, Option.isNone_iff_eq_none] at hs
  exact ⟨by simpa [governs] using hg, p, hp, hs.2.1⟩

isi "iroha.game_partition.seed.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition.rs::impl Execute for SeedGameUnitV1",
    "crates/iroha_core/src/smartcontracts/isi/game_partition.rs::fn set_watermark",
    "crates/iroha_core/src/runtime/native_game_capture.rs::pub(crate) fn check_capacity_after"]
  model := seed
  characterization := [seed_ok]
  effects := [seed_within]
  authority := [seed_authority]

/-! ## Kernel step -/

/-- `unit_step::step_unit`: a living unit advances by one, saturating. -/
def stepUnit (u : GameUnit) : GameUnit :=
  { u with x := if u.hp = 0 ∨ i32Max ≤ u.x then u.x else u.x + 1, work := u.work - 1 }

def advanced (p : Part) (id : Nat) : Part :=
  { p with units := p.units.map fun u => if u.id = id then stepUnit u else u }

def advanceGuards (ctx : Ctx) (p : Part) (u : GameUnit) (who : AccountId) : Guards :=
  [ (u.owner == who, .unauthorized),
    (p.kernel == ctx.kernel && u.work != 0, .policy) ]

def advance (ctx : Ctx) (who : AccountId) (world id : Nat) : Prog State Unit := do
  let w ← view
  require (unlocked w.fam world id) .policy
  let p ← expect (w.fam.parts world) .notFound
  let u ← expect (p.unit? id) .notFound
  checkAll (advanceGuards ctx p u who)
  writePart (advanced p id)

theorem advance_ok {ctx : Ctx} {who : AccountId} {world id : Nat} {w w' : World State} {u : Unit} :
    (advance ctx who world id).run w = .ok (u, w') ↔
      unlocked w.fam world id = true ∧ ∃ p x, w.fam.parts world = some p ∧ p.unit? id = some x ∧
        Passed (advanceGuards ctx p x who) ∧ Passed (writeGuards w.fam (advanced p id)) ∧
        w' = { w with fam := storePart w.fam (advanced p id) } := by
  simp only [advance, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, checkAll_ok,
    writePart_ok]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, p, _, ⟨h2, rfl⟩, x, _, ⟨h3, rfl⟩, _, _, ⟨h4, rfl⟩,
      h5, rfl⟩
    exact ⟨h1, p, x, h2, h3, h4, h5, rfl⟩
  · rintro ⟨h1, p, x, h2, h3, h4, h5, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, p, w, ⟨h2, rfl⟩, x, w, ⟨h3, rfl⟩, (), w,
      ⟨h4, rfl⟩, h5, rfl⟩

theorem advance_within (ctx : Ctx) (who : AccountId) (world id : Nat) :
    (advance ctx who world id).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ => writePart_within _

/-- Only the owner moves a unit, within its finite work budget, and never while an export request
holds it. -/
theorem advance_authority {ctx : Ctx} {who : AccountId} {world id : Nat} {w w' : World State}
    (h : (advance ctx who world id).run w = .ok ((), w')) :
    ∃ p x, w.fam.parts world = some p ∧ p.unit? id = some x ∧ x.owner = who ∧ 0 < x.work ∧
      unlocked w.fam world id = true := by
  obtain ⟨hu, p, x, hp, hx, hg, _⟩ := advance_ok.1 h
  simp only [advanceGuards, passed_cons, Bool.and_eq_true, beq_iff_eq, bne_iff_ne] at hg
  exact ⟨p, x, hp, hx, hg.1, Nat.pos_of_ne_zero hg.2.1.2, hu⟩

/-- The kernel preserves identity, owner, hit points and sequence, and spends one work unit. -/
theorem stepUnit_frame (u : GameUnit) : (stepUnit u).id = u.id ∧ (stepUnit u).owner = u.owner ∧
    (stepUnit u).hp = u.hp ∧ (stepUnit u).seq = u.seq ∧ (stepUnit u).work = u.work - 1 :=
  ⟨rfl, rfl, rfl, rfl, rfl⟩

isi "iroha.game_partition.advance.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/game_partition.rs::impl Execute for AdvanceGameUnitV1",
    "crates/iroha_core/src/smartcontracts/isi/game_partition/unit_step.rs::pub fn step_unit",
    "crates/iroha_core/src/smartcontracts/isi/game_partition.rs::fn owned_index"]
  model := advance
  characterization := [advance_ok]
  effects := [advance_within]
  authority := [advance_authority]

end Iroha.Isi.Game.Partition
