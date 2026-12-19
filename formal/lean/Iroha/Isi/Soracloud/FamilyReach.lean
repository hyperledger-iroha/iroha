import Iroha.Isi.Soracloud.Family
import Iroha.Isi.Soracloud.HfLog

/-! # Reachability of the whole family -/

namespace Iroha.Isi.Soracloud

/-- Invariants of every sub-family, together. -/
structure Good (s : State) : Prop where
  inv : Inv s
  hf : Hf.Good s.hf
  agents : Agent.Good s
  jobs : Training.Safe s
  models : Model.CurrentExists s.models

/-- What a step outside a sub-family leaves alone. -/
theorem Agent.Good.frame {s s' : State} (h : Agent.Good s) (e : s'.agents = s.agents)
    (hs : s.seq ≤ s'.seq) : Agent.Good s' := fun k r hr =>
  (h k r (e ▸ hr)).later hs rfl rfl rfl rfl rfl rfl rfl

/-- A step that leaves shared leases, apartments and models alone. -/
theorem Good.rest {s s' : State} (h : Good s) (hi : Inv s') (hs : s.seq ≤ s'.seq)
    (e1 : s'.hf = s.hf) (e2 : s'.agents = s.agents) (e3 : s'.models = s.models) : Good s' :=
  ⟨hi, e1 ▸ h.hf, h.agents.frame e2 hs, by unfold Training.Safe Training.Good; rw [e3]; exact h.jobs,
    e3 ▸ h.models⟩

theorem service_step {w w' : W} {d : Deployment} {e : ServiceEvent} (h : Good w.fam)
    (hw : w'.fam = w.fam.commitService d e) (hle : w.fam.seq ≤ e.seq) (hd : w.fam.svc.taira = false → d.fhe = []) :
    Good w'.fam ∧ w.fam.seq ≤ w'.fam.seq := by
  rw [hw]
  exact ⟨h.rest (h.inv.service hle hd) hle rfl rfl rfl, hle⟩

theorem place_step {w w' : W} {s : State} (h : Good w.fam) (hw : w'.fam = s)
    (e1 : s.seq = w.fam.seq) (e2 : s.svc = w.fam.svc) (e3 : s.hf = w.fam.hf)
    (e4 : s.agents = w.fam.agents) (e5 : s.models = w.fam.models) :
    Good w'.fam ∧ w.fam.seq ≤ w'.fam.seq := by
  rw [hw]
  exact ⟨h.rest (h.inv.placed e1 e2 e3 e4 e5) (Nat.le_of_eq e1.symm) e3 e4 e5, Nat.le_of_eq e1.symm⟩

/-- Every step preserves the invariant and never lowers the sequence. -/
theorem Step.good {w w' : W} (hs : Step w w') (h : Good w.fam) :
    Good w'.fam ∧ w.fam.seq ≤ w'.fam.seq := by
  cases hs with
  | setConfig h' =>
    obtain ⟨_, _, n, hn, d, hd, b, _, g, _, _, _, _, _, rfl⟩ := (Materials.SetConfig.ok ..).1 h'
    have hf := h.inv.fhe.get hd
    exact service_step h rfl (next_le hn) hf
  | deleteConfig h' =>
    obtain ⟨_, _, n, hn, d, hd, b, _, g, _, _, _, _, _, rfl⟩ := (Materials.DeleteConfig.ok ..).1 h'
    have hf := h.inv.fhe.get hd
    exact service_step h rfl (next_le hn) hf
  | setSecret h' =>
    obtain ⟨_, _, _, n, hn, d, hd, b, _, g, _, _, _, _, _, rfl⟩ := (Materials.SetSecret.ok ..).1 h'
    have hf := h.inv.fhe.get hd
    exact service_step h rfl (next_le hn) hf
  | deleteSecret h' =>
    obtain ⟨_, _, _, n, hn, d, hd, b, _, g, _, _, _, _, _, rfl⟩ := (Materials.DeleteSecret.ok ..).1 h'
    have hf := h.inv.fhe.get hd
    exact service_step h rfl (next_le hn) hf
  | deploy h' =>
    obtain ⟨_, _, _, _, n, hn, cg, _, sg, _, _, l, _, v, _, _, _, s, hs, _, rfl⟩ := (Deploy.ok ..).1 h'
    obtain ⟨_, e2, e3, e4, e5, e6⟩ := Deploy.place_frame hs
    exact ⟨h.rest (h.inv.admitted ⟨e2, e3, e4, e5, e6⟩ (next_le hn) (fun _ => rfl)) (next_le hn) e4 e5 e6,
      next_le hn⟩
  | upgrade h' =>
    obtain ⟨_, d, hd, q, hq, rfl⟩ := (Upgrade.ok ..).1 h'
    obtain ⟨_, _, _, _, _, _, _, hn, _, _, _, _, _, _, _, _, _, hs, _⟩ := hq
    obtain ⟨_, e2, e3, e4, e5, e6⟩ := Upgrade.place_frame hs
    have hf := h.inv.fhe.get hd
    exact ⟨h.rest (h.inv.admitted (d := q.row _ d) ⟨e2, e3, e4, e5, e6⟩ (next_le hn) hf)
      (next_le hn) e4 e5 e6, next_le hn⟩
  | rollback h' =>
    obtain ⟨_, _, d, hd, _, _, cur, _, b, _, _, _, _, p, _, n, hn, l, _, v, _, _, _, placed, hs, rfl⟩ :=
      (Rollback.ok ..).1 h'
    have hf := h.inv.fhe.get hd
    obtain ⟨_, hseq, hsvc, hhf, ha, hm⟩ := Upgrade.place_frame hs
    have hle : w.fam.seq ≤ placed.seq := by rw [hseq]; exact next_le hn
    refine ⟨h.rest (Inv.placed ?_ hseq hsvc hhf ha hm) hle hhf ha hm, hle⟩
    exact h.inv.service (next_le hn) hf
  | rollout h' =>
    obtain ⟨_, _, _, _, _, d, hd, _, _, _, r, _, _, n, hn, q, hq, b, _, _, _, rfl⟩ := (Advance.ok ..).1 h'
    refine service_step h rfl (next_le hn) ?_
    have hf := h.inv.fhe.get hd
    unfold Advance.next at hq
    split at hq
    · split at hq
      · cases hq
      · cases hq; exact hf
    · split at hq
      · cases hq; exact hf
      · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.pure_def,
          Option.some.injEq] at hq
        obtain ⟨_, _, _, _, _, _, _, _, rfl⟩ := hq
        exact hf
  | deployApp h' =>
    obtain ⟨_, _, _, _, _, _, n, hn, rfl⟩ := (AppInfra.DeployApp.ok ..).1 h'
    exact ⟨h.rest ⟨h.inv.fresh.grow (next_le hn) keep
      (added (f := AppEvent.seq) (Nat.le_refl _)) keep keep keep keep keep, h.inv.fhe⟩
      (next_le hn) rfl rfl rfl, next_le hn⟩
  | upgradeApp h' =>
    obtain ⟨_, _, _, st, _, _, _, _, _, n, hn, rev, _, rfl⟩ := (AppInfra.UpgradeApp.ok ..).1 h'
    exact ⟨h.rest ⟨h.inv.fresh.grow (next_le hn) keep
      (added (f := AppEvent.seq) (Nat.le_refl _)) keep keep keep keep keep, h.inv.fhe⟩
      (next_le hn) rfl rfl rfl, next_le hn⟩
  | mutate h' =>
    obtain ⟨_, _, _, _, n, hn, _, d, _, _, _, b, _, _, _, es, _, _, rfl⟩ := (StateMutation.ok ..).1 h'
    exact ⟨h.rest ⟨h.inv.fresh.grow (next_le hn) (added (f := ServiceEvent.seq) (Nat.le_refl _))
      keep keep keep keep keep keep, h.inv.fhe⟩ (next_le hn) rfl rfl rfl, next_le hn⟩
  | registerFhe h' =>
    obtain ⟨_, _, _, _, ht, _, _, _, _, n, hn, _, _, _, _, _, _, _, _, _, rfl⟩ :=
      (Fhe.Register.ok ..).1 h'
    exact service_step h rfl (next_le hn) (fun hp => by simp [ht] at hp)
  | rotateFhe h' =>
    obtain ⟨_, _, _, _, ht, _, _, _, _, n, hn, _, _, _, _, _, _, _, _, _, rfl⟩ :=
      (Fhe.Rotate.ok ..).1 h'
    exact service_step h rfl (next_le hn) (fun hp => by simp [ht] at hp)
  | runFhe h' =>
    obtain ⟨_, _, _, _, _, _, _, _, _, _, _, _, _, n, hn, _, _, _, _, _, _, _, _, rfl⟩ :=
      (Fhe.Run.ok ..).1 h'
    exact ⟨h.rest ⟨h.inv.fresh.grow (next_le hn) (added (f := ServiceEvent.seq) (Nat.le_refl _))
      keep keep keep keep keep keep, h.inv.fhe⟩ (next_le hn) rfl rfl rfl, next_le hn⟩
  | revokeFhe h' =>
    obtain ⟨_, _, _, _, _, n, hn, _, _, _, _, _, _, _, _, _, rfl⟩ := (Fhe.Revoke.ok ..).1 h'
    exact service_step h rfl (next_le hn) (fun hp =>
      absurd h' (Fhe.Revoke.refused_when_empty fun _ hd => h.inv.fhe.get hd hp))
  | decryption h' =>
    obtain ⟨_, _, _, n, hn, d, _, _, _, b, _, _, _, _, _, _, rfl⟩ := (Decryption.ok ..).1 h'
    exact ⟨h.rest ⟨h.inv.fresh.grow (next_le hn) (added (f := ServiceEvent.seq) (Nat.le_refl _))
      keep keep keep keep keep keep, h.inv.fhe⟩ (next_le hn) rfl rfl rfl, next_le hn⟩
  | advertise h' =>
    obtain ⟨_, _, _, _, _, _, s, hs, rfl⟩ := (InrouHost.Advertise.ok ..).1 h'
    obtain ⟨_, e2, e3, e4, e5, e6⟩ := InrouHost.Advertise.frame hs
    exact place_step h rfl e2 e3 e4 e5 e6
  | withdraw h' =>
    obtain ⟨_, _, _, _, s, hs, rfl⟩ := (InrouHost.Withdraw.ok ..).1 h'
    obtain ⟨_, e2, e3, e4, e5, e6⟩ := reconcile_frame hs
    exact place_step h rfl e2 e3 e4 e5 e6
  | reconcile h' =>
    obtain ⟨_, s, hs, rfl⟩ := (InrouHost.Reconcile.ok ..).1 h'
    obtain ⟨_, e2, e3, e4, e5, e6⟩ := reconcile_frame hs
    exact place_step h rfl e2 e3 e4 e5 e6
  | setReplica h' =>
    obtain ⟨_, _, _, _, p, _, _, _, _, _, _, d, _, _, _, l, _, _, _, _, b, _, _, rfl⟩ :=
      (Replica.SetRuntime.ok ..).1 h'
    exact place_step h rfl rfl rfl rfl rfl rfl
  | clearReplica h' =>
    have hc := ((Replica.ClearRuntime.ok ..).1 h').2.2.2
    unfold Replica.ClearRuntime.Cleared at hc
    split at hc
    · rw [hc]; exact ⟨h, Nat.le_refl _⟩
    · obtain ⟨_, _, rfl⟩ := hc
      exact place_step h rfl rfl rfl rfl rfl rfl
  | usage h' =>
    obtain ⟨_, d, hd, l, _, _, o, _, _, e, _, q, _, hc⟩ := (LeaseUsage.ok ..).1 h'
    cases q with
    | unchanged =>
      have hc : w' = w := hc
      rw [hc]; exact ⟨h, Nat.le_refl _⟩
    | changed l₁ rolled =>
      obtain ⟨st, _, l', _, n, hn, _, _, b, _, _, hosts, _, rfl⟩ := hc
      have hf := h.inv.fhe.get hd
      have hi := h.inv.service (d := LeaseUsage.row d l')
        (e := LeaseUsage.event (LeaseUsage.row d l') rolled n w.fam.env.height) (next_le hn) hf
      exact ⟨h.rest (hi.placed rfl rfl rfl rfl rfl) (next_le hn) rfl rfl rfl, next_le hn⟩
  | setRuntime h' =>
    obtain ⟨_, _, _, d, _, _, b, _, _, rfl⟩ := (Receipts.SetRuntime.ok ..).1 h'
    exact ⟨h.rest (h.inv.quiet rfl rfl rfl rfl rfl rfl rfl rfl rfl rfl) (Nat.le_refl _) rfl rfl rfl,
      Nat.le_refl _⟩
  | receipt h' =>
    obtain ⟨_, _, _, _, _, _, d, _, _, b, _, _, _, n, hn, rfl⟩ := (Receipts.RecordReceipt.ok ..).1 h'
    exact ⟨h.rest ⟨h.inv.fresh.grow (next_le hn) keep keep keep keep keep keep keep, h.inv.fhe⟩
      (next_le hn) rfl rfl rfl, next_le hn⟩
  | hf hs =>
    obtain ⟨hg, f, hlt⟩ := hs.safe h.hf
    obtain ⟨hi, hle⟩ := hf_inv hs h.inv h.hf (hs.log h.inv.fresh.hf)
    exact ⟨⟨hi, hg, h.agents.frame f.agents hle, by
      unfold Training.Safe Training.Good; rw [f.models]; exact h.jobs, f.models ▸ h.models⟩, hle⟩
  | agent hs =>
    obtain ⟨hi, hle⟩ := agent_inv hs h.inv
    have hfr : w'.fam.hf = w.fam.hf ∧ w'.fam.models = w.fam.models := by
      cases hs with
      | deploy h' => obtain ⟨_, _, _, _, _, _, e, _, n, _, _, rfl⟩ := (Agent.Deploy.ok ..).1 h'; exact ⟨rfl, rfl⟩
      | renew h' => obtain ⟨_, _, _, _, r, _, e, _, n, _, _, rfl⟩ := (Agent.Renew.ok ..).1 h'; exact ⟨rfl, rfl⟩
      | restart h' => obtain ⟨_, _, _, n, _, r, _, _, _, rfl⟩ := (Agent.Restart.ok ..).1 h'; exact ⟨rfl, rfl⟩
      | revoke h' => obtain ⟨_, _, _, n, _, r, _, _, _, _, rfl⟩ := (Agent.Revoke.ok ..).1 h'; exact ⟨rfl, rfl⟩
      | request h' =>
        obtain ⟨_, _, _, _, d, _, _, _, _, n, _, r, _, _, _, _, l, _, _, _, t, _, _, _, rfl⟩ :=
          (Agent.Request.ok ..).1 h'
        exact ⟨rfl, rfl⟩
      | approve h' =>
        obtain ⟨_, _, _, n, _, r, _, _, _, q, _, _, _, _, l, _, _, _, t, _, _, _, rfl⟩ :=
          (Agent.Approve.ok ..).1 h'
        exact ⟨rfl, rfl⟩
      | enqueue h' =>
        obtain ⟨_, _, _, _, n, _, snd, _, _, _, rcv, _, _, _, rfl⟩ := (Agent.Enqueue.ok ..).1 h'
        unfold Agent.Enqueue.after
        split <;> exact ⟨rfl, rfl⟩
      | ack h' => obtain ⟨_, _, _, n, _, r, _, _, _, _, _, rfl⟩ := (Agent.Ack.ok ..).1 h'; exact ⟨rfl, rfl⟩
      | allow h' => obtain ⟨_, _, _, n, _, r, _, _, _, _, _, rfl⟩ := (Agent.Allow.ok ..).1 h'; exact ⟨rfl, rfl⟩
      | run h' =>
        obtain ⟨_, _, _, _, n, _, r, _, _, _, u, _, _, _, t, _, _, _, rfl⟩ := (Agent.Run.ok ..).1 h'
        exact ⟨rfl, rfl⟩
      | execution h' =>
        obtain ⟨_, _, _, n, _, r, _, u, _, _, _, _, _, _, _, _, rfl⟩ := (Agent.Execution.ok ..).1 h'
        exact ⟨rfl, rfl⟩
    exact ⟨⟨hi, hfr.1 ▸ h.hf, (hs.good h.agents).1, by
      unfold Training.Safe Training.Good; rw [hfr.2]; exact h.jobs, hfr.2 ▸ h.models⟩, hle⟩
  | training hs =>
    obtain ⟨hi, hle⟩ := training_inv hs h.inv
    have hj := (hs.safe h.jobs).1
    cases hs with
    | start h' =>
      obtain ⟨_, _, _, _, u, _, _, n, _, d, _, _, _, rfl⟩ := (Training.Start.ok ..).1 h'
      exact ⟨⟨hi, h.hf, h.agents.frame rfl hle, hj, h.models⟩, hle⟩
    | checkpoint h' =>
      obtain ⟨_, _, _, _, _, n, _, d, _, j, _, _, _, q, _, cu, _, _, st, _, _, _, rfl⟩ :=
        (Training.Checkpoint.ok ..).1 h'
      exact ⟨⟨hi, h.hf, h.agents.frame rfl hle, hj, h.models⟩, hle⟩
    | retry h' =>
      obtain ⟨_, _, _, _, n, _, d, _, j, _, _, _, _, rfl⟩ := (Training.Retry.ok ..).1 h'
      exact ⟨⟨hi, h.hf, h.agents.frame rfl hle, hj, h.models⟩, hle⟩
  | model hs =>
    obtain ⟨hi, hle⟩ := model_inv hs h.inv
    have hc := (hs.safe h.models).1
    cases hs with
    | artifact h' =>
      obtain ⟨_, _, _, n, _, d, _, _, _, rfl⟩ := (Model.RegisterArtifact.ok ..).1 h'
      exact ⟨⟨hi, h.hf, h.agents.frame rfl hle, h.jobs, hc⟩, hle⟩
    | weight h' =>
      obtain ⟨_, _, _, n, _, d, _, _, r, _, _, _, rfl⟩ := (Model.RegisterWeight.ok ..).1 h'
      exact ⟨⟨hi, h.hf, h.agents.frame rfl hle, h.jobs, hc⟩, hle⟩
    | promote h' =>
      obtain ⟨_, _, _, _, n, _, d, _, g, _, _, v, _, _, rfl⟩ := (Model.Promote.ok ..).1 h'
      exact ⟨⟨hi, h.hf, h.agents.frame rfl hle, h.jobs, hc⟩, hle⟩
    | rollback h' =>
      obtain ⟨_, _, _, _, n, _, d, _, g, _, _, v, _, _, _, rfl⟩ := (Model.Rollback.ok ..).1 h'
      exact ⟨⟨hi, h.hf, h.agents.frame rfl hle, h.jobs, hc⟩, hle⟩
    | upload h' =>
      obtain ⟨_, _, _, _, _, _, _, v, hv, rfl⟩ := (Uploaded.Register.ok ..).1 h'
      have hf := hv.frame
      refine ⟨⟨hi, ?_, ?_, ?_, hc⟩, hle⟩
      · show Hf.Good v.fam.hf; rw [hf]; exact h.hf
      · exact h.agents.frame (by show v.fam.agents = _; rw [hf]) hle
      · show Training.Safe (Uploaded.store v.fam _); rw [hf]; exact h.jobs
    | finalize h' =>
      obtain ⟨_, _, _, n, _, m, _, d, _, u, _, _, _, _, _, _, rfl⟩ := (Uploaded.Finalize.ok ..).1 h'
      exact ⟨⟨hi, h.hf, h.agents.frame rfl hle, h.jobs, hc⟩, hle⟩
  | other =>
    exact ⟨h.rest (h.inv.quiet rfl rfl rfl rfl rfl rfl rfl rfl rfl rfl) (Nat.le_refl _) rfl rfl rfl,
      Nat.le_refl _⟩

inductive Reach (w₀ : W) : W → Prop
  | refl : Reach w₀ w₀
  | step {w w'} : Reach w₀ w → Step w w' → Reach w₀ w'

/-- The family invariant holds in every reachable state and the sequence never decreases. -/
theorem Reach.good {w₀ w : W} (h : Reach w₀ w) (h₀ : Good w₀.fam) :
    Good w.fam ∧ w₀.fam.seq ≤ w.fam.seq := by
  induction h with
  | refl => exact ⟨h₀, Nat.le_refl _⟩
  | step _ hs ih =>
    obtain ⟨h1, h2⟩ := hs.good ih.1
    exact ⟨h1, Nat.le_trans ih.2 h2⟩

/-- A service event that is ever written stays: its key is never reused. -/
theorem Reach.unused_key {w₀ w : W} (h : Reach w₀ w) (h₀ : Good w₀.fam) {n : Nat}
    (hn : w.fam.next = some n) : ∀ e ∈ w.fam.svc.events, e.seq < n := by
  intro e he
  have := (h.good h₀).1.inv.fresh.service e he
  rw [(State.next_eq hn).2]
  exact Nat.lt_succ_of_le this

/-- No policy ever becomes revocable on production chains. -/
theorem Reach.no_revocation {w₀ w w' : W} (h : Reach w₀ w) (h₀ : Good w₀.fam)
    (hp : w.fam.svc.taira = false) {a x} :
    (Fhe.Revoke.exec a x).run w ≠ .ok ((), w') :=
  Fhe.Revoke.refused_when_empty fun _ hd => (h.good h₀).1.inv.fhe.get hd hp

end Iroha.Isi.Soracloud
