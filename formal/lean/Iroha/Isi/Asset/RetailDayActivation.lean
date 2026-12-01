import Iroha.Isi.Asset.RetailDayMovement
import Iroha.Isi.Registry.LifecycleDefinition

/-! Retail DAY activation calls the ordinary asset-definition handler directly after encoding
the fresh policy and marker. It does not dispatch an independent boxed Register instruction. -/

namespace Iroha.Isi.Asset.RetailDay.Activate
open Uid (liftCheck liftCheck_ok liftCheck_within ensure fromOption)
open Iroha.Isi.Registry.LifecycleDefinition
open Iroha.Isi.Registry.Metadata (Guards checks checks_ok checks_within)
abbrev RegistryState := Iroha.Isi.Registry.LifecycleDefinition.State
abbrev WorldState := RetailDay.State RegistryState

/-- The native registration guards start after the outer boxed Register admission. -/
def guards (w : World RegistryState) (a : AccountId) (i : Input) : Guards :=
  let h := home w i
  i.metadata.map (fun (_, v) => (w.fam.geometry.context.fits v, .policy)) ++ human i ++
  checked h ++ aliasGuards w a i (value h none) ++ namespaceGuards w a i ++
  [((w.ledger.spec i.id).isNone, .alreadyExists),
   (i.alias.all (fun alias => (w.fam.aliases alias).all (· == i.id)), .policy),
   (w.fam.ordinal < u64Max, .arithmetic)]

def registerNative (a : AccountId) (i : Input) : Prog RegistryState Unit := do
  let w ← view
  checks (guards w a i)
  let s := { w.fam with ordinal := w.fam.ordinal + 1 }
  setFam s
  checks (storageGuards s i)
  createLedger i.id i.spec
  let installed := base w a i
  setFam installed
  checks (bindGuards installed i)
  setFam (bindAlias installed i)

def canRegister (w : World RegistryState) (a : AccountId) (i : Input) : Prop :=
  (∀ g ∈ guards w a i, g.1 = true) ∧
  (∀ g ∈ storageGuards {w.fam with ordinal := w.fam.ordinal + 1} i, g.1 = true) ∧
  (w.ledger.spec i.id).isNone ∧ (∀ g ∈ bindGuards (base w a i) i, g.1 = true)

def registered (w : World RegistryState) (a : AccountId) (i : Input) : World RegistryState :=
  {w with
    ledger := {w.ledger with spec := Iroha.Isi.Registry.Metadata.put w.ledger.spec i.id (some i.spec)}
    fam := bindAlias (base w a i) i}

theorem registerNative_ok (a i) (w v : World RegistryState) {u : Unit} :
    (registerNative a i).run w = .ok (u,v) ↔ canRegister w a i ∧ v = registered w a i := by
  cases u
  isi_ok [registerNative, canRegister, checks_ok, define_ok, registered]

theorem registerNative_within (a i) : (registerNative a i).Within effect := by
  unfold registerNative createLedger; effects [checks_within]

def prepare (w : World WorldState) (i : Input) (p : Policy) : Except Err Marker := do
  ensure (p.definition == i.id)
  ensure p.shape
  ensure (p.revision == 1)
  ensure p.exceptions.isEmpty
  ensure i.partitioned
  ensure (i.spec.scale == some 2)
  let dom ← fromOption i.domain .policy
  let reg := w.fam.numeric
  ensure (p.space.id != 0 && reg.geometry.txRoute == some p.space.id &&
    reg.geometry.worldRoute == some p.space.id &&
    (reg.dir.spaces.find? (fun s => s.id == p.space.id)).map (·.alias) == some dom.2)
  ensure (w.ledger.account p.identityIssuer) .notFound
  ensure (w.ledger.account p.monetaryIssuer) .notFound
  ensure (w.ledger.account p.reserve) .notFound
  ensure (w.ledger.spec i.id).isNone .alreadyExists
  ensure (!(← retained w.fam.tables i.id))
  ensure (w.fam.tables.encode (.policy p)) .malformed
  let marker ← markerFor w.fam.tables p reg.dir.now
  ensure (w.fam.tables.encode (.marker marker)) .malformed
  return marker

def installed (t : Tables) (p : Policy) (m : Marker) : Tables :=
  (t.store (.policy p)).store (.marker m)

def exec (a : AccountId) (i : Input) (p : Policy) : Prog WorldState Unit := do
  let w ← view
  let m ← liftCheck (prepare w i p)
  (registerNative a i).lift (innerLens RegistryState)
  modifyFam (fun s => {s with tables := installed s.tables p m})

theorem exec_ok_iff (a i p) (w v : World WorldState) :
    (exec a i p).run w = .ok ((),v) ↔ ∃ m, prepare w i p = .ok m ∧
      canRegister (innerWorld w) a i ∧
      v = let reg := registered (innerWorld w) a i
          ⟨reg.ledger, reg.authz, ⟨installed w.fam.tables p m, reg.fam⟩⟩ := by
  isi_ok [exec, liftCheck_ok, lift_ok, registerNative_ok]

theorem exec_within (a i p) : (exec a i p).Within effect := by
  unfold exec
  effects [liftCheck_within, Prog.Within.lift (innerLens RegistryState) (registerNative_within a i)]

theorem domain_owner {a i p w v} (h : (exec a i p).run w = .ok ((),v)) :
    ∃ d, i.domain = some d ∧ w.fam.numeric.domains d = some a := by
  obtain ⟨_, pm, reg, _⟩ := (exec_ok_iff ..).1 h
  cases hd : i.domain with
  | none =>
    unfold prepare at pm
    simp only [Bind.bind, Except.bind, hd, fromOption] at pm
    repeat first | contradiction | split at pm
  | some d =>
    refine ⟨d, rfl, ?_⟩
    have ok := reg.1 ((w.fam.numeric.domains d == some a), .unauthorized) (by
      simp [guards, namespaceGuards, innerWorld, hd])
    exact beq_iff_eq.1 ok

theorem conservation {a i p w v} (h : (exec a i p).run w = .ok ((),v)) :
    v.ledger.bal = w.ledger.bal ∧ v.ledger.supply = w.ledger.supply :=
  (exec_within a i p).ledger_eq rfl rfl rfl rfl h

theorem no_reactivation {a i p w v} (h : (exec a i p).run w = .ok ((),v)) (b p' v') :
    (exec b i p').run v ≠ .ok ((),v') := by
  obtain ⟨_, _, _, rfl⟩ := (exec_ok_iff ..).1 h
  intro again
  obtain ⟨_, _, reg, _⟩ := (exec_ok_iff ..).1 again
  have := reg.2.2.1
  simp [registered, innerWorld, Iroha.Isi.Registry.Metadata.put] at this

isi "iroha.asset.retail_day.activate.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/retail_daily_limit.rs::impl Execute for ActivateRetailDailyLimitV1",
    "crates/iroha_data_model/src/asset/retail_daily_limit.rs::pub fn validate_shape(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn retained_definition(",
    "crates/iroha_core/src/state/retail_daily_limit_state.rs::pub fn activation_for_policy(",
    "crates/iroha_core/src/smartcontracts/isi/domain/asset_alias_scope.rs::fn register_asset_definition(",
    "crates/iroha_core/src/state/fastpq_quantity_capture.rs::fn register_quantity_definition("]
  model := exec
  characterization := [exec_ok_iff]
  effects := [exec_within]
  authority := [domain_owner]
  invariant := [no_reactivation]
  conservation := [conservation]

end Iroha.Isi.Asset.RetailDay.Activate
