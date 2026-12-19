import Iroha.Isi.Soracloud.Assignments
import Iroha.Isi.Soracloud.InrouHost

/-!
# Runtime state, receipts and the ordered mailbox

`SetSoracloudRuntimeState`, `RecordSoracloudRuntimeReceipt`, `RecordSoracloudMailboxMessage` and
`ApplySoracloudOrderedMailboxResult`. Ordered mailbox admission and execution are closed in this
release: `require_consensus_verified_ordered_mailbox_execution` always refuses.
-/

namespace Iroha.Isi.Soracloud.Receipts

/-- `require_soracloud_service_runtime_authority`: a manager, or an active validator assigned to the
exact service revision. -/
def serviceAuthority (a : AccountId) (service version : Nat) : Prog State Unit := do
  let w ← view
  require (w.authz.holds a manage || (w.fam.env.activeValidator a &&
    match w.fam.assignments service version with
    | some l => l.any (·.validator == a)
    | none => false)) .unauthorized

def Authorized (a : AccountId) (service version : Nat) (w : W) : Prop :=
  w.authz.holds a manage = true ∨ (w.fam.env.activeValidator a = true ∧
    ∃ l, w.fam.assignments service version = some l ∧ ∃ p ∈ l, p.validator = a)

theorem serviceAuthority_ok (a sv v) (w w' : W) {u : Unit} :
    (serviceAuthority a sv v).run w = .ok (u, w') ↔ Authorized a sv v w ∧ w' = w := by
  isi_ok [serviceAuthority, Authorized]
  cases w.fam.assignments sv v with
  | none => simp
  | some l => simp

theorem serviceAuthority_within (a sv v) : (serviceAuthority a sv v).Within Effects.tables := by
  unfold serviceAuthority; effects

namespace SetRuntime
structure Args where
  state : RuntimeState
  fmtOk : Bool

def after (s : State) (r : RuntimeState) : State :=
  { s with svc := { s.svc with runtime := upd s.svc.runtime r.service (some r) } }

/-- `write_soracloud_runtime_state`: the row reports the active revision and its exact bundle. -/
def exec (a : AccountId) (x : Args) : Prog State Unit := do
  serviceAuthority a x.state.service x.state.version
  require (x.fmtOk && decide (x.state.loadBps ≤ 10000)) .malformed
  let w ← view
  let d ← expect (w.fam.deployment x.state.service) .notFound
  require (d.version == x.state.version) .policy
  let b ← expect (w.fam.svc.revisions x.state.service x.state.version) .notFound
  require (x.state.bundleHash == b.bundleHash) .malformed
  setFam (after w.fam x.state)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    Authorized a x.state.service x.state.version w ∧ x.fmtOk = true ∧ x.state.loadBps ≤ 10000 ∧
    ∃ d, w.fam.deployment x.state.service = some d ∧ d.version = x.state.version ∧
    ∃ b, w.fam.svc.revisions x.state.service x.state.version = some b ∧
    x.state.bundleHash = b.bundleHash ∧ w' = { w with fam := after w.fam x.state } := by
  isi_ok [exec, serviceAuthority_ok]
theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [serviceAuthority_within]
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    Authorized a x.state.service x.state.version w := ((ok ..).1 h).1

/-- Every runtime row names the active revision of a deployed service. -/
def RuntimeCurrent (s : State) : Prop := ∀ sv r, s.svc.runtime sv = some r →
  ∃ d, s.deployment sv = some d ∧ d.version = r.version

theorem current {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w'))
    (hc : RuntimeCurrent w.fam) : RuntimeCurrent w'.fam ∧ w'.fam.seq = w.fam.seq := by
  obtain ⟨_, _, _, d, hd, hv, _, _, _, rfl⟩ := (ok ..).1 h
  refine ⟨fun sv r hr => ?_, rfl⟩
  by_cases e : sv = x.state.service
  · subst e
    have : x.state = r := Option.some.inj ((upd_same _ _ _).symm.trans hr)
    exact ⟨d, hd, this ▸ hv⟩
  · exact hc sv r ((upd_other _ _ e).symm.trans hr)
end SetRuntime

namespace RecordReceipt
structure Args where
  receipt : Receipt
  /-- Receipt id equals the canonical sequence-independent local-read id. -/
  idOk : Bool
  fmtOk : Bool

/-- `SoraRuntimeReceiptV1::validate_submission`: asset/query reads are certified and not mailboxed;
update receipts need a mailbox message. -/
def shapeOk (r : Receipt) : Bool :=
  r.emitted == 0 && match r.class_ with
    | .update => r.certified == 0 && r.mailbox.isSome
    | _ => r.certified != 0 && r.mailbox.isNone

/-- The revision is active, or one side of an active rollout. -/
def revisionActive (d : Deployment) (v : Nat) : Bool :=
  d.version == v || match d.active with
    | some r => r.baseline == v || r.candidate == v
    | none => false

def handlerOk (b : Bundle) (r : Receipt) : Bool :=
  match b.handlers.find? (·.name == r.handler) with
  | none => false
  | some h => h.class_ == r.class_ && h.certified == r.certified

def after (s : State) (r : Receipt) (n : Nat) : State :=
  { s with
    seq := n
    svc := { s.svc with receipts := upd s.svc.receipts r.id (some { r with emitted := n }) } }

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  require x.receipt.mailbox.isNone .closed
  requirePerm a manage
  require (x.fmtOk && shapeOk x.receipt) .malformed
  require x.idOk .malformed
  let w ← view
  expectNone (w.fam.svc.receipts x.receipt.id) .alreadyExists
  let d ← expect (w.fam.deployment x.receipt.service) .notFound
  require (revisionActive d x.receipt.version) .policy
  let b ← expect (w.fam.svc.revisions x.receipt.service x.receipt.version) .notFound
  require (handlerOk b x.receipt) .policy
  require x.receipt.host.isNone .policy
  let n ← expect w.fam.next .policy
  setFam (after w.fam x.receipt n)

theorem ok (a x) (w w' : W) : (exec a x).run w = .ok ((), w') ↔
    x.receipt.mailbox.isNone = true ∧ w.authz.holds a manage = true ∧ x.fmtOk = true ∧
    shapeOk x.receipt = true ∧ x.idOk = true ∧ w.fam.svc.receipts x.receipt.id = none ∧
    ∃ d, w.fam.deployment x.receipt.service = some d ∧ revisionActive d x.receipt.version = true ∧
    ∃ b, w.fam.svc.revisions x.receipt.service x.receipt.version = some b ∧
    handlerOk b x.receipt = true ∧ x.receipt.host.isNone = true ∧ ∃ n, w.fam.next = some n ∧
    w' = { w with fam := after w.fam x.receipt n } := by
  isi_ok [exec]
theorem within (a x) : (exec a x).Within Effects.tables := by unfold exec; effects
theorem authority {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.authz.holds a manage = true := ((ok ..).1 h).2.1

/-- Receipts are write-once, stamped with the next sequence, and never consume a mailbox message. -/
theorem records {a x} {w w' : W} (h : (exec a x).run w = .ok ((), w')) :
    w.fam.svc.receipts x.receipt.id = none ∧ w'.fam.seq = w.fam.seq + 1 ∧
    (∃ r, w'.fam.svc.receipts x.receipt.id = some r ∧ r.emitted = w'.fam.seq ∧ r.mailbox = none) ∧
    ∀ k r, w.fam.svc.receipts k = some r → w'.fam.svc.receipts k = some r := by
  obtain ⟨hm, _, _, _, _, hf, d, _, _, b, _, _, _, n, hn, rfl⟩ := (ok ..).1 h
  refine ⟨hf, (State.next_eq hn).2, ⟨_, upd_same _ _ _, rfl, by simpa using hm⟩, fun k r hr => ?_⟩
  refine (upd_other _ _ ?_).trans hr
  intro e; rw [e, hf] at hr; cases hr

theorem no_replay {a a' x y} {w w' w'' : W} (h : (exec a x).run w = .ok ((), w'))
    (e : y.receipt.id = x.receipt.id) : (exec a' y).run w' ≠ .ok ((), w'') := by
  intro h2
  obtain ⟨_, _, ⟨r, hr, _⟩, _⟩ := records h
  have := (records h2).1
  rw [e, hr] at this; cases this
end RecordReceipt

namespace RecordMailbox
structure Args where
  source : Nat

def exec (a : AccountId) (x : Args) : Prog State Unit := do
  let w ← view
  let d ← expect (w.fam.deployment x.source) .notFound
  serviceAuthority a x.source d.version
  fail .closed

/-- The first failing check; admission itself is closed. -/
def reason (a : AccountId) (x : Args) (w : W) : Err :=
  match w.fam.deployment x.source with
  | none => .notFound
  | some d => match (serviceAuthority a x.source d.version).run w with
    | .error e => e
    | .ok _ => .closed

theorem refused (a x) (w : W) : (exec a x).run w = .error (reason a x w) := by
  unfold exec reason
  simp only [run_bind, run_view, run_expect]
  cases w.fam.deployment x.source with
  | none => rfl
  | some d =>
    simp only
    cases (serviceAuthority a x.source d.version).run w with
    | error e => rfl
    | ok r => rfl
theorem within (a x) : (exec a x).Within Effects.tables := by
  unfold exec; effects [serviceAuthority_within]
end RecordMailbox

namespace ApplyMailbox
def exec (_ : AccountId) : Prog State Unit := fail .closed
theorem refused (a) (w : W) : (exec a).run w = .error .closed := rfl
theorem within (a) : (exec a).Within Effects.none := Prog.Within.fail _
end ApplyMailbox

isi "soracloud::SetSoracloudRuntimeState" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::SetSoracloudRuntimeState {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn write_soracloud_runtime_state(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_soracloud_service_runtime_authority(",
    "crates/iroha_core/src/soracloud_runtime.rs::pub fn resolve_active_inrou_replica_assignments(",
    "crates/iroha_core/src/soracloud_runtime.rs::fn resolve_inrou_assignments_with_reservations("]
  model := SetRuntime.exec
  characterization := [SetRuntime.ok]
  effects := [SetRuntime.within]
  authority := [SetRuntime.authority]
  invariant := [SetRuntime.current]

isi "soracloud::RecordSoracloudRuntimeReceipt" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RecordSoracloudRuntimeReceipt {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn write_soracloud_runtime_receipt(",
    "crates/iroha_data_model/src/soracloud/hosting.rs::impl SoraRuntimeReceiptV1 {"]
  model := RecordReceipt.exec
  characterization := [RecordReceipt.ok]
  effects := [RecordReceipt.within]
  authority := [RecordReceipt.authority]
  invariant := [RecordReceipt.records, RecordReceipt.no_replay]

isi "soracloud::RecordSoracloudMailboxMessage" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::RecordSoracloudMailboxMessage {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::pub(crate) fn write_soracloud_mailbox_message(",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_consensus_verified_ordered_mailbox_execution("]
  model := RecordMailbox.exec
  refusal := [RecordMailbox.refused]
  effects := [RecordMailbox.within]

isi "soracloud::ApplySoracloudOrderedMailboxResult" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/soracloud.rs::impl Execute for isi::ApplySoracloudOrderedMailboxResult {",
    "crates/iroha_core/src/smartcontracts/isi/soracloud.rs::fn require_consensus_verified_ordered_mailbox_execution("]
  model := ApplyMailbox.exec
  refusal := [ApplyMailbox.refused]
  effects := [ApplyMailbox.within]

end Iroha.Isi.Soracloud.Receipts
