import Iroha.Isi.Soracloud.ReconcileFacts

/-!
# Inrou hosts

`AdvertiseSoracloudInrouHost`, `WithdrawSoracloudInrouHost` and `ReconcileSoracloudInrouPlacements`.
-/

namespace Iroha.Isi.Soracloud.InrouHost

/-- `require_soracloud_runtime_authority`. -/
def runtimeAuthority (a : AccountId) : Prog State Unit := do
  let w ← view
  require (w.authz.holds a manage || w.fam.env.activeValidator a) .unauthorized

theorem runtimeAuthority_ok (a) (w w' : W) {u : Unit} : (runtimeAuthority a).run w = .ok (u, w') ↔
    (w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true) ∧ w' = w := by
  isi_ok [runtimeAuthority]

theorem runtimeAuthority_within (a) : (runtimeAuthority a).Within Effects.tables := by
  unfold runtimeAuthority; effects

def withHosts (s : State) (hs : List Host) : State := { s with inrou := { s.inrou with hosts := hs } }

def putHost (s : State) (h : Host) : State :=
  withHosts s (h :: s.inrou.hosts.filter (·.validator != h.validator))

namespace Advertise
structure Args where
  host : Host
  signed : AccountId → Bool

/-- `require_newer_live_inrou_host_advert`. The retained row counts after its withdrawal too. -/
def newer (s : State) (h : Host) : Bool :=
  h.activeAt s.env.nowMs && decide (h.heartbeatExpires ≤ s.env.nowMs + maxAdvertMs) &&
  match s.inrou.hosts.find? (·.validator == h.validator) with
  | none => true
  | some prev => decide (prev.advertisedAt < h.advertisedAt)

/-- A live, nonregressing heartbeat with the exact same host descriptor. -/
def refreshOnly (s : State) (h : Host) : Bool :=
  match s.inrou.hosts.find? (·.validator == h.validator) with
  | none => false
  | some prev =>
    prev.canHost s.env.nowMs && h.canHost s.env.nowMs &&
      decide (prev.advertisedAt ≤ h.advertisedAt) &&
      decide (prev.heartbeatExpires ≤ h.heartbeatExpires) &&
      h == { prev with advertisedAt := h.advertisedAt, heartbeatExpires := h.heartbeatExpires }

def after (s : State) (h : Host) : Option State :=
  if refreshOnly s h then some (putHost s h) else (putHost s h).reconcile

theorem frame {s s' : State} {h : Host} (hs : after s h = some s') :
    s'.env = s.env ∧ s'.seq = s.seq ∧ s'.svc = s.svc ∧ s'.hf = s.hf ∧
      s'.agents = s.agents ∧ s'.models = s.models := by
  unfold after at hs
  split at hs
  · cases hs; exact ⟨rfl, rfl, rfl, rfl, rfl, rfl⟩
  · exact reconcile_frame (s := putHost s h) hs

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  runtimeAuthority a
  let w ← view
  require (w.fam.env.activeValidator a) .unauthorized
  require (x.host.validator == a) .malformed
  require x.host.valid .malformed
  require (w.fam.env.peerBound a x.host.peer) .policy
  require (x.signed a) .verification
  require (newer w.fam x.host) .malformed
  let s ← expect (after w.fam x.host) .policy
  setFam s

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  (w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true) ∧
  w.fam.env.activeValidator a = true ∧ x.host.validator = a ∧ x.host.valid = true ∧
  w.fam.env.peerBound a x.host.peer = true ∧ x.signed a = true ∧ newer w.fam x.host = true ∧
  ∃ s, after w.fam x.host = some s ∧ w' = { w with fam := s }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step, runtimeAuthority_ok]
theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [runtimeAuthority_within]

/-- Only an active validator, only for itself, only with its bound peer. -/
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.env.activeValidator a = true ∧ x.host.validator = a ∧
      w.fam.env.peerBound a x.host.peer = true ∧ x.signed a = true := by
  obtain ⟨_, h1, h2, _, h3, h4, _⟩ := (ok ..).1 h
  exact ⟨h1, h2, h3, h4⟩

/-- An accepted advert is live at the block time, ends within the maximum lifetime after it, and is
strictly newer than the row that it replaces, whether that row was withdrawn or not. -/
theorem fenced {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    x.host.activeAt w.fam.env.nowMs = true ∧
      x.host.heartbeatExpires ≤ w.fam.env.nowMs + maxAdvertMs ∧
      ∀ y, w.fam.inrou.hosts.find? (·.validator == a) = some y →
        y.advertisedAt < x.host.advertisedAt := by
  obtain ⟨_, _, e, _, _, _, hn, _⟩ := (ok ..).1 h
  subst e
  simp only [newer, Bool.and_eq_true, decide_eq_true_eq] at hn
  refine ⟨hn.1.1, hn.1.2, fun y hy => ?_⟩
  have hp := hn.2
  rw [hy] at hp
  simpa using hp

/-- The accepted advert becomes the retained row of its host, also after a sweep. Together with
`fenced`, no advert signed at or before it can follow while the row stays. -/
theorem stored {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w'.fam.inrou.hosts.find? (·.validator == a) = some x.host := by
  have hl := (fenced h).1
  obtain ⟨_, _, e, hv, hb, _, _, s, hs, rfl⟩ := (ok ..).1 h
  subst e
  have hk : w.fam.env.keepAdvert x.host = true :=
    Env.keepAdvert_live (by simp [Host.canHost, hv, hl]) hb
  unfold after at hs
  split at hs
  · cases hs
    simp [putHost, withHosts]
  · obtain ⟨_, _, _, _, _, _, _, rfl⟩ := reconcile_spec hs
    show (State.sweptHosts (putHost w.fam x.host)).find? _ = _
    have hc : State.sweptHosts (putHost w.fam x.host) = x.host ::
        ((w.fam.inrou.hosts.filter (·.validator != x.host.validator)).filter
          w.fam.env.keepAdvert).map
          fun y => if w.fam.env.peerBound y.validator y.peer = true then y else y.withdraw := by
      show ((x.host :: w.fam.inrou.hosts.filter (·.validator != x.host.validator)).filter
          w.fam.env.keepAdvert).map
          (fun y => if w.fam.env.peerBound y.validator y.peer = true then y else y.withdraw) = _
      rw [List.filter_cons_of_pos hk, List.map_cons, if_pos hb]
    rw [hc]
    exact List.find?_cons_of_pos (by simp)

/-- A delayed advert never replaces a row that was signed at the same time or later. -/
theorem delayed_refused {a x} {w w' : W} {y : Host}
    (hy : w.fam.inrou.hosts.find? (·.validator == a) = some y)
    (hle : x.host.advertisedAt ≤ y.advertisedAt) : (exec a x).run w ≠ .ok ((), w') := fun h =>
  absurd ((fenced h).2.2 y hy) (Nat.not_lt.2 hle)

/-- A heartbeat changes only the advertising host. No stale sweep runs in this branch. -/
theorem refresh_keeps {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hh : refreshOnly w.fam x.host = true) :
    w'.fam = putHost w.fam x.host ∧ (PlacementsCurrent w.fam → PlacementsCurrent w'.fam) := by
  obtain ⟨_, _, _, _, _, _, _, s, hs, rfl⟩ := (ok ..).1 h
  unfold after at hs
  rw [if_pos hh] at hs
  cases hs
  exact ⟨rfl, fun hc => hc⟩

/-- A full reconciliation sweeps stale adverts, former revisions and expired leases. -/
theorem reconciled {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    refreshOnly w.fam x.host = false →
    PlacementsCurrent w'.fam ∧ w'.fam.svc = w.fam.svc ∧ w'.fam.seq = w.fam.seq ∧
      ∀ y ∈ w'.fam.inrou.hosts, y.canHost w.fam.env.nowMs = true →
        w.fam.env.peerBound y.validator y.peer = true := by
  intro hh
  obtain ⟨_, _, _, _, _, _, _, s, hs, rfl⟩ := (ok ..).1 h
  simp only [after, hh, Bool.false_eq_true, if_false] at hs
  obtain ⟨_, e2, e3, _⟩ := reconcile_frame hs
  exact ⟨reconcile_current hs, e3, e2, fun y hy hc => (reconcile_hosts hs y hy hc).2⟩
end Advertise

namespace Withdraw
structure Args where
  validator : AccountId
  /-- Signing time of the advert to withdraw. -/
  advertisedAt : Nat
  signed : AccountId → Bool

/-- The retained advert, when it is the one that the withdrawal names and has not ended. -/
def named (s : State) (x : Args) : Option Host :=
  (s.inrou.hosts.find? (·.validator == x.validator)).filter fun h =>
    h.advertisedAt == x.advertisedAt && !h.withdrawn

theorem named_spec {s : State} {x : Args} {h : Host} (hn : named s x = some h) :
    s.inrou.hosts.find? (·.validator == x.validator) = some h ∧
      h.advertisedAt = x.advertisedAt ∧ h.withdrawn = false := by
  unfold named at hn
  rw [Option.filter_eq_some_iff] at hn
  simpa using hn

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  runtimeAuthority a
  let w ← view
  require (w.fam.env.activeValidator a) .unauthorized
  require (x.validator == a) .malformed
  require (x.signed a) .verification
  let h ← expect (named w.fam x) .policy
  let s ← expect (putHost w.fam h.withdraw).reconcile .policy
  setFam s

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  (w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true) ∧
  w.fam.env.activeValidator a = true ∧ x.validator = a ∧ x.signed a = true ∧
  ∃ h, named w.fam x = some h ∧
  ∃ s, (putHost w.fam h.withdraw).reconcile = some s ∧ w' = { w with fam := s }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step, runtimeAuthority_ok]
theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [runtimeAuthority_within]
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.env.activeValidator a = true ∧ x.validator = a ∧ x.signed a = true := by
  obtain ⟨_, h1, h2, h3, _⟩ := (ok ..).1 h
  exact ⟨h1, h2, h3⟩

/-- A withdrawal ends exactly the advert that it names. A delayed one leaves a newer advert alone. -/
theorem names_last {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    ∃ y, w.fam.inrou.hosts.find? (·.validator == a) = some y ∧
      y.advertisedAt = x.advertisedAt ∧ y.withdrawn = false := by
  obtain ⟨_, _, e, _, y, hn, _⟩ := (ok ..).1 h
  subst e
  exact ⟨y, named_spec hn⟩

/-- The host can no longer hold replicas, the placements are reconciled, and the signing time stays
as the watermark for the next advert while an older one could still be live. -/
theorem ended {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    (∀ y ∈ w'.fam.inrou.hosts, y.validator = a → y.canHost w.fam.env.nowMs = false) ∧
      PlacementsCurrent w'.fam ∧ w'.fam.seq = w.fam.seq ∧
      (w.fam.env.nowMs < x.advertisedAt + maxAdvertMs →
        ∃ y ∈ w'.fam.inrou.hosts, y.validator = a ∧ y.advertisedAt = x.advertisedAt) := by
  obtain ⟨_, _, e, _, g, hn, s, hs, rfl⟩ := (ok ..).1 h
  subst e
  obtain ⟨hf, hat, _⟩ := named_spec hn
  have hg : g.validator = x.validator := by simpa using List.find?_some hf
  refine ⟨fun y hy hya => ?_, reconcile_current hs, (reconcile_frame hs).2.1, fun hlt => ?_⟩
  · cases hc : y.canHost w.fam.env.nowMs with
    | false => rfl
    | true =>
      rcases List.mem_cons.1 (show y ∈ g.withdraw :: w.fam.inrou.hosts.filter
        (·.validator != g.withdraw.validator) from (reconcile_hosts hs y hy hc).1) with rfl | hm
      · rw [Host.withdraw_ended] at hc; cases hc
      · have := (List.mem_filter.1 hm).2
        rw [bne_iff_ne] at this
        exact absurd (hya.trans hg.symm) this
  · obtain ⟨y, hy, h1, h2⟩ := reconcile_watermark hs g.withdraw
      (show g.withdraw ∈ g.withdraw :: _ from List.mem_cons_self)
      (Or.inr (by simp [Host.withdrawn, Host.withdraw])) (by
        show decide (g.advertisedAt + maxAdvertMs ≤ w.fam.env.nowMs) = false
        rw [hat]; exact decide_eq_false (by omega))
    exact ⟨y, hy, h1.trans hg, h2.trans hat⟩
end Withdraw

namespace Reconcile
def exec (a : AccountId) : Prog State Unit := do
  runtimeAuthority a
  let w ← view
  let s ← expect w.fam.reconcile .policy
  setFam s

theorem ok (a) (w w' : W) : (exec a).run w = .ok ((), w') ↔
    (w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true) ∧
    ∃ s, w.fam.reconcile = some s ∧ w' = { w with fam := s } := by
  isi_ok [exec, runtimeAuthority_ok]
theorem within (a) : (exec a).Within Effects.tables := by
  unfold exec; effects [runtimeAuthority_within]
theorem authority {a} {w w' : W} (h : (exec a).run w = .ok ((), w')) :
    w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true := ((ok ..).1 h).1
theorem reconciled {a} {w w' : W} (h : (exec a).run w = .ok ((), w')) :
    PlacementsCurrent w'.fam ∧ w'.fam.svc = w.fam.svc ∧ w'.fam.seq = w.fam.seq := by
  obtain ⟨_, s, hs, rfl⟩ := (ok ..).1 h
  exact ⟨reconcile_current hs, (reconcile_frame hs).2.2.1, (reconcile_frame hs).2.1⟩

/-- Both owners preserve exactly the same eligible hosts. They differ in what remains
of expired or unbound adverts. A missing or invalid binding cannot authorize a sweep. -/
theorem retention {a} {w w' : W} (h : (exec a).run w = .ok ((), w')) :
    w.fam.env.inrouWatermarks ≠ none ∧
    (∀ x : Host, x.canHost w.fam.env.nowMs = true →
      (x ∈ w'.fam.inrou.hosts ↔
        x ∈ w.fam.inrou.hosts ∧ w.fam.env.peerBound x.validator x.peer = true)) ∧
    (w.fam.env.inrouWatermarks = some false →
      ∀ x ∈ w'.fam.inrou.hosts, x ∈ w.fam.inrou.hosts ∧ (x.withdrawn = true ∨
        (x.canHost w.fam.env.nowMs = true ∧ w.fam.env.peerBound x.validator x.peer = true))) ∧
    (∀ x ∈ w.fam.inrou.hosts, (w.fam.env.inrouWatermarks = some true ∨ x.withdrawn = true) →
      x.lapsed w.fam.env.nowMs = false →
      ∃ y ∈ w'.fam.inrou.hosts, y.validator = x.validator ∧ y.advertisedAt = x.advertisedAt) := by
  obtain ⟨_, s, hs, rfl⟩ := (ok ..).1 h
  refine ⟨?_, ?_, reconcile_baseline hs, reconcile_watermark hs⟩
  · intro bad
    rw [reconcile_invalid (s := w.fam) bad] at hs
    cases hs
  · intro x hc
    exact ⟨fun hx => reconcile_hosts hs x hx hc,
      fun hx => reconcile_keeps_live hs x hx.1 hc hx.2⟩

/-- All retained replicas count against capacity before new selection. Each keeps its
validator, peer, ISA and incarnation, even while the service is unavailable. -/
theorem keeps_hosts {a} {w w' : W} (h : (exec a).run w = .ok ((), w')) :
    ∃ cs reserved, w.fam.contexts = some cs ∧ reserveAll cs (fun _ => {}) = some reserved ∧
      (∀ v, (reserved v).replicas =
        ((cs.flatMap Ctx.retained).filter (·.validator == v)).length) ∧
      ∀ c ∈ cs, ∀ slot p, 1 ≤ slot → slot ≤ c.bundle.replicas →
      c.previous slot = some p → ∃ m m' rec, w.fam.placeService reserved m c = some (m', rec) ∧
        ∃ q ∈ rec.placements, q.validator = p.validator ∧ q.peer = p.peer ∧
          q.incarnation = p.incarnation ∧ q.isa = p.isa ∧ q.slot = p.slot ∧
          (c.serving = false → q.available = false) := by
  obtain ⟨_, s, hs, rfl⟩ := (ok ..).1 h
  obtain ⟨cs, reserved, rs, hc, hr, hp, _, _⟩ := reconcile_spec hs
  refine ⟨cs, reserved, hc, hr, ?_, ?_⟩
  · intro v
    simpa using reserveAll_count v hr
  intro c hcm slot p h1 h2 hprev
  suffices hh : ∀ (cs : List Ctx) (m : UsageMap) (rs : List PlacementRecord),
      w.fam.placeAll reserved cs m = some rs → c ∈ cs →
      ∃ m₀ m' rec, w.fam.placeService reserved m₀ c = some (m', rec) by
    obtain ⟨m, m', rec, hrec⟩ := hh cs reserved rs hp hcm
    refine ⟨m, m', rec, hrec, _, placeService_retains hrec h1 h2 hprev,
      rfl, rfl, rfl, rfl, rfl, ?_⟩
    intro hstop
    simp [hstop]
  intro cs
  induction cs with
  | nil => intro _ _ _ hm; cases hm
  | cons c' cs ih =>
    intro m rs hpa hm
    unfold State.placeAll at hpa
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at hpa
    obtain ⟨⟨m', rec⟩, h0, rest, hrest, _⟩ := hpa
    rcases List.mem_cons.1 hm with rfl | hm
    · exact ⟨m, m', rec, h0⟩
    · exact ih _ _ hrest hm
end Reconcile

isi "soracloud::AdvertiseSoracloudInrouHost" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::AdvertiseSoracloudInrouHost {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_soracloud_runtime_authority(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn is_active_public_lane_validator(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn soracloud_validator_has_active_peer_binding(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_inrou_host_capability(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_newer_live_inrou_host_advert(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn inrou_host_heartbeat_only(",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const INROU_WATERMARKS:",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn inrou_watermarks_enabled(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn selected(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn checked_binding<'a>(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn native_module(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraInrouHostCapabilityRecordV1 {"]
  model := Advertise.exec
  characterization := [Advertise.ok]
  effects := [Advertise.within]
  authority := [Advertise.authority]
  invariant := [Advertise.fenced, Advertise.stored, Advertise.delayed_refused, Advertise.reconciled,
    Advertise.refresh_keeps]

isi "soracloud::WithdrawSoracloudInrouHost" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::WithdrawSoracloudInrouHost {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_inrou_host_withdraw_provenance(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraInrouHostCapabilityRecordV1 {",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const INROU_WATERMARKS:",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn inrou_watermarks_enabled(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn selected(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn checked_binding<'a>(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn native_module(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements("]
  model := Withdraw.exec
  characterization := [Withdraw.ok]
  effects := [Withdraw.within]
  authority := [Withdraw.authority]
  invariant := [Withdraw.names_last, Withdraw.ended]

isi "soracloud::ReconcileSoracloudInrouPlacements" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::ReconcileSoracloudInrouPlacements {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn record_inrou_service_placement(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraInrouHostCapabilityRecordV1 {",
    "crates/iroha_core/src/runtime/catalog/additions.rs::pub const INROU_WATERMARKS:",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::pub(crate) fn inrou_watermarks_enabled(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn selected(",
    "crates/iroha_core/src/runtime/catalog/single_rebind.rs::fn checked_binding<'a>(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn native_module(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn retain_inrou_replica_placement_for_lease(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn select_inrou_replica_placement(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn inrou_replica_selection_digest(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn inrou_bundle_per_replica_storage_bytes(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn exact_inrou_placement_host_is_eligible(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn active_inrou_service_versions("]
  model := Reconcile.exec
  characterization := [Reconcile.ok]
  effects := [Reconcile.within]
  authority := [Reconcile.authority]
  invariant := [Reconcile.reconciled, Reconcile.retention, Reconcile.keeps_hosts]

end Iroha.Isi.Soracloud.InrouHost
