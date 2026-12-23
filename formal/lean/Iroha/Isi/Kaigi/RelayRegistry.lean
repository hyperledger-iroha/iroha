import Iroha.Isi.Kaigi.Usage

/-! `RegisterKaigiRelay` and `UnregisterKaigiRelay`. -/

namespace Iroha.Isi.Kaigi

def State.registered (f : State) (a : AccountId) : Option Nat :=
  (f.registry.find? fun x => x.1 == a).map (·.2)

/-- `decode_stored_relay_registration`. -/
def relayStored (ctx : Ctx) (f : State) (d : Nat) (a : AccountId) : Option (Option Relay) :=
  match f.relays d a with
  | none => some none
  | some r => if ctx.pure_.keyOk r.key = true ∧ r.bandwidth ≠ 0 ∧
      relayLeaseMs ≤ r.leaseExpiry ∧ r.leaseExpiry ≤ ctx.now + relayLeaseMs then some (some r) else none

/-- Calls of the dependency index of an account. -/
def callDeps (f : State) (a : AccountId) : List CallId :=
  (f.deps a).filterMap fun d => match d with
    | .call id => some id
    | _ => none

/-- A call's manifest still routes over the relay: an expired one does not. -/
def routes (ctx : Ctx) (r : Record) (a : AccountId) : Bool :=
  r.manifest.any fun m => decide (ctx.now < m.expiry) && m.hops.any fun h => h.relay == a

/-- Typed calls of the dependency index of an account. -/
def typedDeps (f : State) (a : AccountId) : List CallId :=
  (f.deps a).filterMap fun d => match d with
    | .typed id => some id
    | _ => none

/-- A typed call's route still names the relay. -/
def TypedUse.routes (ctx : Ctx) (c : TypedUse) (a : AccountId) : Bool :=
  c.route.any fun r => decide (ctx.now < r.1) && r.2.contains a

/-- `ensure_no_active_manifest_reference`: every indexed call of either store decodes, names the relay,
and no longer routes over it. -/
def unreferenced (ctx : Ctx) (f : State) (a : AccountId) : Bool :=
  ((callDeps f a).all fun id => f.domains id.domain && (stored ctx f id).any fun r =>
    r.dependents.contains a && !routes ctx r a) &&
  (typedDeps f a).all fun id => (f.typed id).any fun c => c.needs a && !c.routes ctx a

/-- An indexed typed call whose unexpired route names the relay blocks its retirement and a change of
its key. -/
theorem typed_route_blocks {ctx : Ctx} {f : State} {a : AccountId} {id : CallId} {c : TypedUse}
    {expiry : Nat} {relays : List AccountId} (hd : .typed id ∈ f.deps a) (hc : f.typed id = some c)
    (hr : c.route = some (expiry, relays)) (hm : a ∈ relays) (hl : ctx.now < expiry) :
    unreferenced ctx f a = false := by
  cases hu : unreferenced ctx f a with
  | false => rfl
  | true =>
    simp only [unreferenced, Bool.and_eq_true, List.all_eq_true] at hu
    have h := hu.2 id (List.mem_filterMap.2 ⟨_, hd, rfl⟩)
    simp [hc, TypedUse.routes, hr, hm, hl] at h

/-! ## Register -/

structure RelayArgs where
  relay : AccountId
  key : Nat
  bandwidth : Nat
  deriving DecidableEq

def RelayArgs.value (a : RelayArgs) (ctx : Ctx) : Relay := ⟨a.key, a.bandwidth, ctx.now + relayLeaseMs⟩

def registerGuards (ctx : Ctx) (w : World State) (who : AccountId) (a : RelayArgs) : Guards :=
  [ (who == a.relay, .unauthorized),
    (w.ledger.account who, .notFound),
    (ctx.pure_.keyOk a.key && a.bandwidth != 0, .malformed),
    (w.fam.lineage.graphOk [a.relay], .policy),
    (decide (ctx.now + relayLeaseMs ≤ u64Max), .policy) ]

/-- Checks of a changed or new descriptor in its home domain. -/
def changeGuards (ctx : Ctx) (w : World State) (a : RelayArgs) (d : Nat) (old : Option Relay) :
    Guards :=
  [ (old.all (fun r => r.key == a.key) || unreferenced ctx w.fam a.relay, .policy),
    (allowed w.fam w.ledger d a.relay, .unauthorized),
    (old.isSome || decide (w.fam.registry.length < maxRelays), .policy),
    (decide (ctx.pure_.relaySize a.relay (a.value ctx) ≤ w.fam.metadataLimit), .policy) ]

/-- Accounts indexed before the change. -/
def prior (old : Option Relay) (a : AccountId) : List AccountId := old.elim [] fun _ => [a]

def registeredState (ctx : Ctx) (f : State) (a : RelayArgs) (d : Nat) (old : Option Relay) : State :=
  { f with
    relays := put f.relays d (put (f.relays d) a.relay (some (a.value ctx)))
    registry := if old.isSome then f.registry else f.registry ++ [(a.relay, d)]
    deps := replaceDeps f.deps (.registration d a.relay) (prior old a.relay)
      [a.relay] }

/-- Only an identical descriptor and lease in the same block is a no-op. -/
def registered (ctx : Ctx) (w : World State) (a : RelayArgs) (d : Nat) (old : Option Relay) :
    Option State :=
  if depsConsistent w.fam (.registration d a.relay) (prior old a.relay) [a.relay] = false
  then none
  else if old = some (a.value ctx) then some w.fam
  else if (changeGuards ctx w a d old).all (·.1) then some (registeredState ctx w.fam a d old) else none

def registerRelay (ctx : Ctx) (who : AccountId) (a : RelayArgs) : Prog State Unit := do
  let w ← view
  checkAll (registerGuards ctx w who a)
  let d ← expect (relayDomain w.fam w.ledger a.relay) .policy
  let old ← expect (relayStored ctx w.fam d a.relay) .malformed
  require (w.fam.registered a.relay == old.map fun _ => d) .policy
  let f ← expect (registered ctx w a d old) .policy
  setFam f

theorem registerRelay_ok {ctx : Ctx} {who : AccountId} {a : RelayArgs} {w w' : World State} {u : Unit} :
    (registerRelay ctx who a).run w = .ok (u, w') ↔
      Passed (registerGuards ctx w who a) ∧ ∃ d old f, relayDomain w.fam w.ledger a.relay = some d ∧
        relayStored ctx w.fam d a.relay = some old ∧
        w.fam.registered a.relay = (old.map fun _ => d) ∧ registered ctx w a d old = some f ∧
        w' = { w with fam := f } := by
  simp only [registerRelay, bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, require_ok_iff,
    setFam_ok_iff, beq_iff_eq]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, d, _, ⟨h2, rfl⟩, old, _, ⟨h3, rfl⟩, _, _, ⟨h4, rfl⟩,
      f, _, ⟨h5, rfl⟩, rfl⟩
    exact ⟨h1, d, old, f, h2, h3, h4, h5, rfl⟩
  · rintro ⟨h1, d, old, f, h2, h3, h4, h5, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, d, w, ⟨h2, rfl⟩, old, w, ⟨h3, rfl⟩, (), w, ⟨h4, rfl⟩,
      f, w, ⟨h5, rfl⟩, rfl⟩

theorem registerRelay_within (ctx : Ctx) (who : AccountId) (a : RelayArgs) :
    (registerRelay ctx who a).Within Effects.tables :=
  .bind .view fun _ => .bind (checkAll_within _) fun _ => .bind (.expect _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (.require _ _) fun _ => .bind (.expect _ _) fun _ =>
      .setFam rfl _

/-- A relay registers only itself, with a well-formed key, and a key that a live route uses cannot be
rotated. -/
theorem registerRelay_authority {ctx : Ctx} {who : AccountId} {a : RelayArgs} {w w' : World State}
    (h : (registerRelay ctx who a).run w = .ok ((), w')) :
    who = a.relay ∧ w.ledger.account who = true ∧ ctx.pure_.keyOk a.key = true ∧ a.bandwidth ≠ 0 ∧
      ∃ d, relayDomain w.fam w.ledger a.relay = some d ∧
        ∀ r, w.fam.relays d a.relay = some r → r.key ≠ a.key → unreferenced ctx w.fam a.relay = true := by
  obtain ⟨hg, d, old, f, hd, ho, _, hr, _⟩ := registerRelay_ok.1 h
  simp only [registerGuards, passed_cons, beq_iff_eq, Bool.and_eq_true, bne_iff_ne] at hg
  refine ⟨hg.1, hg.2.1, hg.2.2.1.1, hg.2.2.1.2, d, hd, fun r hr' hne => ?_⟩
  unfold relayStored at ho
  rw [hr'] at ho
  dsimp only at ho
  split at ho
  · simp only [Option.some.injEq] at ho
    subst ho
    unfold registered at hr
    split at hr
    · cases hr
    · split at hr
      · rename_i heq
        simp only [Option.some.injEq] at heq
        exact absurd (by rw [heq]; rfl) hne
      · split at hr
        · rename_i hc
          simp only [changeGuards, List.all_cons, Bool.and_eq_true, Option.all_some,
            Bool.or_eq_true, beq_iff_eq] at hc
          exact hc.1.resolve_left hne
        · cases hr
  · cases ho

isi "iroha.instruction.v1::kaigi::RegisterKaigiRelay" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl Execute for RegisterKaigiRelay",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn relay_domain_with_graph",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn decode_relay_lease",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/relay_lifecycle_guard_v1.rs::pub(super) fn ensure_no_active_manifest_reference"]
  model := registerRelay
  characterization := [registerRelay_ok]
  effects := [registerRelay_within]
  authority := [registerRelay_authority]

/-! ## Unregister -/

def unregisterGuards (ctx : Ctx) (w : World State) (who relay : AccountId) (d : Nat) : Guards :=
  [ (w.fam.registered relay == some d, .notFound),
    ((relayStored ctx w.fam d relay).any (·.isSome), .notFound),
    (unreferenced ctx w.fam relay, .policy),
    (depsConsistent w.fam (.registration d relay) [relay] [], .policy),
    ((w.fam.feedback d relay).isNone || depsConsistent w.fam (.feedback d relay) [relay] [],
      .policy),
    (w.ledger.account who, .notFound) ]

def unregisteredState (f : State) (relay : AccountId) (d : Nat) : State :=
  let deps := replaceDeps f.deps (.registration d relay) [relay] []
  { f with
    relays := put f.relays d (put (f.relays d) relay none)
    feedback := put f.feedback d (put (f.feedback d) relay none)
    registry := f.registry.filter fun x => x.1 != relay
    deps := if (f.feedback d relay).isSome then replaceDeps deps (.feedback d relay) [relay] []
      else deps }

def unregisterRelay (ctx : Ctx) (who relay : AccountId) : Prog State Unit := do
  let w ← view
  require (w.ledger.account who && w.fam.lineage.graphOk [who, relay]) .policy
  require (shares w.fam.lineage w.ledger who relay == some true) .unauthorized
  let d ← expect (persistedDomain w.fam w.ledger relay) .policy
  checkAll (unregisterGuards ctx w who relay d)
  setFam (unregisteredState w.fam relay d)

theorem unregisterRelay_ok {ctx : Ctx} {who relay : AccountId} {w w' : World State} {u : Unit} :
    (unregisterRelay ctx who relay).run w = .ok (u, w') ↔
      (w.ledger.account who = true ∧ w.fam.lineage.graphOk [who, relay] = true) ∧
      shares w.fam.lineage w.ledger who relay = some true ∧
      ∃ d, persistedDomain w.fam w.ledger relay = some d ∧
        Passed (unregisterGuards ctx w who relay d) ∧
        w' = { w with fam := unregisteredState w.fam relay d } := by
  simp only [unregisterRelay, bind_ok_iff, view_ok_iff, expect_ok_iff, checkAll_ok, require_ok_iff,
    setFam_ok_iff, beq_iff_eq, Bool.and_eq_true]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨h1, rfl⟩, _, _, ⟨h2, rfl⟩, d, _, ⟨h3, rfl⟩, _, _, ⟨h4, rfl⟩, rfl⟩
    exact ⟨h1, h2, d, h3, h4, rfl⟩
  · rintro ⟨h1, h2, d, h3, h4, rfl⟩
    exact ⟨w, w, ⟨rfl, rfl⟩, (), w, ⟨h1, rfl⟩, (), w, ⟨h2, rfl⟩, d, w, ⟨h3, rfl⟩, (), w, ⟨h4, rfl⟩, rfl⟩

theorem unregisterRelay_within (ctx : Ctx) (who relay : AccountId) :
    (unregisterRelay ctx who relay).Within Effects.tables :=
  .bind .view fun _ => .bind (.require _ _) fun _ => .bind (.require _ _) fun _ =>
    .bind (.expect _ _) fun _ => .bind (checkAll_within _) fun _ => .setFam rfl _

/-- A relay is retired by its own active lineage, and never while a live route names it. -/
theorem unregisterRelay_authority {ctx : Ctx} {who relay : AccountId} {w w' : World State}
    (h : (unregisterRelay ctx who relay).run w = .ok ((), w')) :
    shares w.fam.lineage w.ledger who relay = some true ∧ unreferenced ctx w.fam relay = true ∧
      w'.fam.registered relay = none := by
  obtain ⟨_, hs, d, _, hg, rfl⟩ := unregisterRelay_ok.1 h
  simp only [unregisterGuards, passed_cons] at hg
  refine ⟨hs, hg.2.2.1, ?_⟩
  simp only [State.registered, unregisteredState, Option.map_eq_none_iff, List.find?_eq_none,
    List.mem_filter, bne_iff_ne, beq_iff_eq]
  exact fun x hx => hx.2

isi "iroha.instruction.v1::kaigi::UnregisterKaigiRelay" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi.rs::impl Execute for UnregisterKaigiRelay",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn relay_domain_from_persisted_graph"]
  model := unregisterRelay
  characterization := [unregisterRelay_ok]
  effects := [unregisterRelay_within]
  authority := [unregisterRelay_authority]

end Iroha.Isi.Kaigi
