import Iroha.Core.Catalog

/-! Confidential parameter registries. The two immutable hashes are the generator and constants
hashes for Pedersen, and the round constants and MDS matrix hashes for Poseidon. -/

namespace Iroha.Isi.Privacy.WorldParams

inductive Kind | pedersen | poseidon deriving DecidableEq
inductive Status | proposed | active | withdrawn deriving DecidableEq

structure Lifecycle where
  status : Status
  activation : Option UInt64
  withdrawal : Option UInt64

structure Record where
  id : UInt32
  firstHash : Fin (2 ^ 256)
  secondHash : Fin (2 ^ 256)
  metadataCid : Option String
  paramsCid : Option String
  life : Lifecycle

abbrev State := Kind → UInt32 → Option Record

def put (s : State) (k : Kind) (id : UInt32) (r : Record) : State :=
  fun t i => if t = k ∧ i = id then some r else s t i

def permission : Perm := ⟨"CanManageConfidentialParams", []⟩

def publish (k : Kind) (a : AccountId) (r : Record) : Prog State Unit := do
  requirePerm a permission
  let w ← view
  expectNone (w.fam k r.id) .alreadyExists
  require (decide (r.life.status ≠ .withdrawn)) .malformed
  setFam (put w.fam k r.id r)

def update (k : Kind) (a : AccountId) (id : UInt32) (life : Lifecycle) : Prog State Unit := do
  requirePerm a permission
  let w ← view
  let old ← expect (w.fam k id) .notFound
  require (decide (old.life.status ≠ .withdrawn)) .policy
  setFam (put w.fam k id {old with life})

theorem publish_ok (k a r) (w w' : World State) :
    (publish k a r).run w = .ok ((), w') ↔ w.authz.holds a permission ∧
      w.fam k r.id = none ∧ r.life.status ≠ .withdrawn ∧
      w' = {w with fam := put w.fam k r.id r} := by isi_ok [publish]

theorem update_ok (k a id life) (w w' : World State) :
    (update k a id life).run w = .ok ((), w') ↔ w.authz.holds a permission ∧
      ∃ old, w.fam k id = some old ∧ old.life.status ≠ .withdrawn ∧
      w' = {w with fam := put w.fam k id {old with life}} := by isi_ok [update]

theorem publish_effects (k a r) : (publish k a r).Within Effects.tables := by unfold publish; effects
theorem update_effects (k a id life) : (update k a id life).Within Effects.tables := by unfold update; effects

/-- All four operations of both registries. -/
inductive Step : World State → World State → Prop
  | publishRow {w w' k a r} : (publish k a r).run w = .ok ((), w') → Step w w'
  | updateRow {w w' k a id life} : (update k a id life).run w = .ok ((), w') → Step w w'

inductive Reachable (initial : World State) : World State → Prop
  | start : Reachable initial initial
  | next {w w'} : Reachable initial w → Step w w' → Reachable initial w'

theorem withdrawn_step {w w' : World State} (step : Step w w') (k id r)
    (lookup : w.fam k id = some r) (withdrawn : r.life.status = .withdrawn) :
    w'.fam k id = some r := by
  cases step with
  | @publishRow t a new h =>
    obtain ⟨_, missing, _, rfl⟩ := (publish_ok _ _ _ _ _).mp h
    by_cases same : k = t ∧ id = new.id
    · rcases same with ⟨rfl, rfl⟩
      rw [lookup] at missing; contradiction
    · simp [put, same, lookup]
  | @updateRow t a i life h =>
    obtain ⟨_, old, found, live, rfl⟩ := (update_ok _ _ _ _ _ _).mp h
    by_cases same : k = t ∧ id = i
    · rcases same with ⟨rfl, rfl⟩
      rw [lookup] at found; cases found; contradiction
    · simp [put, same, lookup]

/-- Withdrawal freezes the entire entry across arbitrarily many successful instructions. -/
theorem withdrawn_reachable {w w' : World State} (h : Reachable w w') (k id r)
    (found : w.fam k id = some r) (withdrawn : r.life.status = .withdrawn) :
    w'.fam k id = some r := by
  induction h with
  | start => exact found
  | next _ step ih => exact withdrawn_step step _ _ _ ih withdrawn

def effectiveAt (life : Lifecycle) (height : UInt64) : Bool :=
  life.status == .active && life.activation.all (· ≤ height) && life.withdrawal.all (height < ·)

/-- Both registries permit an Active row whose activation and withdrawal coincide. It can be
published by an authorized manager, but it cannot be effective at any height. -/
theorem empty_interval_counterexample (k : Kind) (a : AccountId) (r : Record) (w : World State)
    (manager : w.authz.holds a permission) (vacant : w.fam k r.id = none) :
    let bad := {r with life := ⟨.active,some 5,some 5⟩}
    ∃ w', (publish k a bad).run w = .ok ((),w') ∧ w'.fam k r.id = some bad ∧
      ∀ height, effectiveAt bad.life height = false := by
  dsimp only
  refine ⟨_,(publish_ok _ _ _ _ _).mpr ⟨manager,vacant,by change Status.active ≠ Status.withdrawn; decide,rfl⟩,by simp [put],?_⟩
  intro h
  simp [effectiveAt]

namespace PublishPedersenParams
def exec (a : AccountId) (r : Record) : Prog State Unit := publish .pedersen a r
theorem ok (a r) (w w' : World State) : (exec a r).run w = .ok ((), w') ↔
    w.authz.holds a permission ∧ w.fam .pedersen r.id = none ∧ r.life.status ≠ .withdrawn ∧
      w' = {w with fam := put w.fam .pedersen r.id r} :=
  publish_ok _ a r w w'
theorem auth (a r) (w w' : World State) (h : (exec a r).run w = .ok ((), w')) :
    w.authz.holds a permission := ((ok a r w w').mp h).1
theorem withinTables (a r) : (exec a r).Within Effects.tables := publish_effects _ a r
isi "iroha.instruction.v1::confidential::PublishPedersenParams" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for confidential::PublishPedersenParams {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_can_manage_confidential_params(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission("]
  model := exec
  characterization := [ok]
  authority := [auth]
  effects := [withinTables]
end PublishPedersenParams

namespace SetPedersenParamsLifecycle
def exec (a : AccountId) (id : UInt32) (life : Lifecycle) : Prog State Unit := update .pedersen a id life
theorem ok (a id life) (w w' : World State) : (exec a id life).run w = .ok ((), w') ↔
    w.authz.holds a permission ∧ ∃ old, w.fam .pedersen id = some old ∧ old.life.status ≠ .withdrawn ∧
      w' = {w with fam := put w.fam .pedersen id {old with life}} :=
  update_ok _ a id life w w'
theorem auth (a id life) (w w' : World State) (h : (exec a id life).run w = .ok ((), w')) :
    w.authz.holds a permission := ((ok a id life w w').mp h).1
theorem withinTables (a id life) : (exec a id life).Within Effects.tables := update_effects _ a id life
isi "iroha.instruction.v1::confidential::SetPedersenParamsLifecycle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for confidential::SetPedersenParamsLifecycle {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_can_manage_confidential_params(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission("]
  model := exec
  characterization := [ok]
  authority := [auth]
  effects := [withinTables]
end SetPedersenParamsLifecycle

namespace PublishPoseidonParams
def exec (a : AccountId) (r : Record) : Prog State Unit := publish .poseidon a r
theorem ok (a r) (w w' : World State) : (exec a r).run w = .ok ((), w') ↔
    w.authz.holds a permission ∧ w.fam .poseidon r.id = none ∧ r.life.status ≠ .withdrawn ∧
      w' = {w with fam := put w.fam .poseidon r.id r} :=
  publish_ok _ a r w w'
theorem auth (a r) (w w' : World State) (h : (exec a r).run w = .ok ((), w')) :
    w.authz.holds a permission := ((ok a r w w').mp h).1
theorem withinTables (a r) : (exec a r).Within Effects.tables := publish_effects _ a r
isi "iroha.instruction.v1::confidential::PublishPoseidonParams" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for confidential::PublishPoseidonParams {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_can_manage_confidential_params(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission("]
  model := exec
  characterization := [ok]
  authority := [auth]
  effects := [withinTables]
end PublishPoseidonParams

namespace SetPoseidonParamsLifecycle
def exec (a : AccountId) (id : UInt32) (life : Lifecycle) : Prog State Unit := update .poseidon a id life
theorem ok (a id life) (w w' : World State) : (exec a id life).run w = .ok ((), w') ↔
    w.authz.holds a permission ∧ ∃ old, w.fam .poseidon id = some old ∧ old.life.status ≠ .withdrawn ∧
      w' = {w with fam := put w.fam .poseidon id {old with life}} :=
  update_ok _ a id life w w'
theorem auth (a id life) (w w' : World State) (h : (exec a id life).run w = .ok ((), w')) :
    w.authz.holds a permission := ((ok a id life w w').mp h).1
theorem withinTables (a id life) : (exec a id life).Within Effects.tables := update_effects _ a id life
isi "iroha.instruction.v1::confidential::SetPoseidonParamsLifecycle" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for confidential::SetPoseidonParamsLifecycle {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_can_manage_confidential_params(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission("]
  model := exec
  characterization := [ok]
  authority := [auth]
  effects := [withinTables]
end SetPoseidonParamsLifecycle

end Iroha.Isi.Privacy.WorldParams
