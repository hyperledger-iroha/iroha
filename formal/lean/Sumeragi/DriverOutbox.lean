import Sumeragi.DriverBarrier

/-! The outbound FIFO between Kernel::effect and Kernel::poll. Message and peer
identities are opaque. A returned Send hands the original packet to the dispatcher.
A publication-recovery event clears buffered sends before another poll. The
guard that drops a proposal of, or Prepare vote for, a refused block before this
filter is `DriverBodyHold.send`. -/
namespace Sumeragi.DriverOutbox

inductive Op where
  | send (to : List Nat) (packet : Nat)
  | report (id : Nat)
  | exec (id : Nat)
  deriving DecidableEq, Repr

def recipients (own to : List Nat) := to.filter (fun k => !own.contains k)

/-- Core::members_except_me traverses the committee in canonical order. The
kernel applies its local-key filter again, using the keys in its startup records. -/
def timeoutTargets (selected : DriverBarrier.Action) (coreKeys committee : List Nat)
    (others : DriverBarrier.Action → List Nat) (a : DriverBarrier.Action) :=
  if a = selected then recipients coreKeys committee else others a

theorem remoteMember (k : Nat) (driverKeys coreKeys committee : List Nat) :
    k ∈ recipients driverKeys (recipients coreKeys committee) ↔
      k ∈ committee ∧ k ∉ coreKeys ∧ k ∉ driverKeys := by
  simp [recipients, and_comm]

def send (own to : List Nat) (packet : Nat) (pending : List Op) :=
  let peers := recipients own to
  if peers.isEmpty then pending else pending ++ [.send peers packet]

def effect (publicationRecovery : Bool) (own to : List Nat) (packet : Nat) (pending : List Op) :=
  if publicationRecovery then pending else send own to packet pending

private def keepOnRecovery : Op → Bool
  | .send .. | .exec .. => false
  | .report .. => true

def collectRecovery (pending : List Op) := pending.filter keepOnRecovery

def limit : Nat := 64

/-- The first portion of the returned operations. Worker ops can be appended by
the same poll after these buffered messages and reports. -/
def poll (pending : List Op) := (pending.take limit,pending.drop limit)

/-- Additional operations can be appended between any two polls. Every step
services the outbound FIFO with normal publication enabled. -/
def polls (pending : List Op) : List (List Op) → List Op
  | [] => []
  | incoming :: later =>
    (poll pending).1 ++ polls ((poll pending).2 ++ incoming) later

theorem peer_iff {k own to} : k ∈ recipients own to ↔ k ∈ to ∧ k ∉ own := by
  simp [recipients]

theorem duringRecovery (own to packet) (pending : List Op) :
    effect true own to packet pending = pending ∧
    (∀ peers msg, Op.send peers msg ∉ collectRecovery pending) := by
  simp [effect,collectRecovery,keepOnRecovery]

/-- The selected operation is returned at exactly its original FIFO index.
Later arrivals and equal operations at other positions do not change it. -/
theorem fifoIndex (pre : List Op) (op : Op) (post : List Op) (loads : List (List Op))
    (enough : pre.length < loads.length * limit) :
    (polls (pre ++ op :: post) loads)[pre.length]? = some op := by
  induction loads generalizing pre post with
  | nil => simp at enough
  | cons incoming later ih =>
    simp only [List.length_cons, Nat.add_mul, Nat.one_mul] at enough
    by_cases here : pre.length < limit
    · simp only [polls, poll]
      rw [List.getElem?_append_left (by simp [List.length_take]; omega),
        List.getElem?_take_of_lt here, List.getElem?_append_right (Nat.le_refl _)]
      simp
    · have le : limit ≤ pre.length := by omega
      have batch : ((pre ++ op :: post).take limit).length = limit := by
        simp only [List.length_take,List.length_append,List.length_cons]; omega
      simp only [polls,poll]
      have past : ((pre ++ op :: post).take limit).length ≤ pre.length := by rwa [batch]
      rw [List.getElem?_append_right past, batch, List.drop_append_of_le_length le,
        List.append_assoc]
      have bound : (pre.drop limit).length < later.length * limit := by
        rw [List.length_drop]; omega
      simpa [List.length_drop] using ih (pre.drop limit) (post ++ incoming) bound

/-- When a timeout reaches the effect handler outside terminal publication
recovery, each intended nonlocal recipient is preserved in Rust iteration
order. The operation with its unchanged packet identity is returned within
one poll plus one poll per 64 older queued operations, even with new arrivals. -/
theorem publishedSendAt (own to : List Nat) (packet : Nat) (prior after : List Op)
    (loads : List (List Op)) (peers : recipients own to ≠ [])
    (service : prior.length / limit < loads.length) :
    (polls (effect false own to packet prior ++ after) loads)[prior.length]? =
      some (.send (recipients own to) packet) := by
  have appended : effect false own to packet prior = prior ++ [.send (recipients own to) packet] := by
    simp [effect,send,peers]
  rw [appended, List.append_assoc]
  apply fifoIndex prior _ after loads
  change prior.length / 64 < loads.length at service
  change prior.length < loads.length * 64
  omega

theorem publishedSend (own to : List Nat) (packet : Nat) (prior after : List Op)
    (loads : List (List Op)) (peers : recipients own to ≠ [])
    (service : prior.length / limit < loads.length) :
    Op.send (recipients own to) packet ∈ polls (effect false own to packet prior ++ after) loads :=
  List.mem_of_getElem? (publishedSendAt own to packet prior after loads peers service)

/-- Project buffered operations caused by effects in one released prefix. Other
effects may append arbitrary operations without moving earlier FIFO entries. -/
def operations (own : List Nat) (to : DriverBarrier.Action → List Nat)
    (other : DriverBarrier.Action → List Op) (a : DriverBarrier.Action) :=
  if a.kind = .Broadcast then effect false own (to a) a.id []
  else if a.kind = .Send then effect false own [a.source] a.id [] else other a

/-- Route a specific occurrence within the released batch. Its slot is
determined by previously buffered ops and earlier effects in that batch. -/
theorem pollReleasedAt (own : List Nat) (to : DriverBarrier.Action → List Nat)
    (other : DriverBarrier.Action → List Op) (a : DriverBarrier.Action) (kind : a.kind = .Broadcast)
    (old : List Op) (pre post : List DriverBarrier.Action) (loads : List (List Op))
    (peers : recipients own (to a) ≠ [])
    (count : (old ++ pre.flatMap (operations own to other)).length / limit < loads.length) :
    (polls (old ++ (pre ++ a :: post).flatMap (operations own to other)) loads)[
      (old ++ pre.flatMap (operations own to other)).length]? =
        some (.send (recipients own (to a)) a.id) := by
  have h := publishedSendAt own (to a) a.id (old ++ pre.flatMap (operations own to other))
    (post.flatMap (operations own to other)) loads peers count
  simpa [operations,effect,send,kind,peers,List.flatMap_append,List.append_assoc] using h

theorem pollReleased (own : List Nat) (to : DriverBarrier.Action → List Nat)
    (other : DriverBarrier.Action → List Op) (a : DriverBarrier.Action) (kind : a.kind = .Broadcast)
    (old : List Op) (pre post : List DriverBarrier.Action) (loads : List (List Op))
    (peers : recipients own (to a) ≠ []) (count : (old ++ pre.flatMap (operations own to other)).length / limit < loads.length) :
    Op.send (recipients own (to a)) a.id ∈ polls (old ++ (pre ++ a :: post).flatMap (operations own to other)) loads :=
  List.mem_of_getElem? (pollReleasedAt own to other a kind old pre post loads peers count)

/-- A unicast preserves its single destination and packet when a nonlocal
target passes the recovery guard. Older FIFO entries determine the poll bound. -/
theorem pollUnicastAt (own : List Nat) (to : DriverBarrier.Action → List Nat)
    (other : DriverBarrier.Action → List Op) (a : DriverBarrier.Action) (kind : a.kind = .Send)
    (old : List Op) (pre post : List DriverBarrier.Action) (loads : List (List Op))
    (remote : a.source ∉ own)
    (count : (old ++ pre.flatMap (operations own to other)).length / limit < loads.length) :
    (polls (old ++ (pre ++ a :: post).flatMap (operations own to other)) loads)[
      (old ++ pre.flatMap (operations own to other)).length]? = some (.send [a.source] a.id) := by
  have targets : recipients own [a.source] = [a.source] := by simp [recipients, remote]
  have h := publishedSendAt own [a.source] a.id (old ++ pre.flatMap (operations own to other))
    (post.flatMap (operations own to other)) loads (by simp [targets]) count
  simpa [operations, effect, send, kind, targets, List.flatMap_append, List.append_assoc] using h

theorem pollUnicast (own : List Nat) (to : DriverBarrier.Action → List Nat)
    (other : DriverBarrier.Action → List Op) (a : DriverBarrier.Action) (kind : a.kind = .Send)
    (old : List Op) (pre post : List DriverBarrier.Action) (loads : List (List Op))
    (remote : a.source ∉ own) (count : (old ++ pre.flatMap (operations own to other)).length / limit < loads.length) :
    Op.send [a.source] a.id ∈ polls (old ++ (pre ++ a :: post).flatMap (operations own to other)) loads :=
  List.mem_of_getElem? (pollUnicastAt own to other a kind old pre post loads remote count)

def recoveryGuardRust := "if matches!(self.exec.halted(), Some(HaltReason::PublicationRecoveryRequired { .. }))
  && !matches!(&action, Action::ServeBlocks { .. } | Action::ServePayload { .. }
    | Action::ReportEvidence(_) | Action::Halt(_)) { return; }"

def broadcastRust := "Action::Broadcast { to, msg } => self.send(to, msg),"

def localKeyRust := "fn is_local_key(&self, key: &PublicKey) -> bool {
  self.keys.iter().any(|k| &k.pk == key) }"

def membersRust := "fn members_except_me(&self) -> Vec<PublicKey> {
  self.cfg.committee.members().iter().filter(|key| !self.is_local_key(key)).cloned().collect() }"

def sendRust := "fn send(&mut self, to: Vec<PublicKey>, msg: WireMessage) {
  if self.signs_unstored(&msg) { return; }
  let to: Vec<PublicKey> = to.into_iter().filter(|k| !self.own.contains(k)).collect();
  if !to.is_empty() { self.out.push_back(Op::Send { to, msg }); } }"

def drainRust := "let batch = self.out.len().min(MAX_OPS_PER_POLL);
  let mut ops: Vec<Op> = self.out.drain(..batch).collect();"

def limitRust := "pub const MAX_OPS_PER_POLL: usize = " ++ toString limit ++ ";"

def clearRust := "self.out.retain(|op| !matches!(op, Op::Send { .. } | Op::Exec(_)));"

private def queued : List Op := List.replicate limit (.report 0)

/-- A matching send is already visible after one poll, but the second copy
at index 64 appears only on the second poll, before new arrivals. -/
theorem duplicateSlot :
    let op := Op.send [2] 17
    let prior := op :: List.replicate 63 (.report 0)
    let pending := prior ++ [op]
    (polls pending [[]])[0]? = some op ∧ (polls pending [[]])[64]? = none ∧
    (polls pending [[.report 6],[]])[64]? = some op ∧
    (polls pending [[.report 6],[]])[65]? = some (.report 6) := by decide +kernel
example : let pending := effect false [3] [8,3,9,8] 78 queued
    .send [8,9,8] 78 ∉ polls pending [[]] ∧
    .send [8,9,8] 78 ∈ polls pending [[.report 44],[]] ∧
    .send [8,9,8] 78 ∉ collectRecovery pending := by decide +kernel

end Sumeragi.DriverOutbox
