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
def dropHost (s : State) (a : AccountId) : State :=
  withHosts s (s.inrou.hosts.filter (·.validator != a))

namespace Advertise
structure Args where
  host : Host
  signed : AccountId → Bool

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  runtimeAuthority a
  let w ← view
  require (w.fam.env.activeValidator a) .unauthorized
  require (x.host.validator == a) .malformed
  require x.host.valid .malformed
  require (w.fam.env.peerBound a x.host.peer) .policy
  require (x.signed a) .verification
  let s ← expect (putHost w.fam x.host).reconcile .policy
  setFam s

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  (w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true) ∧
  w.fam.env.activeValidator a = true ∧ x.host.validator = a ∧ x.host.valid = true ∧
  w.fam.env.peerBound a x.host.peer = true ∧ x.signed a = true ∧
  ∃ s, (putHost w.fam x.host).reconcile = some s ∧ w' = { w with fam := s }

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

/-- Afterwards placements name only active revisions and every stored advert is live. -/
theorem reconciled {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    PlacementsCurrent w'.fam ∧ w'.fam.svc = w.fam.svc ∧ w'.fam.seq = w.fam.seq ∧
      ∀ y ∈ w'.fam.inrou.hosts, w.fam.env.peerBound y.validator y.peer = true ∧
        y.canHost w.fam.env.nowMs = true := by
  obtain ⟨_, _, _, _, _, _, s, hs, rfl⟩ := (ok ..).1 h
  obtain ⟨_, e2, e3, _⟩ := reconcile_frame hs
  exact ⟨reconcile_current hs, e3, e2, fun y hy => ⟨(reconcile_hosts hs y hy).2.2,
    (reconcile_hosts hs y hy).2.1⟩⟩
end Advertise

namespace Withdraw
structure Args where
  validator : AccountId
  signed : AccountId → Bool

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  runtimeAuthority a
  let w ← view
  require (w.fam.env.activeValidator a) .unauthorized
  require (x.validator == a) .malformed
  require (x.signed a) .verification
  let s ← expect (dropHost w.fam x.validator).reconcile .policy
  setFam s

def Step (a : AccountId) (x : Args) (w w' : W) : Prop :=
  (w.authz.holds a manage = true ∨ w.fam.env.activeValidator a = true) ∧
  w.fam.env.activeValidator a = true ∧ x.validator = a ∧ x.signed a = true ∧
  ∃ s, (dropHost w.fam x.validator).reconcile = some s ∧ w' = { w with fam := s }

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔ Step a x w w' := by
  isi_ok [exec, Step, runtimeAuthority_ok]
theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [runtimeAuthority_within]
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.env.activeValidator a = true ∧ x.validator = a ∧ x.signed a = true := by
  obtain ⟨_, h1, h2, h3, _⟩ := (ok ..).1 h
  exact ⟨h1, h2, h3⟩

/-- The advert is gone and the placements are reconciled. -/
theorem removed {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    (∀ y ∈ w'.fam.inrou.hosts, y.validator ≠ a) ∧ PlacementsCurrent w'.fam ∧
      w'.fam.seq = w.fam.seq := by
  obtain ⟨_, _, e, _, s, hs, rfl⟩ := (ok ..).1 h
  refine ⟨fun y hy => ?_, reconcile_current hs, (reconcile_frame hs).2.1⟩
  have := (reconcile_hosts hs y hy).1
  have := (List.mem_filter.1 (show y ∈ w.fam.inrou.hosts.filter (·.validator != x.validator) from
    this)).2
  rw [bne_iff_ne, e] at this
  exact this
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

/-- A stateful replica keeps its exact host while the lease incarnation lasts: every slot with a
placement of the current lease is placed again on the same validator, peer, ISA and incarnation. -/
theorem keeps_hosts {a} {w w' : W} (h : (exec a).run w = .ok ((), w')) :
    ∃ cs, w.fam.contexts = some cs ∧ ∀ c ∈ cs, ∀ slot p, 1 ≤ slot → slot ≤ c.bundle.replicas →
      c.previous slot = some p → ∃ m r m' rec, w.fam.placeService r m c = some (m', rec) ∧
        ∃ q ∈ rec.placements, q.validator = p.validator ∧ q.peer = p.peer ∧
          q.incarnation = p.incarnation ∧ q.isa = p.isa ∧ q.slot = p.slot := by
  obtain ⟨_, s, hs, rfl⟩ := (ok ..).1 h
  obtain ⟨cs, reserved, rs, hc, _, hp, _, _⟩ := reconcile_spec hs
  refine ⟨cs, hc, ?_⟩
  intro c hcm slot p h1 h2 hprev
  suffices hh : ∀ (cs : List Ctx) (m : UsageMap) (rs : List PlacementRecord),
      w.fam.placeAll reserved cs m = some rs → c ∈ cs →
      ∃ m₀ m' rec, w.fam.placeService reserved m₀ c = some (m', rec) by
    obtain ⟨m, m', rec, hrec⟩ := hh cs reserved rs hp hcm
    exact ⟨m, reserved, m', rec, hrec, _, placeService_retains hrec h1 h2 hprev,
      rfl, rfl, rfl, rfl, rfl⟩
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
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraInrouHostCapabilityRecordV1 {"]
  model := Advertise.exec
  characterization := [Advertise.ok]
  effects := [Advertise.within]
  authority := [Advertise.authority]
  invariant := [Advertise.reconciled]

isi "soracloud::WithdrawSoracloudInrouHost" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::WithdrawSoracloudInrouHost {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn verify_inrou_host_withdraw_provenance(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements("]
  model := Withdraw.exec
  characterization := [Withdraw.ok]
  effects := [Withdraw.within]
  authority := [Withdraw.authority]
  invariant := [Withdraw.removed]

isi "soracloud::ReconcileSoracloudInrouPlacements" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::ReconcileSoracloudInrouPlacements {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn reconcile_inrou_service_placements(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn retain_inrou_replica_placement_for_lease(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn select_inrou_replica_placement(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn exact_inrou_placement_host_is_eligible(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn active_inrou_service_versions("]
  model := Reconcile.exec
  characterization := [Reconcile.ok]
  effects := [Reconcile.within]
  authority := [Reconcile.authority]
  invariant := [Reconcile.reconciled, Reconcile.keeps_hosts]

end Iroha.Isi.Soracloud.InrouHost
