import Iroha.Isi.Soracloud.RolloutStep
import Iroha.Isi.Soracloud.AppInfra
import Iroha.Isi.Soracloud.Receipts
import Iroha.Isi.Soracloud.AgentReach
import Iroha.Isi.Soracloud.ModelEntry
import Iroha.Isi.Soracloud.LeaseUsage

/-!
# Service activation invariants and restore regressions

The runtime proofs cover revision changes. The topology, artifact and wallet counterexamples
explain why restore must check historical state at the corresponding audit sequence. These
predicates distinguish the writer's guarantees from stronger, invalid projection rules.
-/

namespace Iroha.Isi.Soracloud.RestoreFindings
open Receipts.SetRuntime (RuntimeCurrent)
open AppInfra (AppsCurrent refOk)
open Model

/-! ## Runtime rows and topologies after a version change -/

/-- An upgrade removes the old health report and preserves current observations elsewhere. -/
theorem upgrade_runtime_current {a x} {w w' : W}
    (h : (Upgrade.exec a x).run w = .ok ((), w')) (hc : RuntimeCurrent w.fam) :
    RuntimeCurrent w'.fam ∧ w'.fam.svc.runtime x.bundle.service = none := by
  obtain ⟨_, d, hd, q, hq, hw⟩ := (Upgrade.ok ..).1 h
  obtain ⟨_, hother, _⟩ := Upgrade.step_service hq hw
  obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, _, hs, _⟩ := hq
  obtain ⟨_, _, hsvc, _⟩ := Upgrade.place_frame hs
  have hr : w'.fam.svc.runtime = upd w.fam.svc.runtime x.bundle.service none := by
    rw [hw]
    change q.placed.svc.runtime = _
    rw [hsvc]
    simp only [Admit.addRevision, hd, Option.isSome_some, if_true]
  refine ⟨?_, by rw [hr, upd_same]⟩
  intro sv r hrow
  rw [hr] at hrow
  by_cases e : sv = x.bundle.service
  · rw [e, upd_same] at hrow; cases hrow
  · rw [upd_other _ _ e] at hrow
    obtain ⟨d₀, hd₀, hv⟩ := hc sv r hrow
    exact ⟨d₀, (hother sv e).trans hd₀, hv⟩

/-- A rollout that changes the active revision clears the failed candidate's health report. -/
theorem rollout_runtime_cleared {a x} {w w' : W} {d d' : Deployment}
    (h : (Advance.exec a x).run w = .ok ((), w')) (hd : w.fam.deployment x.service = some d)
    (hd' : w'.fam.deployment x.service = some d') (hv : d'.version ≠ d.version) :
    w'.fam.svc.runtime x.service = none := by
  obtain ⟨_, _, _, _, _, d₀, hd₀, _, _, _, r, _, _, n, _, q, hq, b, _, _, _, rfl⟩ := (Advance.ok ..).1 h
  rw [hd] at hd₀; cases hd₀
  obtain ⟨hservice, _, _, _, _, _, _, _, _, hcase⟩ := Advance.next_spec hq
  have hk := hservice.trans (Iroha.Isi.Soracloud.Rollback.find_service hd)
  have hdep : q.1 = d' := Option.some.inj (((deployment_commit _ _ _ _).trans (if_pos hk)).symm.trans hd')
  rcases hcase with ⟨_, heq, _⟩ | ⟨ha, _⟩
  · exact (hv (hdep ▸ heq)).elim
  · change (if q.2 = .rollback then upd w.fam.svc.runtime q.1.service none else w.fam.svc.runtime)
      x.service = none
    rw [if_pos ha, hk, upd_same]

/-- A pin describes the revision at app admission. It need not name the live tip. -/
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

/-- An invalid stronger rule would equate registration-time and current consumption. -/
def ArtifactProjection (s : State) : Prop := ∀ e ∈ s.models.artifactEvents,
  ∃ r, getArtifact s.models.artifacts (e.service, e.artifact) = some r ∧ e.consumed = r.consumed

/-- Registration is immutable. Consumption is established by the linked weight event. -/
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

/-- An invalid stronger rule would derive client-signed IDs from the later audit sequence. -/
def WalletCanonical (canon : Nat → Nat → Nat) (s : State) : Prop := ∀ e ∈ s.agents.events,
  (e.action = .walletRequested → e.requestId = some (canon e.apartment e.seq)) ∧
  (e.action = .walletApproved → e.requestId = some (canon e.apartment e.seq) ∨
    ∃ e' ∈ s.agents.events, e'.seq < e.seq ∧ e'.action = .walletRequested ∧
      e'.apartment = e.apartment ∧ e'.requestId = e.requestId)

/-- The signed request ID need not equal a sequence-derived ID. -/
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

/-- A former reporter can only close an open checkpoint, with at most one outstanding block. -/
theorem former_reporter_bound {x : Usage.Report} {c : Checkpoint} {height : Nat}
    (h : Usage.updateOk x c false height = true) :
    x.final = true ∧ c.final = false ∧ x.bytes - c.bytes ≤ maxEgressPerBlock := by
  have ho := h
  simp only [Usage.updateOk, Bool.false_or, Bool.and_eq_true, Bool.not_eq_true'] at ho
  obtain ⟨hf, hc⟩ := ho.1.2
  exact ⟨hf, hc, Nat.le_trans (Usage.terminal_bound h hf)
    (by simpa using Nat.mul_le_mul_right maxEgressPerBlock (Nat.min_le_right (height - c.updatedAt) 1))⟩

end Iroha.Isi.Soracloud.RestoreFindings
