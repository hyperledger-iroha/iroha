import Iroha.Isi.KaigiSession.Readable

/-! Catalog entries of the typed calls: the six new instructions, and the seven earlier ones on a call that
is stored in the typed tables. Every entry states who may act and that the typed tables stay sound. -/

namespace Iroha.Isi.KaigiSession
open Iroha.Isi.Kaigi (CallId Hop Manifest Lineage UsageArgs HealthArgs RosterArgs EndArgs CreateArgs)

variable {A : Type}

/-! ## The earlier instructions on a typed call -/

/-- Only the current ID of the named host creates a call, and nobody else can be named to pay. -/
theorem create_authority {ctx : Ctx A} {who : AccountId} {a : CreateArgs} {w w' : World (State A)} {u : Unit}
    (h : (create ctx who a).run w = .ok (u, w')) :
    who = a.host ∧ w.ledger.account who = true ∧ (currentLineage w.fam.base.lineage w.ledger who).isSome = true ∧
      ∀ b, a.billing = some b → b = who := by
  obtain ⟨c, _, h, _, _⟩ := create_ok.1 h
  exact ⟨h.signer.1, h.signer.2.1, h.current, h.signer.2.2⟩

/-- A new call never replaces one, in the typed tables or in domain metadata, and starts empty. -/
theorem create_fresh {ctx : Ctx A} {who : AccountId} {a : CreateArgs} {w w' : World (State A)} {u : Unit}
    (h : (create ctx who a).run w = .ok (u, w')) :
    w.fam.selected = true ∧ w.fam.calls a.id = none ∧ w.fam.base.calls a.id = none ∧
      ∃ m, w'.fam.calls a.id = some (newCall ctx a m) := by
  obtain ⟨c, h0, h1, _, rfl⟩ := create_ok.1 h
  obtain ⟨m, _, rfl⟩ := h1.route
  exact ⟨h0, h1.unused.1, h1.unused.2.2, m, put_at ..⟩

theorem create_sound {ctx : Ctx A} {who : AccountId} {a : CreateArgs} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (create ctx who a).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .create a) hs hg hu h

isi "iroha.instruction.v1::kaigi::CreateKaigi" / "typed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_kaigi_sessions(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(in crate::smartcontracts::isi) fn dispatch",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn create(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn admit_route(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn sync_host_and_route(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_manifest_relays_registered",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_route_relays_registered",
    "crates/iroha_data_model/src/kaigi/session.rs::impl From<&KaigiRelayManifest> for KaigiRelayRouteV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn authorize",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/privacy.rs::pub fn verify_authorization",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn sync_dependency",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn depends_on",
    "crates/iroha_data_model/src/kaigi/session.rs::pub fn kaigi_instance_v1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_CALL_PROFILE_MAX_BYTES_V1"]
  model := create
  characterization := [create_ok]
  effects := [create_within]
  authority := [create_authority]
  invariant := [create_fresh, create_sound]

/-- A seat is taken by the participant's own signature. Another signer must be the host, brings no
artifacts, and only decides about admission. -/
theorem join_authority {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w w' : World (State A)} {u : Unit}
    (h : (join ctx who a).run w = .ok (u, w')) : ∃ c e, Loaded w a.id c ∧ openAt ctx.now c = true ∧
      Joins ctx w (w.fam.room c) who a e := by
  obtain ⟨c, e, h⟩ := join_ok.1 h
  obtain ⟨h1, h2⟩ := joinBody_eq.1 h.action
  exact ⟨c, e, h.loaded, h1, h2⟩

/-- An account that the host barred is refused under every ID it had: it needs a new invitation in an
authenticated room, and the end of its ban in a public one. -/
theorem join_barred {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w : World (State A)} {c : Call}
    {lin : List AccountId} (hs : Sound w.fam ctx.now) (hc : w.fam.calls a.id = some c)
    (hw : who = a.participant) (hl : currentLineage w.fam.base.lineage w.ledger who = some lin)
    (hb : Barred (w.fam.room c) lin) : ¬∃ w', (join ctx who a).run w = .ok ((), w') := by
  rintro ⟨w', h⟩
  obtain ⟨c', e, h⟩ := join_ok.1 h
  have e1 := h.loaded.2
  rw [hc] at e1; cases e1
  have := h.action
  rw [barred_refused (hs.good _ _ hc).rows hw hl hb] at this
  cases this

theorem join_sound {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (join ctx who a).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .join a) hs hg hu h

isi "iroha.instruction.v1::kaigi::JoinKaigi" / "typed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_kaigi_sessions(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(in crate::smartcontracts::isi) fn dispatch",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn join(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn invite(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::const fn policy_admits",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn ensure_no_member_artifacts",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn open_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_host",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn seats_in_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn owner_of_new_seat",
    "crates/iroha_data_model/src/kaigi/session.rs::impl Default for KaigiSeatV1",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiSeatV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn keep_or_drop_seat",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn retain_seat",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn cancel_invitations(",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_RETAINED_SEATS_MAX_V1",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiRosterPageV1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_ROSTER_PAGE_SEATS_V1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_ROSTER_MAX_PAGES_V1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn authorize",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/privacy.rs::pub fn verify_authorization",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn sync_dependency",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn depends_on"]
  model := join
  characterization := [join_ok]
  effects := [join_within]
  authority := [join_authority, join_barred]
  invariant := [join_sound]

/-- A member leaves by its own signature, or the host removes the account that it names. -/
theorem leave_authority {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w w' : World (State A)} {u : Unit}
    (h : (leave ctx who a).run w = .ok (u, w')) : ∃ c e, Loaded w a.id c ∧ openAt ctx.now c = true ∧
      Leaves ctx w (w.fam.room c) who a e := by
  obtain ⟨c, e, h⟩ := leave_ok.1 h
  obtain ⟨h1, h2⟩ := leaveBody_eq.1 h.action
  exact ⟨c, e, h.loaded, h1, h2⟩

theorem leave_sound {ctx : Ctx A} {who : AccountId} {a : RosterArgs} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (leave ctx who a).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .leave a) hs hg hu h

isi "iroha.instruction.v1::kaigi::LeaveKaigi" / "typed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_kaigi_sessions(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(in crate::smartcontracts::isi) fn dispatch",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn leave(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn revoke(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn ban_absent(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn vacate(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn live_row",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn live_seat",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_account",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn open_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn seats_in_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn owner_of_new_seat",
    "crates/iroha_data_model/src/kaigi/session.rs::impl Default for KaigiSeatV1",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiSeatV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn keep_or_drop_seat",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn retain_seat",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn cancel_invitations(",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_RETAINED_SEATS_MAX_V1",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiRosterPageV1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_ROSTER_PAGE_SEATS_V1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_ROSTER_MAX_PAGES_V1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn authorize",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/privacy.rs::pub fn verify_authorization",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn sync_dependency",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn depends_on"]
  model := leave
  characterization := [leave_ok]
  effects := [leave_within]
  authority := [leave_authority]
  invariant := [leave_available, evict_available, leave_sound]

/-- Before the cutoff only the host closes the call. From the cutoff on anyone registered can. -/
theorem endCall_authority {ctx : Ctx A} {who : AccountId} {a : EndArgs} {w w' : World (State A)} {u : Unit}
    (h : (endCall ctx who a).run w = .ok (u, w')) : ∃ c, Loaded w a.id c ∧ c.ended = false ∧
      ((c.expires ≤ ctx.now ∧ w.ledger.account who = true) ∨ isHost w who c.host = true) := by
  obtain ⟨c, e, h⟩ := endCall_ok.1 h
  obtain ⟨h1, h2⟩ := endBody_eq.1 h.action
  refine ⟨c, h.loaded, h1, ?_⟩
  cases h2 with
  | expired n ht hr => exact .inl ⟨ht, hr⟩
  | host n ht hh => exact .inr hh

theorem endCall_sound {ctx : Ctx A} {who : AccountId} {a : EndArgs} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (endCall ctx who a).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .finish a) hs hg hu h

isi "iroha.instruction.v1::kaigi::EndKaigi" / "typed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_kaigi_sessions(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(in crate::smartcontracts::isi) fn dispatch",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn end(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_host",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn authorize",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/privacy.rs::pub fn verify_authorization",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn sync_dependency",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn depends_on"]
  model := endCall
  characterization := [endCall_ok]
  effects := [endCall_within]
  authority := [endCall_authority]
  invariant := [end_available, host_end_available, endCall_sound]

/-- Only the host reports usage, and not more than the time since the call began. -/
theorem recordUsage_authority {ctx : Ctx A} {who : AccountId} {a : UsageArgs} {w w' : World (State A)} {u : Unit}
    (h : (recordUsage ctx who a).run w = .ok (u, w')) : ∃ c, Loaded w a.id c ∧ openAt ctx.now c = true ∧
      isHost w who c.host = true ∧ c.duration + a.duration ≤ ctx.now - c.createdAt := by
  obtain ⟨c, e, h⟩ := recordUsage_ok.1 h
  obtain ⟨⟨_, h1, h2, _, _, _, h3, _⟩, _⟩ := usageBody_eq.1 h.action
  exact ⟨c, h.loaded, h1, h2, h3⟩

theorem recordUsage_sound {ctx : Ctx A} {who : AccountId} {a : UsageArgs} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (recordUsage ctx who a).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .usage a) hs hg hu h

isi "iroha.instruction.v1::kaigi::RecordKaigiUsage" / "typed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_kaigi_sessions(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(in crate::smartcontracts::isi) fn dispatch",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn record_usage(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/privacy.rs::pub fn verify_usage_commitment",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn open_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_host",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1"]
  model := recordUsage
  characterization := [recordUsage_ok]
  effects := [recordUsage_within]
  authority := [recordUsage_authority]
  invariant := [recordUsage_sound]

/-- Only the host names a route, and only over relays that are registered and live for its whole time. -/
theorem setRoute_authority {ctx : Ctx A} {who : AccountId} {id : CallId} {m : Option Manifest}
    {w w' : World (State A)} {u : Unit} (h : (setRoute ctx who id m).run w = .ok (u, w')) :
    ∃ c n, Loaded w id c ∧ openAt ctx.now c = true ∧ isHost w who c.host = true ∧ admitRoute ctx w c m = some n := by
  obtain ⟨c, e, h⟩ := setRoute_ok.1 h
  obtain ⟨h1, h2, n, h3, _⟩ := routeBody_eq.1 h.action
  exact ⟨c, n, h.loaded, h1, h2, h3⟩

theorem setRoute_sound {ctx : Ctx A} {who : AccountId} {id : CallId} {m : Option Manifest} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (setRoute ctx who id m).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .route id m) hs hg hu h

isi "iroha.instruction.v1::kaigi::SetKaigiRelayManifest" / "typed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_kaigi_sessions(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(in crate::smartcontracts::isi) fn dispatch",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn set_route(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn open_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_host",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn admit_route(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn sync_host_and_route(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_manifest_relays_registered",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_route_relays_registered",
    "crates/iroha_data_model/src/kaigi/session.rs::impl From<&KaigiRelayManifest> for KaigiRelayRouteV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn sync_dependency",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn depends_on"]
  model := setRoute
  characterization := [setRoute_ok]
  effects := [setRoute_within]
  authority := [setRoute_authority]
  invariant := [setRoute_sound]

/-- Only the host reports a relay, and only one that its current route names and that is still live. -/
theorem reportHealth_authority {ctx : Ctx A} {who : AccountId} {a : HealthArgs} {w w' : World (State A)}
    {u : Unit} (h : (reportHealth ctx who a).run w = .ok (u, w')) : ∃ c m, Loaded w a.id c ∧
      openAt ctx.now c = true ∧ isHost w who c.host = true ∧ c.route = some m ∧
      (∃ x ∈ m.hops, x.relay = a.relay) ∧ routeLive ctx w.fam.base w.ledger m = true := by
  obtain ⟨c, e, h⟩ := reportHealth_ok.1 h
  obtain ⟨_, h1, h2, ⟨m, h3, h4, h5⟩, _⟩ := healthBody_eq.1 h.action
  exact ⟨c, m, h.loaded, h1, h2, h3, h4, h5⟩

theorem reportHealth_sound {ctx : Ctx A} {who : AccountId} {a : HealthArgs} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (reportHealth ctx who a).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .health a) hs hg hu h

isi "iroha.instruction.v1::kaigi::ReportKaigiRelayHealth" / "typed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::fn dispatch_kaigi_sessions(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(in crate::smartcontracts::isi) fn dispatch",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn report_relay(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn check_relay_health_notes",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn store_relay_health",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn ensure_route_relays_registered",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn open_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_host",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component"]
  model := reportHealth
  characterization := [reportHealth_ok]
  effects := [reportHealth_within]
  authority := [reportHealth_authority]
  invariant := [reportHealth_sound]

/-! ## The new instructions -/

/-- The host names its own key, and a member the key of its own live seat. -/
theorem setMediaKey_authority {ctx : Ctx A} {who : AccountId} {id : CallId} {key : Option Nat}
    {w w' : World (State A)} {u : Unit} (hs : Sound w.fam ctx.now)
    (h : (setMediaKey ctx who id key).run w = .ok (u, w')) : ∃ c e lin, Loaded w id c ∧
      openAt ctx.now c = true ∧ currentLineage w.fam.base.lineage w.ledger who = some lin ∧
      Keyed (w.fam.room c) lin key e := by
  obtain ⟨c, e, h⟩ := setMediaKey_ok.1 h
  obtain ⟨h1, _, lin, h2, h3⟩ := mediaKeyBody_some (hs.good _ _ h.loaded.2).rows.seatsSorted h.action
  exact ⟨c, e, lin, h.loaded, h1, h2, h3⟩

theorem setMediaKey_sound {ctx : Ctx A} {who : AccountId} {id : CallId} {key : Option Nat} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (setMediaKey ctx who id key).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .mediaKey id key) hs hg hu h

isi "iroha.kaigi.media_key.set.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::impl Execute for SetKaigiMediaKeyV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn live_row",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn live_seat",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_selected",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn open_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiRosterPageV1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_ROSTER_PAGE_SEATS_V1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_ROSTER_MAX_PAGES_V1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1"]
  model := setMediaKey
  characterization := [setMediaKey_ok]
  effects := [setMediaKey_within]
  authority := [setMediaKey_authority]
  invariant := [setMediaKey_sound]

/-- Only the host sets a tariff. -/
theorem setTariff_authority {ctx : Ctx A} {who : AccountId} {id : CallId} {t : Tariff} {w w' : World (State A)}
    {u : Unit} (h : (setTariff ctx who id t).run w = .ok (u, w')) : ∃ c, Loaded w id c ∧
      openAt ctx.now c = true ∧ isHost w who c.host = true := by
  obtain ⟨c, e, h⟩ := setTariff_ok.1 h
  obtain ⟨h1, h2, _⟩ := tariffBody_eq.1 h.action
  exact ⟨c, h.loaded, h1, h2⟩

/-- A tariff never changes. A first one is a positive, admissible price for which no charge of a complete
call leaves the numeric domain. -/
theorem setTariff_once {ctx : Ctx A} {who : AccountId} {id : CallId} {t : Tariff} {w w' : World (State A)}
    {u : Unit} (h : (setTariff ctx who id t).run w = .ok (u, w')) : ∃ c, Loaded w id c ∧
      (c.tariff = some t ∧ w' = w ∨ c.tariff = none ∧ tariffOk w t = true) := by
  obtain ⟨c, e, h⟩ := setTariff_ok.1 h
  obtain ⟨_, _, h1⟩ := tariffBody_eq.1 h.action
  refine ⟨c, h.loaded, ?_⟩
  rcases h1 with ⟨h1, rfl⟩ | ⟨h1, h2, _⟩
  · exact .inl ⟨h1, h.result⟩
  · exact .inr ⟨h1, h2⟩

theorem setTariff_sound {ctx : Ctx A} {who : AccountId} {id : CallId} {t : Tariff} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (setTariff ctx who id t).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .tariff id t) hs hg hu h

isi "iroha.kaigi.tariff.set.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::impl Execute for SetKaigiTariffV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::fn charge_scale",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiTariffV1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_CLAIM_WINDOW_MIN_MS_V1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_CLAIM_WINDOW_MAX_MS_V1",
    "crates/iroha_data_model/src/kaigi/session.rs::const MS_PER_MINUTE",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_selected",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn open_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_host",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1"]
  model := setTariff
  characterization := [setTariff_ok]
  effects := [setTariff_within]
  authority := [setTariff_authority]
  invariant := [setTariff_once, setTariff_sound]

/-- A deposit is paid by the signer, who has a live seat, for the tariff that it names. -/
theorem fund_authority {ctx : Ctx A} {who : AccountId} {a : FundArgs} {w w' : World (State A)} {u : Unit}
    (h : (fund ctx who a).run w = .ok (u, w')) : ∃ c owner d, Loaded w a.id c ∧
      Fundable ctx w who a (w.fam.room c) owner d := by
  obtain ⟨c, o, d, _, h⟩ := fund_ok.1 h
  exact ⟨c, o, d, h.loaded, h.checked⟩

/-- Custody grows by exactly what the open deposits of the call grow by. -/
theorem fund_conserves {ctx : Ctx A} {who : AccountId} {a : FundArgs} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hk : Kernel.Clean ctx)
    (hy : Keyless ctx w.fam) (hw : who ≠ ctx.custody) (h : (fund ctx who a).run w = .ok (u, w')) :
    ∃ id, Shift ctx w w' id fun _ => 0 := by
  obtain ⟨id, left, hx, hl⟩ := Op.conserves (o := .fund a) hs hg hk hy hw h
  have : left = fun _ => 0 := funext fun d => Classical.byContradiction fun hd => by
    obtain ⟨_, _, he, _⟩ := hl ⟨d, hd⟩; cases he
  exact ⟨id, this ▸ hx⟩

theorem fund_sound {ctx : Ctx A} {who : AccountId} {a : FundArgs} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (fund ctx who a).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .fund a) hs hg hu h

/-- After an accepted deposit or top-up every deposit can be read, and a node can restore the State. -/
theorem fund_restores {ctx : Ctx A} {who : AccountId} {a : FundArgs} {w w' : World (State A)}
    (hs : Sound w.fam ctx.now) (hu : ctx.now < u64Max) (ho : Ordinary ctx.custody w.fam)
    (he : Surroundings ctx ctx.custody ctx.instanceOf who w) (hb : Backed ctx w) (hq : Readable w.fam)
    (hl : Sealed ctx.instanceOf w.fam) (ha : representable a.amount = true) (h : (fund ctx who a).run w = .ok ((), w'))
    (hv : ∀ d, representable (pot ctx w'.ledger d) = true) : Readable w'.fam ∧ Restores ctx w' ctx.now :=
  ⟨Op.readable (o := .fund a) hs he hb ha hq h, Op.restores (o := .fund a) hs hu ho he hb hq hl ha h hv⟩

isi "iroha.kaigi.usage.fund.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::impl Execute for FundKaigiUsageV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::impl Owed",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::pub(crate) fn validate_restored_kaigi_custody",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/restore.rs::fn index_calls",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/restore.rs::fn check_deposit(",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiRosterPageV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::impl VerifiedKaigiUsageTransfer",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_kaigi_usage_transfer",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_selected",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn open_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn live_member",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn live_row",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiDepositV1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub fn kaigi_voucher_key_v1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_OPEN_DEPOSITS_MAX_V1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn sync_dependency",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn depends_on"]
  model := fund
  characterization := [fund_ok]
  effects := [fund_within]
  authority := [fund_authority]
  conservation := [fund_conserves]
  invariant := [fund_sound, fund_restores]

/-- Anyone registered may submit a voucher. It must be signed by the deposit's voucher key, for this run of
the call and this deposit, and only the host's current ID is paid. -/
theorem claim_authority {ctx : Ctx A} {who : AccountId} {id : CallId} {v : Voucher} {w w' : World (State A)}
    {u : Unit} (h : (claim ctx who id v).run w = .ok (u, w')) : ∃ c t d credited owed, Loaded w id c ∧
      w.ledger.account who = true ∧ Credit ctx w c v t d credited owed ∧
      (owed - d.paid ≠ 0 → (currentAccount w.fam w.ledger c.host).isSome = true) := by
  obtain ⟨c, t, d, e, o, _, h⟩ := claim_ok.1 h
  refine ⟨c, t, d, e, o, h.loaded, h.signer, h.credit, fun hq => ?_⟩
  rcases h.paid with ⟨h, _⟩ | ⟨_, _, h, _⟩
  · exact absurd h hq
  · rw [h]; rfl

/-- Custody shrinks by exactly what the open deposits of the call shrink by. -/
theorem claim_conserves {ctx : Ctx A} {who : AccountId} {id : CallId} {v : Voucher} {w w' : World (State A)}
    {u : Unit} (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hk : Kernel.Clean ctx)
    (hy : Keyless ctx w.fam) (hw : who ≠ ctx.custody) (h : (claim ctx who id v).run w = .ok (u, w')) :
    ∃ i, Shift ctx w w' i fun _ => 0 := by
  obtain ⟨i, left, hx, hl⟩ := Op.conserves (o := .claim id v) hs hg hk hy hw h
  have : left = fun _ => 0 := funext fun d => Classical.byContradiction fun hd => by
    obtain ⟨_, _, he, _⟩ := hl ⟨d, hd⟩; cases he
  exact ⟨i, this ▸ hx⟩

/-- The host never gets more than the deposit, the price of the acknowledged time, or the price of the time
that the ledger metered. -/
theorem claim_terms {ctx : Ctx A} {who : AccountId} {id : CallId} {v : Voucher} {w w' : World (State A)}
    {u : Unit} (hs : Sound w.fam ctx.now) (h : (claim ctx who id v).run w = .ok (u, w')) :
    ∃ c t d e, Loaded w id c ∧ c.tariff = some t ∧ Rows.get (w.fam.deposits c.id) v.payer = some d ∧
      Rows.get (w'.fam.deposits c.id) v.payer = some e ∧ d.paid ≤ e.paid ∧ e.funded = d.funded ∧
      e.paid ≤ e.funded ∧ e.paid * minute ≤ t.price * d.meteredUntil c.closes ctx.now ∧
      (e.paid ≠ d.paid → e.paid * minute ≤ t.price * v.cumulative) := by
  obtain ⟨c, t, d, x, o, m, h⟩ := claim_ok.1 h
  obtain ⟨h1, h2, h3, h4⟩ := h.terms ((hs.good _ _ h.loaded.2).deposit _ _ h.credit.deposit)
  refine ⟨c, t, d, claimedRow d x o, h.loaded, h.credit.tariff, h.credit.deposit, ?_, Nat.le_max_left _ _, rfl,
    h1 ▸ h2, h1 ▸ h3, fun hq => ?_⟩
  · rw [h.result]
    show Rows.get (put m.fam.deposits c.id _ c.id) v.payer = _
    rw [put_at, Rows.get_set, if_pos rfl]
  · rw [h1]; exact h4 fun e => hq (by rw [h1, e, Nat.add_zero])

theorem claim_sound {ctx : Ctx A} {who : AccountId} {id : CallId} {v : Voucher} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (claim ctx who id v).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .claim id v) hs hg hu h

/-- An accepted claim leaves what every deposit still holds a valid amount. -/
theorem claim_readable {ctx : Ctx A} {who : AccountId} {id : CallId} {v : Voucher} {w w' : World (State A)}
    {u : Unit} (hs : Sound w.fam ctx.now) (he : Surroundings ctx ctx.custody ctx.instanceOf who w) (hb : Backed ctx w)
    (hq : Readable w.fam) (h : (claim ctx who id v).run w = .ok (u, w')) : Readable w'.fam :=
  Op.readable (o := .claim id v) hs he hb trivial hq h

isi "iroha.kaigi.usage.claim.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::impl Execute for ClaimKaigiUsageV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::impl VerifiedKaigiUsageTransfer",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_kaigi_usage_transfer",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::fn charge_scale",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiTariffV1",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiUsageVoucherBodyV1",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiUsageVoucherV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_selected",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_account",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiDepositV1"]
  model := claim
  characterization := [claim_ok]
  effects := [claim_within]
  authority := [claim_authority]
  conservation := [claim_conserves]
  invariant := [claim_terms, claim_sound, claim_readable]

/-- Anyone registered may return a deposit after its claim time, and only the host before. -/
theorem refund_authority {ctx : Ctx A} {who : AccountId} {id : CallId} {payer : AccountId}
    {w w' : World (State A)} {u : Unit} (h : (refund ctx who id payer).run w = .ok (u, w')) :
    ∃ c t d rest, Loaded w id c ∧ w.ledger.account who = true ∧ Due ctx w who payer c t d rest := by
  obtain ⟨c, t, d, q, _, h⟩ := refund_ok.1 h
  exact ⟨c, t, d, q, h.loaded, h.signer, h.due⟩

/-- Custody shrinks by what the open deposits shrink by. The rest stays there only when the payer's ID is
gone, its history cannot be followed, and the closed call is due for removal. -/
theorem refund_conserves {ctx : Ctx A} {who : AccountId} {id : CallId} {payer : AccountId}
    {w w' : World (State A)} {u : Unit} (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage)
    (hk : Kernel.Clean ctx) (hy : Keyless ctx w.fam) (hw : who ≠ ctx.custody)
    (h : (refund ctx who id payer).run w = .ok (u, w')) :
    ∃ i left, Shift ctx w w' i left ∧ ((∃ d, left d ≠ 0) → ∃ c, w.fam.calls i = some c ∧
      Abandoned ctx.now w c payer) := by
  obtain ⟨i, left, hx, hl⟩ := Op.conserves (o := .refund id payer) hs hg hk hy hw h
  refine ⟨i, left, hx, fun hd => ?_⟩
  obtain ⟨p, c, he, hc, ha⟩ := hl hd
  cases he
  exact ⟨c, hc, ha⟩

/-- Paid to the host plus returned (or abandoned) is what was deposited, and the deposit is closed. -/
theorem refund_closes {ctx : Ctx A} {who : AccountId} {id : CallId} {payer : AccountId}
    {w w' : World (State A)} {u : Unit} (hs : Sound w.fam ctx.now)
    (h : (refund ctx who id payer).run w = .ok (u, w')) :
    ∃ c t d rest, Loaded w id c ∧ Due ctx w who payer c t d rest ∧ d.paid + rest = d.funded ∧
      Rows.get (w'.fam.deposits c.id) payer = none := by
  obtain ⟨c, t, d, q, _, h⟩ := refund_ok.1 h
  exact ⟨c, t, d, q, h.loaded, h.due, h.closes (hs.good _ _ h.loaded.2).rows.depositsSorted⟩

theorem refund_sound {ctx : Ctx A} {who : AccountId} {id : CallId} {payer : AccountId} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (refund ctx who id payer).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .refund id payer) hs hg hu h

isi "iroha.kaigi.usage.refund.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::impl Execute for RefundKaigiUsageV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::fn refund_account",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn is_past_retention",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_CLOSED_RETENTION_MS_V1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/settlement.rs::impl VerifiedKaigiUsageTransfer",
    "crates/iroha_core/src/smartcontracts/isi/asset.rs::pub(in crate::smartcontracts::isi) fn execute_verified_kaigi_usage_transfer",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_selected",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_host",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_account",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn current_lineage",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn registered_kaigi_successor",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_graph(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn kaigi_rekey_history",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::enum KaigiRekeyHistory",
    "crates/iroha_core/src/smartcontracts/isi/kaigi.rs::fn persisted_kaigi_rekey_component",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiDepositV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn sync_dependency",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session/rows.rs::fn depends_on"]
  model := refund
  characterization := [refund_ok]
  effects := [refund_within]
  authority := [refund_authority]
  conservation := [refund_conserves]
  invariant := [refund_closes, refund_sound]

/-- Anyone registered may remove rows of a closed call, seven days after its end. -/
theorem prune_authority {ctx : Ctx A} {who : AccountId} {id : CallId} {w w' : World (State A)} {u : Unit}
    (h : (prune ctx who id).run w = .ok (u, w')) : ∃ c, Loaded w id c ∧ w.ledger.account who = true ∧
      c.ended = true ∧ pastRetention ctx.now c = true := by
  obtain ⟨c, _, h⟩ := prune_ok.1 h
  exact ⟨c, h.loaded, h.signer, h.ended, h.due⟩

/-- A run that removes the header leaves no row of the call behind, and no deposit was open. -/
theorem prune_last {ctx : Ctx A} {who : AccountId} {id : CallId} {w w' : World (State A)} {u : Unit}
    {c : Call} (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (hc : w.fam.calls id = some c) (h : (prune ctx who id).run w = .ok (u, w'))
    (hn : w'.fam.calls id = none) : w.fam.deposits id = [] ∧ (w.fam.seats id).length ≤ pruneSeats ∧
      w'.fam.seats id = [] ∧ w'.fam.deposits id = [] ∧ ∀ p, w'.fam.roster id p = [] := by
  obtain ⟨_, _, h⟩ := Touch.header_last hs hu (Op.touch (o := .prune id) hs hg h) hc hn
  exact h

theorem prune_sound {ctx : Ctx A} {who : AccountId} {id : CallId} {w w' : World (State A)} {u : Unit}
    (hs : Sound w.fam ctx.now) (hg : Forest w.fam.base.lineage) (hu : ctx.now ≤ u64Max)
    (h : (prune ctx who id).run w = .ok (u, w')) : Sound w'.fam ctx.now := Op.sound (o := .prune id) hs hg hu h

isi "iroha.kaigi.prune.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::impl Execute for PruneKaigiV1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::fn prune_seats(",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn is_past_retention",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_PRUNE_SEATS_V1",
    "crates/iroha_data_model/src/kaigi/session.rs::pub const KAIGI_CLOSED_RETENTION_MS_V1",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn require_selected",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn load_call",
    "crates/iroha_core/src/smartcontracts/isi/kaigi/session.rs::pub(super) fn store_call",
    "crates/iroha_data_model/src/kaigi/session.rs::impl KaigiCallV1"]
  model := prune
  characterization := [prune_ok]
  effects := [prune_within]
  authority := [prune_authority]
  invariant := [prune_last, prune_blocked, prune_sound]

end Iroha.Isi.KaigiSession
