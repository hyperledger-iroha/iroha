import Iroha.Isi.Soracloud.Materials
import Iroha.Isi.Soracloud.Deploy
import Iroha.Isi.Soracloud.RolloutStep
import Iroha.Isi.Soracloud.AppInfra
import Iroha.Isi.Soracloud.StateMutation
import Iroha.Isi.Soracloud.Fhe
import Iroha.Isi.Soracloud.Decryption
import Iroha.Isi.Soracloud.ReplicaRuntime
import Iroha.Isi.Soracloud.LeaseUsage
import Iroha.Isi.Soracloud.HfRenewEntry
import Iroha.Isi.Soracloud.AgentReach
import Iroha.Isi.Soracloud.TrainingRetry
import Iroha.Isi.Soracloud.ModelEntry
import Iroha.Isi.Soracloud.Receipts

/-!
# The whole family

Over every sequence of executable soracloud instructions the sequence never decreases and no stored
audit event is newer than it, so each new event has a fresh key and audit history is append-only.
Outside Taira, no FHE policies can be installed, so revocation is refused.
-/

namespace Iroha.Isi.Soracloud

/-- No audit event is newer than the sequence watermark. -/
structure Fresh (s : State) : Prop where
  service : ∀ e ∈ s.svc.events, e.seq ≤ s.seq
  app : ∀ e ∈ s.svc.appEvents, e.seq ≤ s.seq
  hf : ∀ e ∈ s.hf.events, e.seq ≤ s.seq
  agent : ∀ e ∈ s.agents.events, e.seq ≤ s.seq
  job : ∀ e ∈ s.models.jobEvents, e.seq ≤ s.seq
  weight : ∀ e ∈ s.models.weightEvents, e.seq ≤ s.seq
  artifact : ∀ e ∈ s.models.artifactEvents, e.seq ≤ s.seq

/-- A step only raises the sequence and only adds events at or below it. -/
theorem Fresh.grow {s s' : State} (h : Fresh s) (hle : s.seq ≤ s'.seq)
    (h1 : ∀ e ∈ s'.svc.events, e ∈ s.svc.events ∨ e.seq ≤ s'.seq)
    (h2 : ∀ e ∈ s'.svc.appEvents, e ∈ s.svc.appEvents ∨ e.seq ≤ s'.seq)
    (h3 : ∀ e ∈ s'.hf.events, e ∈ s.hf.events ∨ e.seq ≤ s'.seq)
    (h4 : ∀ e ∈ s'.agents.events, e ∈ s.agents.events ∨ e.seq ≤ s'.seq)
    (h5 : ∀ e ∈ s'.models.jobEvents, e ∈ s.models.jobEvents ∨ e.seq ≤ s'.seq)
    (h6 : ∀ e ∈ s'.models.weightEvents, e ∈ s.models.weightEvents ∨ e.seq ≤ s'.seq)
    (h7 : ∀ e ∈ s'.models.artifactEvents, e ∈ s.models.artifactEvents ∨ e.seq ≤ s'.seq) : Fresh s' :=
  ⟨fun e he => (h1 e he).elim (fun k => Nat.le_trans (h.service e k) hle) id,
   fun e he => (h2 e he).elim (fun k => Nat.le_trans (h.app e k) hle) id,
   fun e he => (h3 e he).elim (fun k => Nat.le_trans (h.hf e k) hle) id,
   fun e he => (h4 e he).elim (fun k => Nat.le_trans (h.agent e k) hle) id,
   fun e he => (h5 e he).elim (fun k => Nat.le_trans (h.job e k) hle) id,
   fun e he => (h6 e he).elim (fun k => Nat.le_trans (h.weight e k) hle) id,
   fun e he => (h7 e he).elim (fun k => Nat.le_trans (h.artifact e k) hle) id⟩

theorem keep {α : Type} {l : List α} {p : α → Prop} : ∀ e ∈ l, e ∈ l ∨ p e := fun _ h => Or.inl h
theorem added {α : Type} {l : List α} {x : α} {f : α → Nat} {n : Nat} (hx : f x ≤ n) :
    ∀ e ∈ x :: l, e ∈ l ∨ f e ≤ n := fun _ h =>
  (List.mem_cons.1 h).elim (fun k => Or.inr (k ▸ hx)) Or.inl

/-- Deployment rows carry no FHE policy on production chains. -/
def NoFhe (s : State) : Prop := ∀ d ∈ s.svc.deployments, s.svc.taira = false → d.fhe = []

theorem NoFhe.get {s : State} (h : NoFhe s) {k : Nat} {d : Deployment}
    (hd : s.deployment k = some d) : s.svc.taira = false → d.fhe = [] := h d (List.mem_of_find?_eq_some hd)

theorem NoFhe.put {ds : List Deployment} {d : Deployment} {taira : Bool}
    (h : ∀ x ∈ ds, taira = false → x.fhe = []) (hd : taira = false → d.fhe = []) :
    ∀ x ∈ putDeployment ds d, taira = false → x.fhe = [] := by
  intro x hx
  rcases List.mem_cons.1 hx with rfl | hx
  · exact hd
  · exact h x (List.mem_filter.1 hx).1

/-- Invariant of the whole family. -/
structure Inv (s : State) : Prop where
  fresh : Fresh s
  fhe : NoFhe s

theorem next_le {s : State} {n : Nat} (h : s.next = some n) : s.seq ≤ n := by
  rw [(State.next_eq h).2]; exact Nat.le_succ _

/-- A service commit under the next sequence. -/
theorem Inv.service {s : State} {d : Deployment} {e : ServiceEvent} (h : Inv s)
    (hle : s.seq ≤ e.seq) (hd : s.svc.taira = false → d.fhe = []) : Inv (s.commitService d e) :=
  ⟨h.fresh.grow hle (added (f := ServiceEvent.seq) (Nat.le_refl _)) keep keep keep keep keep keep,
    NoFhe.put h.fhe hd⟩

/-- A step that writes no log, keeps deployments and does not lower the sequence. -/
theorem Inv.quiet {s s' : State} (h : Inv s) (hs : s'.seq = s.seq) (h1 : s'.svc.events = s.svc.events)
    (h2 : s'.svc.appEvents = s.svc.appEvents) (h3 : s'.hf.events = s.hf.events)
    (h4 : s'.agents.events = s.agents.events) (h5 : s'.models.jobEvents = s.models.jobEvents)
    (h6 : s'.models.weightEvents = s.models.weightEvents)
    (h7 : s'.models.artifactEvents = s.models.artifactEvents)
    (h8 : s'.svc.deployments = s.svc.deployments) (h9 : s'.svc.taira = s.svc.taira) : Inv s' :=
  ⟨h.fresh.grow (Nat.le_of_eq hs.symm) (by rw [h1]; exact keep) (by rw [h2]; exact keep)
    (by rw [h3]; exact keep) (by rw [h4]; exact keep) (by rw [h5]; exact keep)
    (by rw [h6]; exact keep) (by rw [h7]; exact keep), fun d hd hp => h.fhe d (h8 ▸ hd) (h9.symm.trans hp)⟩

/-- Placement tables changed, nothing else. -/
theorem Inv.placed {s s' : State} (h : Inv s) (hs : s'.seq = s.seq) (h1 : s'.svc = s.svc)
    (h2 : s'.hf = s.hf) (h3 : s'.agents = s.agents) (h4 : s'.models = s.models) : Inv s' :=
  h.quiet hs (by rw [h1]) (by rw [h1]) (by rw [h2]) (by rw [h3]) (by rw [h4]) (by rw [h4])
    (by rw [h4]) (by rw [h1]) (by rw [h1])

/-- Append one service event after a placement phase that admitted a new deployment row. -/
theorem Inv.admitted {s s1 : State} {b : Bundle} {d : Deployment} {e : ServiceEvent} (h : Inv s)
    (hf : s1.seq = s.seq ∧ s1.svc = (Admit.addRevision s b d).svc ∧ s1.hf = s.hf ∧
      s1.agents = s.agents ∧ s1.models = s.models) (hle : s.seq ≤ e.seq) (hd : s.svc.taira = false → d.fhe = []) :
    Inv (Admit.log s1 e) := by
  obtain ⟨_, h1, h2, h3, h4⟩ := hf
  refine ⟨h.fresh.grow hle ?_ ?_ ?_ ?_ ?_ ?_ ?_, ?_⟩
  · show ∀ x ∈ e :: s1.svc.events, _
    rw [h1]; exact added (f := ServiceEvent.seq) (Nat.le_refl _)
  · show ∀ x ∈ s1.svc.appEvents, _; rw [h1]; exact keep
  · show ∀ x ∈ s1.hf.events, _; rw [h2]; exact keep
  · show ∀ x ∈ s1.agents.events, _; rw [h3]; exact keep
  · show ∀ x ∈ s1.models.jobEvents, _; rw [h4]; exact keep
  · show ∀ x ∈ s1.models.weightEvents, _; rw [h4]; exact keep
  · show ∀ x ∈ s1.models.artifactEvents, _; rw [h4]; exact keep
  · show ∀ x ∈ s1.svc.deployments, s1.svc.taira = false → x.fhe = []
    rw [h1]; exact NoFhe.put h.fhe hd

/-- A commit of one apartment. -/
theorem Inv.agentCommit {s : State} {r : Apartment} {e : AgentEvent} (h : Inv s)
    (hle : s.seq ≤ e.seq) : Inv (s.commitAgent r e) :=
  ⟨h.fresh.grow hle keep keep keep (added (f := AgentEvent.seq) (Nat.le_refl _)) keep keep keep, h.fhe⟩

/-- A commit of one training job. -/
theorem Inv.jobCommit {s : State} {j : Job} {n : Nat} (h : Inv s) (hle : s.seq ≤ n) :
    Inv (Training.commitJob s j n) :=
  ⟨h.fresh.grow hle keep keep keep keep (added (f := JobEvent.seq) (Nat.le_refl _)) keep keep, h.fhe⟩

end Iroha.Isi.Soracloud
