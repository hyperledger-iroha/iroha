import Iroha.Isi.Kaigi.Edit

/-! Relay-manifest admission and `CreateKaigi`. -/

namespace Iroha.Isi.Kaigi

/-! ## Manifest admission -/

/-- `ensure_relay_allowed_by_loaded_allowlist` for the allowlist of one domain. -/
def allowed (f : State) (l : Ledger) (d : Nat) (relay : AccountId) : Bool :=
  match f.allow d with
  | none => true
  | some none => false
  | some (some xs) => decide (xs.length ≤ maxAllowed) &&
    ((f.lineage.component relay).find? xs.contains).any fun m => shares f.lineage l m relay == some true

/-- One hop resolves to a live, allowed, registered descriptor with exactly this key. -/
def hopOk (ctx : Ctx) (f : State) (l : Ledger) (expiry : Nat) (h : Hop) : Bool :=
  (relayDomain f l h.relay).any fun d => allowed f l d h.relay &&
    (f.registry.find? fun x => x.1 == h.relay).map (·.2) == some d &&
    (f.relays d h.relay).any fun r => ctx.pure_.keyOk r.key && r.bandwidth != 0 && r.key == h.key &&
      decide (relayLeaseMs ≤ r.leaseExpiry ∧ expiry ≤ r.leaseExpiry ∧ r.leaseExpiry ≤ ctx.now + relayLeaseMs)

/-- `ensure_manifest_relays_registered`. -/
def manifestLive (ctx : Ctx) (f : State) (l : Ledger) (m : Manifest) : Bool :=
  decide (ctx.now < m.expiry) && f.lineage.graphOk (m.hops.map (·.relay)) &&
  m.hops.all (fun h => ((active f.lineage l h.relay).bind id).isSome) &&
  decide (m.hops.map fun h => (active f.lineage l h.relay).bind id).Nodup &&
  m.hops.all (hopOk ctx f l m.expiry)

/-! ## Create -/

structure CreateArgs where
  id : CallId
  host : AccountId
  billing : Option AccountId
  limit : Option Nat
  isPrivate : Bool
  manifest : Option Manifest
  rest : Nat
  authenticated : Bool
  rate : Nat
  artifacts : Artifacts
  deriving DecidableEq

def createContext (ctx : Ctx) (a : CreateArgs) : AuthContext :=
  ⟨ctx.network, a.id, a.host, a.host, 0, .create, ctx.pure_.rosterRoot []⟩

def createdRecord (ctx : Ctx) (a : CreateArgs) : Record where
  id := a.id
  host := a.host
  billing := a.billing
  limit := a.limit
  isPrivate := a.isPrivate
  manifest := a.manifest
  hostCommitment := if a.isPrivate then a.artifacts.commitment else none
  root := ctx.pure_.rosterRoot []
  roster := []
  seats := []
  nullifiers := if a.isPrivate then a.artifacts.nullifier.toList else []
  usage := []
  ended := false
  createdAt := ctx.now
  endedAt := none
  duration := 0
  gas := 0
  segments := 0
  participants := []
  noted := []
  rest := a.rest
  authenticated := a.authenticated
  admission := []
  hostOtherEntries := 0
  rate := a.rate

def createGuards (ctx : Ctx) (w : World State) (who : AccountId) (a : CreateArgs) : Guards :=
  [ (a.limit.all (fun n => n != 0 && decide (n ≤ maxParticipants)), .malformed),
    (who == a.host, .unauthorized),
    (w.ledger.account who, .notFound),
    (w.fam.lineage.graphOk [who] && active w.fam.lineage w.ledger who == some (some who), .policy),
    (a.billing.all (· == who), .unauthorized),
    (w.fam.domains a.id.domain, .notFound),
    ((w.fam.calls a.id).isNone, .alreadyExists),
    (if a.isPrivate then capacityOk 0 0 .create &&
        authorized ctx w.fam a.artifacts (createContext ctx a) none
      else a.artifacts.empty, .verification),
    (a.manifest.all (fun m => m.valid ctx.pure_ && manifestLive ctx
      (if a.isPrivate then charge w.fam a.artifacts else w.fam) w.ledger m), .policy) ]

def createEffect (f : State) (a : CreateArgs) : State :=
  if a.isPrivate then charge f a.artifacts else f

def create (ctx : Ctx) (who : AccountId) (a : CreateArgs) : Prog State Unit := do
  let w ← view
  checkAll (createGuards ctx w who a)
  setFam (createEffect w.fam a)
  store ctx [] (createdRecord ctx a)

theorem create_ok {ctx : Ctx} {who : AccountId} {a : CreateArgs} {w w' : World State} {u : Unit} :
    (create ctx who a).run w = .ok (u, w') ↔
      Passed (createGuards ctx w who a) ∧
      Passed (storeGuards ctx (createEffect w.fam a) [] (createdRecord ctx a)) ∧
      w' = { w with fam := withRecord (createEffect w.fam a) [] (createdRecord ctx a) } := by
  isi_ok [create, checkAll_ok, store_ok]

theorem create_within (ctx : Ctx) (who : AccountId) (a : CreateArgs) :
    (create ctx who a).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => .bind (.setFam rfl _) fun _ =>
    store_within ..

/-- Only the registered terminal account of its lineage creates a call it hosts and is billed for. -/
theorem create_authority {ctx : Ctx} {who : AccountId} {a : CreateArgs} {w w' : World State}
    (h : (create ctx who a).run w = .ok ((), w')) :
    who = a.host ∧ w.ledger.account who = true ∧
      active w.fam.lineage w.ledger who = some (some who) ∧ (∀ b, a.billing = some b → b = who) ∧
      w.fam.calls a.id = none := by
  obtain ⟨hg, _⟩ := create_ok.1 h
  simp only [createGuards, passed_cons, beq_iff_eq, Bool.and_eq_true,
    Option.isNone_iff_eq_none] at hg
  refine ⟨hg.2.1, hg.2.2.1, hg.2.2.2.1.2, fun b hb => ?_, hg.2.2.2.2.2.2.1⟩
  have := hg.2.2.2.2.1
  simpa [hb] using this

/-- A call identity is used once; ended calls keep it for ever. -/
theorem create_once {ctx ctx' : Ctx} {who who' : AccountId} {a b : CreateArgs} {w w' w₂ : World State}
    (h : (create ctx who a).run w = .ok ((), w')) (hid : b.id = a.id) :
    (create ctx' who' b).run w' ≠ .ok ((), w₂) := by
  intro h₂
  have hn := (create_authority h₂).2.2.2.2
  obtain ⟨_, _, rfl⟩ := create_ok.1 h
  rw [hid] at hn
  simp [withRecord, createdRecord] at hn

/-- A new call is active, starts now, has no participant and no recorded usage. -/
theorem create_fresh {ctx : Ctx} {who : AccountId} {a : CreateArgs} {w w' : World State}
    (h : (create ctx who a).run w = .ok ((), w')) :
    ∃ r, w'.fam.calls a.id = some r ∧ r.ended = false ∧ r.createdAt = ctx.now ∧
      r.participants = [] ∧ r.roster = [] ∧ r.duration = 0 ∧ r.gas = 0 := by
  obtain ⟨_, _, rfl⟩ := create_ok.1 h
  exact ⟨createdRecord ctx a, put_at .., rfl, rfl, rfl, rfl, rfl, rfl⟩

isi "iroha.instruction.v1::kaigi::CreateKaigi" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl ExecuteKaigiAuthorized for CreateKaigi",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_manifest_relays_registered",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_route_relays_registered",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn store_record_with_previous_dependencies",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::pub fn validate_kaigi_record_v1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/admission.rs::const PREFIX",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/admission.rs::pub(super) const BAN_JSON_BYTES",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/admission.rs::pub(super) fn validate",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/storage_reservation_v1.rs::const ACTION_RESERVATION_BYTES",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/storage_reservation_v1.rs::fn required_bytes",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/storage_reservation_v1.rs::fn eviction_growth",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/storage_reservation_v1.rs::pub(super) fn enforce",
    "crates/iroha_data_model/src/kaigi.rs::pub fn expires_at_ms",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/privacy.rs::pub fn verify_authorization"]
  model := create
  characterization := [create_ok]
  effects := [create_within]
  authority := [create_authority]
  invariant := [create_once, create_fresh]

end Iroha.Isi.Kaigi
