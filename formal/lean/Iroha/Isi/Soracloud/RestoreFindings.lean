import Iroha.Isi.Soracloud.RolloutStep
import Iroha.Isi.Soracloud.AppInfra
import Iroha.Isi.Soracloud.Receipts
import Iroha.Isi.Soracloud.AgentReach
import Iroha.Isi.Soracloud.ModelEntry
import Iroha.Isi.Soracloud.LeaseUsage

/-!
# Writer states that world restore rejects

`crates/iroha_core/src/state/deserialize_world.rs` re-validates the soracloud tables when a world is
restored. Each predicate below is one of its checks; each theorem shows that an ordinary successful
instruction leaves a state on which the check fails.
-/

namespace Iroha.Isi.Soracloud.RestoreFindings
open Receipts.SetRuntime (RuntimeCurrent)
open AppInfra (AppsCurrent refOk)
open Model

/-! ## Runtime rows and topologies after a version change -/

/-- A row that named the old revision is not current once the version changed. -/
theorem runtime_stale {s s' : State} {sv : Nat} {r : RuntimeState} {d d' : Deployment}
    (hc : RuntimeCurrent s) (hr : s.svc.runtime sv = some r) (hr' : s'.svc.runtime sv = some r)
    (hd : s.deployment sv = some d) (hd' : s'.deployment sv = some d') (hv : d'.version ≠ d.version) :
    ¬ RuntimeCurrent s' := by
  intro h
  obtain ⟨e, he, hev⟩ := h sv r hr'
  obtain ⟨f, hf, hfv⟩ := hc sv r hr
  rw [hd'] at he; cases he
  rw [hd] at hf; cases hf
  exact hv (hev.trans hfv.symm)

/-- FINDING. An upgrade leaves the published runtime row at the previous revision. -/
theorem upgrade_runtime_counterexample {a x} {w w' : W} {r : RuntimeState}
    (h : (Upgrade.exec a x).run w = .ok ((), w')) (hc : RuntimeCurrent w.fam)
    (hr : w.fam.svc.runtime x.bundle.service = some r) : ¬ RuntimeCurrent w'.fam := by
  obtain ⟨d, d', hd, hd', _, hv, _⟩ := Upgrade.advances h
  refine runtime_stale hc hr ?_ hd hd' hv
  obtain ⟨_, _, _, q, hq, rfl⟩ := (Upgrade.ok ..).1 h
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, hs, _⟩ := hq
  obtain ⟨_, _, hsvc, _⟩ := Upgrade.place_frame hs
  show q.placed.svc.runtime _ = _
  rw [hsvc]; exact hr

/-- FINDING. A rollback leaves the published runtime row at the abandoned revision. -/
theorem rollback_runtime_counterexample {a x} {w w' : W} {r : RuntimeState}
    (h : (Iroha.Isi.Soracloud.Rollback.exec a x).run w = .ok ((), w')) (hc : RuntimeCurrent w.fam)
    (hr : w.fam.svc.runtime x.service = some r) : ¬ RuntimeCurrent w'.fam := by
  obtain ⟨d, d', hd, hd', hv, hne, _⟩ := Iroha.Isi.Soracloud.Rollback.advances h
  refine runtime_stale hc hr ?_ hd hd' (hv ▸ hne)
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ :=
    (Iroha.Isi.Soracloud.Rollback.ok ..).1 h
  exact hr

/-- FINDING. An automatic rollout rollback leaves the runtime row at the failed candidate. -/
theorem rollout_runtime_counterexample {a x} {w w' : W} {r : RuntimeState} {d d' : Deployment}
    (h : (Advance.exec a x).run w = .ok ((), w')) (hc : RuntimeCurrent w.fam)
    (hr : w.fam.svc.runtime x.service = some r) (hd : w.fam.deployment x.service = some d)
    (hd' : w'.fam.deployment x.service = some d') (hv : d'.version ≠ d.version) :
    ¬ RuntimeCurrent w'.fam := by
  refine runtime_stale hc hr ?_ hd hd' hv
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (Advance.ok ..).1 h
  exact hr

/-- FINDING. An upgrade of a service that an application topology names leaves that topology
pointing at an inactive revision. -/
theorem upgrade_topology_counterexample {a x} {w w' : W} {app : Nat} {st : AppState} {r : ServiceRef}
    (h : (Upgrade.exec a x).run w = .ok ((), w')) (hc : AppsCurrent w.fam)
    (ha : w.fam.svc.apps app = some st) (hr : r ∈ st.services) (hs : r.service = x.bundle.service) :
    ¬ AppsCurrent w'.fam := by
  obtain ⟨d, d', hd, hd', _, hv, _⟩ := Upgrade.advances h
  intro hc'
  have happ : w'.fam.svc.apps app = some st := by
    obtain ⟨_, _, _, q, hq, rfl⟩ := (Upgrade.ok ..).1 h
    obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, hp, _⟩ := hq
    obtain ⟨_, _, hsvc, _⟩ := Upgrade.place_frame hp
    show q.placed.svc.apps _ = _
    rw [hsvc]; exact ha
  have h1 := hc app st ha r hr
  have h2 := hc' app st happ r hr
  unfold refOk at h1 h2
  rw [hs, hd] at h1
  rw [hs, hd'] at h2
  simp only [Bool.and_eq_true, beq_iff_eq] at h1 h2
  exact hv (h2.1.1.1.trans h1.1.1.1.symm)

/-! ## Consumed training artifacts -/

/-- Every artifact event is the exact projection of its artifact. -/
def ArtifactProjection (s : State) : Prop := ∀ e ∈ s.models.artifactEvents,
  ∃ r, getArtifact s.models.artifacts (e.service, e.artifact) = some r ∧ e.consumed = r.consumed

/-- FINDING. Registering a weight consumes the training artifact without a new artifact event, so the
registration event of the artifact stops matching it, permanently. -/
theorem weight_projection_counterexample {a x} {w w' : W} {e : ArtifactEvent}
    (h : (RegisterWeight.exec a x).run w = .ok ((), w')) (hc : CurrentExists w.fam.models)
    (he : e ∈ w.fam.models.artifactEvents) (h1 : e.service = x.service) (h2 : e.artifact = x.job)
    (h3 : e.consumed = none) : ¬ ArtifactProjection w'.fam := by
  obtain ⟨_, _, _, ⟨r', hr', hcons⟩, _⟩ := RegisterWeight.registers h hc
  intro hp
  have hmem : e ∈ w'.fam.models.artifactEvents := by
    obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, rfl⟩ := (RegisterWeight.ok ..).1 h
    exact he
  obtain ⟨r, hr, hcr⟩ := hp e hmem
  rw [h1, h2, hr'] at hr; cases hr
  rw [h3, hcons] at hcr; cases hcr

/-- The unconsumed registration event is exactly what `RegisterSoracloudModelArtifact` writes. -/
theorem artifact_event_unconsumed {a x} {w w' : W}
    (h : (RegisterArtifact.exec a x).run w = .ok ((), w')) :
    ∃ e ∈ w'.fam.models.artifactEvents, e.service = x.service ∧ e.artifact = x.job ∧
      e.consumed = none := by
  obtain ⟨_, _, _, n, _, d, _, _, _, rfl⟩ := (RegisterArtifact.ok ..).1 h
  exact ⟨_, List.mem_cons_self, rfl, rfl, rfl⟩

/-! ## Wallet request ids -/

/-- Request events carry the canonical id of their own sequence (`<apartment>:wallet:<sequence>`);
approvals carry it too or resolve an earlier request with the same id. -/
def WalletCanonical (canon : Nat → Nat → Nat) (s : State) : Prop := ∀ e ∈ s.agents.events,
  (e.action = .walletRequested → e.requestId = some (canon e.apartment e.seq)) ∧
  (e.action = .walletApproved → e.requestId = some (canon e.apartment e.seq) ∨
    ∃ e' ∈ s.agents.events, e'.seq < e.seq ∧ e'.action = .walletRequested ∧
      e'.apartment = e.apartment ∧ e'.requestId = e.requestId)

/-- FINDING. Any other request id, which the handler accepts, makes the history unrestorable. -/
theorem wallet_id_counterexample {canon : Nat → Nat → Nat} {a x} {w w' : W}
    (h : (Agent.Request.exec a x).run w = .ok ((), w')) (hk : Agent.Keyed w.fam)
    (hid : x.id ≠ canon x.apartment (w.fam.seq + 1)) : ¬ WalletCanonical canon w'.fam := by
  obtain ⟨_, _, _, _, d, _, sp, _, _, n, hn, r, hr, hu, _, _, l, _, _, _, t, _, _, _, rfl⟩ :=
    (Agent.Request.ok ..).1 h
  have hname := hk _ _ hr
  have hn' := (State.next_eq hn).2
  simp only [Bool.or_eq_false_iff] at hu
  intro hc
  have hev := hc (Agent.Request.ev w.fam r x d n) List.mem_cons_self
  have happ : (Agent.Request.ev w.fam r x d n).apartment = x.apartment := hname
  have hseq : (Agent.Request.ev w.fam r x d n).seq = w.fam.seq + 1 := hn'
  have hrid : (Agent.Request.ev w.fam r x d n).requestId = some x.id := rfl
  rw [happ, hseq, hrid] at hev
  have hact : (Agent.Request.ev w.fam r x d n).action = Agent.Request.action r := rfl
  rw [hact] at hev
  unfold Agent.Request.action at hev
  by_cases hauto : r.can Agent.walletAutoApprove = true
  · rw [if_pos hauto] at hev
    rcases hev.2 rfl with he | ⟨e', he', hlt, hreq, hap, hsame⟩
    · exact hid (Option.some.inj he)
    · rcases List.mem_cons.1 he' with rfl | he'
      · exact absurd hlt (by rw [hseq]; exact Nat.lt_irrefl _)
      · have hfalse := hu.2
        unfold Agent.usedBefore at hfalse
        rw [List.any_eq_false] at hfalse
        exact hfalse e' he' (by simp [hap, hsame, hreq])
  · rw [if_neg hauto] at hev
    exact hid (Option.some.inj (hev.1 rfl))

/-! ## Reports after the assignment ended -/

/-- FINDING. The per-block egress allowance of a former reporter keeps accruing after its assignment
ended: one terminal report may add up to one gibibyte for every block since its last report. -/
theorem former_reporter_counterexample (c : Checkpoint) (height : Nat) (hopen : c.final = false)
    (hmax : (height - c.updatedAt) * maxEgressPerBlock ≤ maxU64) :
    Usage.updateOk { service := 0, version := c.version, slot := c.placement.slot
                     incarnation := c.placement.incarnation, epoch := c.epoch
                     started := c.placement.leaseStarted
                     bytes := c.bytes + (height - c.updatedAt) * maxEgressPerBlock
                     final := true, nonblank := true, single := true } c false height = true := by
  simp [Usage.updateOk, hopen, Nat.min_eq_left hmax]

end Iroha.Isi.Soracloud.RestoreFindings
