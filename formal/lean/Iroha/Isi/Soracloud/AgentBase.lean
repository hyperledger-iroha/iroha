import Iroha.Isi.Soracloud.State

/-! # Agent apartments: record rules and audit events -/

namespace Iroha.Isi.Soracloud.Agent

/-- Capability names read by the handlers. -/
def walletSign : Nat := 0
def walletAutoApprove : Nat := 1
def mailboxSend : Nat := 2
def mailboxReceive : Nat := 3
def governanceAudit : Nat := 4
def autonomyAllow : Nat := 5
def autonomyRun : Nat := 6

/-- `runtime_status_at_current_height` is `Running`. -/
def _root_.Iroha.Isi.Soracloud.Apartment.live (r : Apartment) (height : Nat) : Bool :=
  decide (r.lastRenewed ≤ height) && decide (height < r.leaseExpires)

/-- `agent_policy_capability_active`. -/
def _root_.Iroha.Isi.Soracloud.Apartment.can (r : Apartment) (c : Nat) : Bool :=
  r.manifest.capabilities.contains c && !r.revoked.contains c

/-- `touch_agent_runtime_activity`. -/
def _root_.Iroha.Isi.Soracloud.Apartment.touch (r : Apartment) (n : Nat) : Apartment :=
  { r with lastActive := max r.lastActive n }

/-- `SoraAgentApartmentRecordV1::validate` (numeric part). -/
def _root_.Iroha.Isi.Soracloud.Apartment.valid (r : Apartment) : Bool :=
  decide (0 < r.process ∧ 0 < r.deployedSeq ∧ 0 < r.leaseStarted ∧ 0 < r.lastRenewed ∧
    0 < r.processSeq ∧ 0 < r.lastActive) &&
  decide (r.leaseStarted ≤ r.lastRenewed ∧ r.lastRenewed < r.leaseExpires) &&
  decide (0 < r.ceiling ∧ r.remaining ≤ r.ceiling) && r.lastCheckpoint != some 0 &&
  r.pending.all (fun q => decide (0 < q.amount ∧ 0 < q.created)) &&
  r.mailbox.all (fun m => decide (0 < m.seq)) && r.allowlist.all (fun x => decide (0 < x.added)) &&
  r.runs.all (fun x => decide (0 < x.budget ∧ 0 < x.process ∧ 0 < x.approved))

/-- Store one apartment and its audit event under the next sequence. -/
def _root_.Iroha.Isi.Soracloud.State.commitAgent (s : State) (r : Apartment) (e : AgentEvent) : State :=
  { s with
    seq := e.seq
    agents := { apartments := upd s.agents.apartments r.manifest.name (some r)
                events := e :: s.agents.events } }

/-- `record_agent_apartment` and `record_agent_apartment_audit_event` accept the rows. -/
def accepts (r : Apartment) (e : AgentEvent) : Bool :=
  r.valid && decide (0 < e.height) && decide (0 < e.seq)

/-- The plain event of an apartment action. -/
def event (s : State) (r : Apartment) (action : AgentAction) (n : Nat) : AgentEvent :=
  { seq := n, height := s.env.height, action := action, apartment := r.manifest.name }

theorem commit_row (s : State) (r : Apartment) (e : AgentEvent) (k : Nat) :
    (s.commitAgent r e).agents.apartments k =
      if k = r.manifest.name then some r else s.agents.apartments k := rfl

/-- Every stored apartment is stored under its own name. -/
def Keyed (s : State) : Prop := ∀ k r, s.agents.apartments k = some r → r.manifest.name = k

/-- Persistent state accounting and the autonomy budget of one apartment. -/
structure Accounted (r : Apartment) : Prop where
  bytes : r.totalBytes = (r.keySizes.map (·.2)).sum
  quota : r.totalBytes ≤ r.manifest.quota
  budget : r.remaining + (r.runs.map (·.budget)).sum = r.ceiling

end Iroha.Isi.Soracloud.Agent
