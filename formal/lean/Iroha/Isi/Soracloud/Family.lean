import Iroha.Isi.Soracloud.Reach

/-! # Steps of the whole family and their invariant -/

namespace Iroha.Isi.Soracloud

/-- Every executable Soracloud command. Only Taira can register, rotate or run FHE.
Mailbox messages and mailbox results never succeed and therefore have no step. -/
inductive Step : W → W → Prop
  | setConfig {a x v w w'} : (Materials.SetConfig.exec a x v).run w = .ok ((), w') → Step w w'
  | deleteConfig {a x w w'} : (Materials.DeleteConfig.exec a x).run w = .ok ((), w') → Step w w'
  | setSecret {a x v w w'} : (Materials.SetSecret.exec a x v).run w = .ok ((), w') → Step w w'
  | deleteSecret {a x w w'} : (Materials.DeleteSecret.exec a x).run w = .ok ((), w') → Step w w'
  | deploy {a x w w'} : (Deploy.exec a x).run w = .ok ((), w') → Step w w'
  | upgrade {a x w w'} : (Upgrade.exec a x).run w = .ok ((), w') → Step w w'
  | rollback {a x w w'} : (Rollback.exec a x).run w = .ok ((), w') → Step w w'
  | rollout {a x w w'} : (Advance.exec a x).run w = .ok ((), w') → Step w w'
  | deployApp {a x w w'} : (AppInfra.DeployApp.exec a x).run w = .ok ((), w') → Step w w'
  | upgradeApp {a x w w'} : (AppInfra.UpgradeApp.exec a x).run w = .ok ((), w') → Step w w'
  | mutate {a x w w'} : (StateMutation.exec a x).run w = .ok ((), w') → Step w w'
  | registerFhe {a x w w'} : (Fhe.Register.exec a x).run w = .ok ((), w') → Step w w'
  | rotateFhe {a x w w'} : (Fhe.Rotate.exec a x).run w = .ok ((), w') → Step w w'
  | runFhe {a x w w'} : (Fhe.Run.exec a x).run w = .ok ((), w') → Step w w'
  | revokeFhe {a x w w'} : (Fhe.Revoke.exec a x).run w = .ok ((), w') → Step w w'
  | decryption {a x w w'} : (Decryption.exec a x).run w = .ok ((), w') → Step w w'
  | advertise {a x w w'} : (InrouHost.Advertise.exec a x).run w = .ok ((), w') → Step w w'
  | withdraw {a x w w'} : (InrouHost.Withdraw.exec a x).run w = .ok ((), w') → Step w w'
  | reconcile {a w w'} : (InrouHost.Reconcile.exec a).run w = .ok ((), w') → Step w w'
  | setReplica {a x w w'} : (Replica.SetRuntime.exec a x).run w = .ok ((), w') → Step w w'
  | clearReplica {a x w w'} : (Replica.ClearRuntime.exec a x).run w = .ok ((), w') → Step w w'
  | usage {a x w w'} : (LeaseUsage.exec a x).run w = .ok ((), w') → Step w w'
  | setRuntime {a x w w'} : (Receipts.SetRuntime.exec a x).run w = .ok ((), w') → Step w w'
  | receipt {a x w w'} : (Receipts.RecordReceipt.exec a x).run w = .ok ((), w') → Step w w'
  | hf {w w'} : Hf.Step w w' → Step w w'
  | agent {w w'} : Agent.Step w w' → Step w w'
  | training {w w'} : Training.Step w w' → Step w w'
  | model {w w'} : Model.Step w w' → Step w w'
  /-- Anything outside this family: block context, balances and permissions. -/
  | other {w : W} {l : Ledger} {z : Authz} {e : Env} :
      Step w ⟨l, z, { w.fam with env := e }⟩

theorem material_inv {s : State} {d d' : Deployment} {act : ServiceAction} {k n : Nat} (h : Inv s)
    (hd : s.deployment k = some d) (hn : s.next = some n) (hf : d'.fhe = d.fhe) :
    Inv (Materials.step s d' act n) ∧ s.seq ≤ (Materials.step s d' act n).seq :=
  ⟨h.service (next_le hn) (fun hp => hf.trans (h.fhe.get hd hp)), next_le hn⟩

/-- Shared-lease steps touch only their own tables and log under fresh sequences. -/
theorem hf_inv {w w' : W} (hs : Hf.Step w w') (h : Inv w.fam) (hg : Hf.Good w.fam.hf)
    (hev : ∀ e ∈ w'.fam.hf.events, e.seq ≤ w'.fam.seq) : Inv w'.fam ∧ w.fam.seq ≤ w'.fam.seq := by
  obtain ⟨_, f, hlt⟩ := hs.safe hg
  have hle := Nat.le_of_lt hlt
  refine ⟨⟨h.fresh.grow hle ?_ ?_ (fun e he => Or.inr (hev e he)) ?_ ?_ ?_ ?_, ?_⟩, hle⟩
  · rw [f.svc]; exact keep
  · rw [f.svc]; exact keep
  · rw [f.agents]; exact keep
  · rw [f.models]; exact keep
  · rw [f.models]; exact keep
  · rw [f.models]; exact keep
  · intro d hd; rw [f.svc] at hd ⊢; exact h.fhe d hd

theorem agent_inv {w w' : W} (hs : Agent.Step w w') (h : Inv w.fam) :
    Inv w'.fam ∧ w.fam.seq ≤ w'.fam.seq := by
  cases hs with
  | deploy h' =>
    obtain ⟨_, _, _, _, _, _, e, _, n, hn, _, rfl⟩ := (Agent.Deploy.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | renew h' =>
    obtain ⟨_, _, _, _, r, _, e, _, n, hn, _, rfl⟩ := (Agent.Renew.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | restart h' =>
    obtain ⟨_, _, _, n, hn, r, _, _, _, rfl⟩ := (Agent.Restart.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | revoke h' =>
    obtain ⟨_, _, _, n, hn, r, _, _, _, _, rfl⟩ := (Agent.Revoke.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | request h' =>
    obtain ⟨_, _, _, _, d, _, _, _, _, n, hn, r, _, _, _, _, l, _, _, _, t, _, _, _, rfl⟩ :=
      (Agent.Request.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | approve h' =>
    obtain ⟨_, _, _, n, hn, r, _, _, _, q, _, _, _, _, l, _, _, _, t, _, _, _, rfl⟩ :=
      (Agent.Approve.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | enqueue h' =>
    obtain ⟨_, _, _, _, n, hn, snd, _, _, _, rcv, _, _, _, rfl⟩ := (Agent.Enqueue.ok ..).1 h'
    unfold Agent.Enqueue.after
    split
    · exact ⟨h.agentCommit (next_le hn), next_le hn⟩
    · exact ⟨⟨h.fresh.grow (next_le hn) keep keep keep
        (added (f := AgentEvent.seq) (Nat.le_refl _)) keep keep keep, h.fhe⟩, next_le hn⟩
  | ack h' =>
    obtain ⟨_, _, _, n, hn, r, _, _, _, _, _, rfl⟩ := (Agent.Ack.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | allow h' =>
    obtain ⟨_, _, _, n, hn, r, _, _, _, _, _, rfl⟩ := (Agent.Allow.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | run h' =>
    obtain ⟨_, _, _, _, n, hn, r, _, _, _, u, _, _, _, t, _, _, _, rfl⟩ := (Agent.Run.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩
  | execution h' =>
    obtain ⟨_, _, _, n, hn, r, _, u, _, _, _, _, _, _, _, _, rfl⟩ := (Agent.Execution.ok ..).1 h'
    exact ⟨h.agentCommit (next_le hn), next_le hn⟩

theorem training_inv {w w' : W} (hs : Training.Step w w') (h : Inv w.fam) :
    Inv w'.fam ∧ w.fam.seq ≤ w'.fam.seq := by
  cases hs with
  | start h' =>
    obtain ⟨_, _, _, _, u, _, _, n, hn, d, _, _, _, rfl⟩ := (Training.Start.ok ..).1 h'
    exact ⟨h.jobCommit (next_le hn), next_le hn⟩
  | checkpoint h' =>
    obtain ⟨_, _, _, _, _, n, hn, d, _, j, _, _, _, q, _, cu, _, _, st, _, _, _, rfl⟩ :=
      (Training.Checkpoint.ok ..).1 h'
    exact ⟨h.jobCommit (next_le hn), next_le hn⟩
  | retry h' =>
    obtain ⟨_, _, _, _, n, hn, d, _, j, _, _, _, _, rfl⟩ := (Training.Retry.ok ..).1 h'
    exact ⟨h.jobCommit (next_le hn), next_le hn⟩

theorem model_inv {w w' : W} (hs : Model.Step w w') (h : Inv w.fam) :
    Inv w'.fam ∧ w.fam.seq ≤ w'.fam.seq := by
  cases hs with
  | artifact h' =>
    obtain ⟨_, _, _, n, hn, d, _, _, _, rfl⟩ := (Model.RegisterArtifact.ok ..).1 h'
    exact ⟨⟨h.fresh.grow (next_le hn) keep keep keep keep keep keep
      (added (f := ArtifactEvent.seq) (Nat.le_refl _)), h.fhe⟩, next_le hn⟩
  | weight h' =>
    obtain ⟨_, _, _, n, hn, d, _, _, r, _, _, _, rfl⟩ := (Model.RegisterWeight.ok ..).1 h'
    exact ⟨⟨h.fresh.grow (next_le hn) keep keep keep keep keep
      (added (f := WeightEvent.seq) (Nat.le_refl _)) keep, h.fhe⟩, next_le hn⟩
  | promote h' =>
    obtain ⟨_, _, _, _, n, hn, d, _, g, _, _, v, _, _, rfl⟩ := (Model.Promote.ok ..).1 h'
    exact ⟨⟨h.fresh.grow (next_le hn) keep keep keep keep keep
      (added (f := WeightEvent.seq) (Nat.le_refl _)) keep, h.fhe⟩, next_le hn⟩
  | rollback h' =>
    obtain ⟨_, _, _, _, n, hn, d, _, g, _, _, v, _, _, _, rfl⟩ := (Model.Rollback.ok ..).1 h'
    exact ⟨⟨h.fresh.grow (next_le hn) keep keep keep keep keep
      (added (f := WeightEvent.seq) (Nat.le_refl _)) keep, h.fhe⟩, next_le hn⟩
  | upload h' =>
    obtain ⟨_, _, _, _, _, _, _, v, hv, rfl⟩ := (Uploaded.Register.ok ..).1 h'
    have hf := hv.frame
    refine ⟨?_, ?_⟩
    · show Inv (Uploaded.store v.fam _)
      rw [hf]; exact h.quiet rfl rfl rfl rfl rfl rfl rfl rfl rfl rfl
    · show _ ≤ v.fam.seq; rw [hf]; exact Nat.le_refl _
  | finalize h' =>
    obtain ⟨_, _, _, n, hn, m, hm, d, _, u, _, _, _, _, _, _, rfl⟩ := (Uploaded.Finalize.ok ..).1 h'
    have hm := (addMax_eq_some.1 hm).2
    have hle : w.fam.seq ≤ m := by have := next_le hn; omega
    exact ⟨⟨h.fresh.grow hle keep keep keep keep keep
      (added (f := WeightEvent.seq) (show n ≤ m by omega))
      (added (f := ArtifactEvent.seq) (Nat.le_refl _)), h.fhe⟩, hle⟩

end Iroha.Isi.Soracloud
