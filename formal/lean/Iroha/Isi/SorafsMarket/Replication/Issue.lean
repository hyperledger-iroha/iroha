import Iroha.Isi.SorafsMarket.Replication.Types

/-! # SoraFS replication orders: issuance and assignment revision -/

namespace Iroha.Isi.SorafsMarket.Replication

structure Issue where
  id : Nat
  issued : Nat
  deadline : Nat
  /-- The canonically decoded payload; its byte length is `bytes`. -/
  order : Order
  bytes : Nat
  musubi : Option Nat

/-- Pin manifest conditions. -/
def Issue.pinOk (i : Issue) (p : Pin) : Bool :=
  p.active && p.history && p.approved.any (fun e => decide (e ≤ i.issued)) &&
  decide (i.deadline < p.retention) && i.order.cid == p.cid && i.order.profile == p.profile &&
  decide (p.minReplicas ≤ i.order.target)

/-- Musubi archive binding conditions. -/
def Issue.archiveOk (i : Issue) (s : State) (p : Pin) : Bool :=
  match i.musubi with
  | none => true
  | some id => match s.archives.get id with
    | none => false
    | some a => a.valid && a.id == id && p.cid == a.cid && p.profile == a.profile &&
      p.chunkDigest == a.chunkDigest && p.porRoot == a.porRoot && p.length == a.length &&
      decide (3 ≤ p.minReplicas) && decide (3 ≤ i.order.target) && id != 0

def Issue.record (i : Issue) (a : AccountId) (p : Pin) : Rec :=
  ⟨i.id, i.order.manifest, p.cid, i.musubi, a, i.issued, i.deadline, i.order, 1, [], .pending⟩

def Issue.after (i : Issue) (a : AccountId) (p : Pin) (s : State) : State :=
  { s with
    orders := s.orders.put i.id (i.record a p)
    byOrder := match i.musubi with | none => s.byOrder | some m => s.byOrder.put i.id ⟨m, none⟩ }

def Issue.exec (a : AccountId) (i : Issue) : Prog State Unit := do
  requirePerm a issues
  let w ← view
  require (!w.fam.isAuto i.id) .malformed
  require (i.issued < i.deadline) .malformed
  require (1 ≤ i.bytes ∧ i.bytes ≤ 1048576) .malformed
  expectNone (w.fam.orders.get i.id) .alreadyExists
  expectNone (w.fam.byOrder.get i.id) .alreadyExists
  require (i.order.valid w.fam.syntaxOk) .malformed
  require (i.order.id == i.id) .malformed
  require (i.order.issued == i.issued && i.order.deadline == i.deadline) .malformed
  let p ← expect (w.fam.pins.get i.order.manifest) .notFound
  require (i.pinOk p) .policy
  require (w.fam.assignable i.order.assigns) .policy
  require (i.archiveOk w.fam p) .policy
  setFam (i.after a p w.fam)

theorem Issue.ok_iff (a i w w') : (Issue.exec a i).run w = .ok ((), w') ↔
    w.authz.holds a issues = true ∧ w.fam.isAuto i.id = false ∧ i.issued < i.deadline ∧
    (1 ≤ i.bytes ∧ i.bytes ≤ 1048576) ∧ w.fam.orders.get i.id = none ∧
    w.fam.byOrder.get i.id = none ∧ i.order.valid w.fam.syntaxOk = true ∧ i.order.id = i.id ∧
    i.order.issued = i.issued ∧ i.order.deadline = i.deadline ∧
    ∃ p, w.fam.pins.get i.order.manifest = some p ∧ i.pinOk p = true ∧
    w.fam.assignable i.order.assigns = true ∧ i.archiveOk w.fam p = true ∧
    w' = { w with fam := i.after a p w.fam } := by
  isi_ok [Issue.exec]

theorem Issue.within (a i) : (Issue.exec a i).Within Effects.tables := by
  unfold Issue.exec; effects

theorem Issue.authority {a i w w'} (h : (Issue.exec a i).run w = .ok ((), w')) :
    w.authz.holds a issues = true := ((Issue.ok_iff ..).1 h).1

/-- An order identifier is issued once. -/
theorem Issue.once {a i w w'} (h : (Issue.exec a i).run w = .ok ((), w')) :
    w.fam.orders.get i.id = none ∧ (w'.fam.orders.get i.id).isSome = true := by
  obtain ⟨_, _, _, _, hn, _, _, _, _, _, p, _, _, _, _, rfl⟩ := (Issue.ok_iff ..).1 h
  exact ⟨hn, by simp [Issue.after]⟩

/-! ## Assignment revision -/

structure Revise where
  id : Nat
  expected : Nat
  next : Nat
  assigns : List Assign

def Revise.order (r : Revise) (o : Order) : Order := { o with assigns := r.assigns }

def Revise.exec (a : AccountId) (r : Revise) : Prog State Unit := do
  requirePerm a issues
  let w ← view
  require (!w.fam.isAuto r.id) .malformed
  require (r.expected + 1 ≤ u64Max) .arithmetic
  require (r.expected != 0 && r.next == r.expected + 1) .malformed
  let o ← expect (w.fam.orders.get r.id) .notFound
  require (((w.fam.byOrder.get r.id).bind (·.location)).isNone) .policy
  require (o.revision == r.expected) .policy
  require (o.status == .pending && o.done.isEmpty) .policy
  require (o.valid w.fam.syntaxOk) .malformed
  require (o.order.assigns != r.assigns) .malformed
  require ((r.order o.order).valid w.fam.syntaxOk) .malformed
  require (w.fam.assignable r.assigns) .policy
  setFam { w.fam with
    orders := w.fam.orders.put r.id { o with order := r.order o.order, revision := r.next } }

theorem Revise.ok_iff (a r w w') : (Revise.exec a r).run w = .ok ((), w') ↔
    w.authz.holds a issues = true ∧ w.fam.isAuto r.id = false ∧ r.expected + 1 ≤ u64Max ∧
    (r.expected != 0) = true ∧ r.next = r.expected + 1 ∧
    ∃ o, w.fam.orders.get r.id = some o ∧
    ((w.fam.byOrder.get r.id).bind (·.location)).isNone = true ∧ o.revision = r.expected ∧
    o.status = .pending ∧ o.done.isEmpty = true ∧ o.valid w.fam.syntaxOk = true ∧
    (o.order.assigns != r.assigns) = true ∧ (r.order o.order).valid w.fam.syntaxOk = true ∧
    w.fam.assignable r.assigns = true ∧
    w' = { w with fam := { w.fam with
      orders := w.fam.orders.put r.id { o with order := r.order o.order, revision := r.next } } } := by
  isi_ok [Revise.exec]

theorem Revise.within (a r) : (Revise.exec a r).Within Effects.tables := by
  unfold Revise.exec; effects

theorem Revise.authority {a r w w'} (h : (Revise.exec a r).run w = .ok ((), w')) :
    w.authz.holds a issues = true := ((Revise.ok_iff ..).1 h).1

/-- The assignment revision strictly increases and only before any completion. -/
theorem Revise.monotone {a r w w'} (h : (Revise.exec a r).run w = .ok ((), w')) :
    ∃ o o', w.fam.orders.get r.id = some o ∧ w'.fam.orders.get r.id = some o' ∧
      o'.revision = o.revision + 1 ∧ o.done = [] ∧ o'.done = [] ∧ o.status = .pending := by
  obtain ⟨_, _, _, _, hn, o, ho, _, he, hs, hd, _, _, _, _, rfl⟩ := (Revise.ok_iff ..).1 h
  have hd : o.done = [] := List.isEmpty_iff.1 hd
  exact ⟨o, _, ho, Table.get_put_same _ _ _, by rw [he]; exact hn, hd, hd, hs⟩

isi "iroha.instruction.v1::sorafs::IssueReplicationOrder" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::IssueReplicationOrder",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::pub(crate) fn validate_stored_pin_approval_history(",
    "crates/sorafs_manifest/src/capacity.rs::impl ReplicationOrderV1 {"]
  model := Issue.exec
  characterization := [Issue.ok_iff]
  effects := [Issue.within]
  authority := [Issue.authority]
  invariant := [Issue.once]

isi "iroha.instruction.v1::sorafs::ReviseReplicationOrderAssignments" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs.rs::impl Execute for iroha_data_model::isi::sorafs::ReviseReplicationOrderAssignments",
    "crates/iroha_core/src/smartcontracts/isi/sorafs.rs::pub(crate) fn validate_stored_replication_order("]
  model := Revise.exec
  characterization := [Revise.ok_iff]
  effects := [Revise.within]
  authority := [Revise.authority]
  invariant := [Revise.monotone]

end Iroha.Isi.SorafsMarket.Replication
