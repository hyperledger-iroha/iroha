import Sumeragi.DriverOutbox

/-! Local transport calls made by a reached Workers::dispatch send operation.
The outer gate is entered once per operation. The production NodeNet wrapper
enters the shared gate again for each peer. Atomic observations, encoding,
catchable unwinds and the underlying Net backend are interfaces here. -/
namespace Sumeragi.DriverTransport
open DriverOutbox

structure Frame where
  instanceId : Nat
  trafficClass : Nat
  bytes : List UInt8
  deriving DecidableEq, Repr

structure Wire where
  encode : Nat → Option (List UInt8)
  instanceOf : Nat → Nat
  classOf : Nat → Nat

def frame (wire : Wire) (packet : Nat) : Option Frame :=
  (wire.encode packet).map fun bytes => ⟨wire.instanceOf packet, wire.classOf packet, bytes⟩

private def closedBit : Nat := 1
private def operation : Nat := 2

/-- The word read by the successful atomic update or the read that refused
entry. Checked addition also denies entry when the operation count is full. -/
def admits (width word : Nat) : Bool :=
  decide (word &&& closedBit = 0 ∧ word + operation < 2^width)

theorem admits_iff (width word : Nat) :
    admits width word = true ↔ word % 2 = 0 ∧ word + 2 < 2^width := by
  simp [admits, closedBit, operation]

inductive Outcome where | admitted | backpressured | closed | rejected | unwind
  deriving DecidableEq, Repr

structure PeerStep where
  gateWord : Nat
  outcome : Outcome

/-- A gate observation and backend outcome for this particular occurrence.
The occurrence index distinguishes duplicate peer identities. An unwind
can come from the backend call or from dropping its returned handle. -/
abbrev Steps := Nat → Nat → PeerStep

structure Visits where
  wrappers : List Nat := []
  physical : List (Nat × Frame) := []
  unwound : Bool := false
  deriving DecidableEq, Repr

def visit (width : Nat) (steps : Steps) (f : Frame) (i : Nat) : List Nat → Visits
  | [] => {}
  | p :: rest =>
    let here := steps i p
    let entered := admits width here.gateWord
    let tail := if entered && here.outcome == .unwind then {unwound := true}
                else visit width steps f (i+1) rest
    ⟨p :: tail.wrappers, (if entered then [(p,f)] else []) ++ tail.physical, tail.unwound⟩

/-- Reaching one physical call needs admission through its own gate and normal
returns from earlier calls. The selected call may itself unwind. -/
theorem visitSelected (width : Nat) (steps : Steps) (f : Frame) (start idx : Nat)
    (peers : List Nat) (dest : Nat) (atPeer : peers[idx]? = some dest)
    (gate : ∀ j p, j ≤ idx → peers[j]? = some p → admits width (steps (start+j) p).gateWord = true)
    (normal : ∀ j p, j < idx → peers[j]? = some p → (steps (start+j) p).outcome ≠ .unwind) :
    (visit width steps f start peers).physical[idx]? = some (dest,f) := by
  induction idx generalizing start peers with
  | zero =>
    cases peers with
    | nil => simp at atPeer
    | cons p rest =>
      simp at atPeer
      subst p
      have enter := gate 0 dest (by omega) (by simp)
      simp [visit,show admits width (steps start dest).gateWord = true by simpa using enter]
  | succ idx ih =>
    cases peers with
    | nil => simp at atPeer
    | cons p rest =>
      have enter := gate 0 p (by omega) (by simp)
      have returns := normal 0 p (by omega) (by simp)
      simp only [Nat.add_zero] at enter returns
      have later := ih (start+1) rest (by simpa using atPeer)
        (fun j k bound found => by
          simpa [Nat.add_assoc,Nat.add_comm,Nat.add_left_comm] using gate (j+1) k (by omega) (by simpa using found))
        (fun j k bound found => by
          simpa [Nat.add_assoc,Nat.add_comm,Nat.add_left_comm] using normal (j+1) k (by omega) (by simpa using found))
      simpa [visit,enter,returns] using later

structure Result where
  stopped : Bool := false
  encodes : List Nat := []
  sends : Visits := {}
  deriving DecidableEq, Repr

def dispatchSend (width outer : Nat) (wire : Wire) (steps : Steps) (to : List Nat) (packet : Nat) : Result :=
  if !(admits width outer) then {stopped := true}
  else match frame wire packet with
    | none => {encodes := [packet]}
    | some f => {encodes := [packet], sends := visit width steps f 0 to}

/-- Only Send operations have this projection. The caller reached this
position in the polled batch without an earlier abort. -/
def dispatchOp (width outer : Nat) (wire : Wire) (steps : Steps) : Op → Option Result
  | .send to packet => some (dispatchSend width outer wire steps to packet)
  | _ => none

/-- The ordered operations actually reached across the supplied serviced
batches. A worker error stops the loop; a contained transport unwind only
ends the current recipient loop. Other worker arms supply their own result. -/
def dispatchLoop (run : Nat → Op → Result) (i : Nat) : List Op → List (Op × Result)
  | [] => []
  | op :: ops =>
    let result := run i op
    (op,result) :: (if result.stopped then [] else dispatchLoop run (i+1) ops)

/-- A contained unwind (or an ordinary encoding failure) does not prevent
dispatch from reaching the following operation. That operation must enter
the gate for itself. -/
theorem continuesAfterSend (run : Nat → Op → Result) (i : Nat) (peers : List Nat) (packet : Nat)
    (later : List Op) (width outer : Nat) (wire : Wire) (steps : Steps)
    (gate : admits width outer = true)
    (uses : run i (.send peers packet) = dispatchSend width outer wire steps peers packet) :
    dispatchLoop run i (.send peers packet :: later) =
      (.send peers packet,dispatchSend width outer wire steps peers packet) :: dispatchLoop run (i+1) later := by
  cases f : frame wire packet <;> simp [dispatchLoop, uses, dispatchSend, gate, f]

private theorem atPosition (run : Nat → Op → Result) (i : Nat) (pre : List Op) (op : Op) (post : List Op)
    (continues : ∀ j x, pre[j]? = some x → (run (i+j) x).stopped = false) :
    (op, run (i+pre.length) op) ∈ dispatchLoop run i (pre ++ op :: post) := by
  induction pre generalizing i with
  | nil => simp [dispatchLoop]
  | cons x xs ih =>
    have first := continues 0 x (by simp)
    simp only [Nat.add_zero] at first
    simp only [List.cons_append, dispatchLoop, first, Bool.false_eq_true, if_false]
    apply List.mem_cons_of_mem
    simpa [Nat.add_assoc,Nat.add_left_comm,Nat.add_comm] using ih (i+1) (fun j x found => by
      simpa [Nat.add_assoc,Nat.add_left_comm,Nat.add_comm] using continues (j+1) x (by simpa using found))

/-- Apply any of the reached-Send results to a poll theorem. Identify one
concrete occurrence in the polled list, then require the preceding operations
to continue. Each occurrence may observe distinct gate and transport states. -/
theorem reachedPolledSend {pending : List Op} {loads : List (List Op)} {peers : List Nat} {packet : Nat}
    (polled : Op.send peers packet ∈ polls pending loads) :
    ∃ pre post, polls pending loads = pre ++ .send peers packet :: post ∧
      ∀ (run : Nat → Op → Result) (width outer : Nat) (wire : Wire) (steps : Steps),
        (∀ j x, pre[j]? = some x → (run j x).stopped = false) →
        run pre.length (.send peers packet) = dispatchSend width outer wire steps peers packet →
        (.send peers packet,dispatchSend width outer wire steps peers packet) ∈ dispatchLoop run 0 (polls pending loads) := by
  obtain ⟨pre, post, cut⟩ := List.append_of_mem polled
  refine ⟨pre,post,cut,?_⟩
  intro run width outer wire steps continues dispatch
  rw [cut, ← dispatch]
  simpa using atPosition run 0 pre (.send peers packet) post (by simpa using continues)

private theorem dispatchAt (run : Nat → Op → Result) (start idx : Nat) (ops : List Op) (op : Op)
    (selected : ops[idx]? = some op)
    (earlier : ∀ j x, j < idx → ops[j]? = some x → (run (start+j) x).stopped = false) :
    (dispatchLoop run start ops)[idx]? = some (op, run (start+idx) op) := by
  induction idx generalizing start ops with
  | zero =>
    cases ops with
    | nil => simp at selected
    | cons x xs =>
      simp at selected
      subst x
      simp [dispatchLoop]
  | succ idx ih =>
    cases ops with
    | nil => simp at selected
    | cons x xs =>
      have first := earlier 0 x (by omega) (by simp)
      simp only [Nat.add_zero] at first
      have tail := ih (start+1) xs (by simpa using selected) (fun j y lt found => by
        simpa [Nat.add_assoc, Nat.add_left_comm, Nat.add_comm] using
          earlier (j+1) y (by omega) (by simpa using found))
      simpa [dispatchLoop, first, Nat.add_assoc, Nat.add_left_comm, Nat.add_comm] using tail

/-- A specific polled occurrence retains its index and its own gate and
transport result, even when the same send also occurs earlier in the batch. -/
theorem reachedPolledSendAt {pending : List Op} {loads : List (List Op)} {idx : Nat}
    {peers : List Nat} {packet : Nat} (polled : (polls pending loads)[idx]? = some (.send peers packet))
    (run : Nat → Op → Result) (width outer : Nat) (wire : Wire) (steps : Steps)
    (earlier : ∀ j x, j < idx → (polls pending loads)[j]? = some x → (run j x).stopped = false)
    (selected : run idx (.send peers packet) = dispatchSend width outer wire steps peers packet) :
    (dispatchLoop run 0 (polls pending loads))[idx]? =
      some (.send peers packet, dispatchSend width outer wire steps peers packet) := by
  rw [← selected]
  simpa using dispatchAt run 0 idx (polls pending loads) (.send peers packet) polled (by simpa using earlier)

theorem outerDenied {width outer wire steps to packet} (denied : admits width outer = false) :
    dispatchSend width outer wire steps to packet = {stopped := true} := by simp [dispatchSend, denied]

theorem encodeFailed {width outer wire steps to packet} (gate : admits width outer = true)
    (failed : wire.encode packet = none) :
    dispatchSend width outer wire steps to packet = {encodes := [packet]} := by simp [dispatchSend, gate, frame, failed]

theorem emptyRecipients {width outer wire steps packet} (gate : admits width outer = true) :
    dispatchSend width outer wire steps [] packet = {encodes := [packet]} := by
  cases h : frame wire packet <;> simp [dispatchSend, gate, h, visit]

/-- Each returned status, including Backpressured and Rejected, is dropped.
It does not skip the next peer or invoke a retained retry handle. -/
theorem fullLoop (width : Nat) (steps : Steps) (f : Frame) (start : Nat) (peers : List Nat)
    (gate : ∀ i p, start ≤ i → i < start + peers.length → admits width (steps i p).gateWord = true)
    (normal : ∀ i p, start ≤ i → i < start + peers.length → (steps i p).outcome ≠ .unwind) :
    visit width steps f start peers = ⟨peers, peers.map (·,f), false⟩ := by
  induction peers generalizing start with
  | nil => rfl
  | cons p rest ih =>
    simp only [List.length_cons] at gate normal
    have next := ih (start+1) (fun i k lo hi => gate i k (by omega) (by omega))
      (fun i k lo hi => normal i k (by omega) (by omega))
    simp [visit, gate start p (by omega) (by omega), normal start p (by omega) (by omega), next]

/-- For the slot identified by a publication proof, a reached, normally
returning send calls each listed backend in order with the one encoded frame. -/
theorem polledSendAtToNet {pending : List Op} {loads : List (List Op)} {idx : Nat}
    {peers : List Nat} {packet : Nat} (polled : (polls pending loads)[idx]? = some (.send peers packet))
    (run : Nat → Op → Result) (width outer : Nat) (wire : Wire) (steps : Steps) (bytes : List UInt8)
    (earlier : ∀ j x, j < idx → (polls pending loads)[j]? = some x → (run j x).stopped = false)
    (selected : run idx (.send peers packet) = dispatchSend width outer wire steps peers packet)
    (entered : admits width outer = true) (encoded : wire.encode packet = some bytes)
    (gate : ∀ i p, i < peers.length → admits width (steps i p).gateWord = true)
    (normal : ∀ i p, i < peers.length → (steps i p).outcome ≠ .unwind) :
    let f : Frame := ⟨wire.instanceOf packet, wire.classOf packet, bytes⟩
    (dispatchLoop run 0 (polls pending loads))[idx]? =
      some (.send peers packet, ⟨false, [packet], ⟨peers, peers.map (·,f), false⟩⟩) := by
  have all := fullLoop width steps ⟨wire.instanceOf packet, wire.classOf packet, bytes⟩ 0 peers
    (fun i p _ hi => gate i p (by simpa using hi)) (fun i p _ hi => normal i p (by simpa using hi))
  simpa [dispatchSend, entered, frame, encoded, all] using
    reachedPolledSendAt polled run width outer wire steps earlier selected

theorem innerDenied (width : Nat) (steps : Steps) (f : Frame) (start : Nat) (peers : List Nat)
    (gate : ∀ i p, start ≤ i → i < start + peers.length → admits width (steps i p).gateWord = false) :
    visit width steps f start peers = ⟨peers, [], false⟩ := by
  induction peers generalizing start with
  | nil => rfl
  | cons p rest ih =>
    simp only [List.length_cons] at gate
    have next := ih (start+1) (fun i k lo hi => gate i k (by omega) (by omega))
    simp [visit, gate start p (by omega) (by omega), next]

/-- The failing peer's backend call has begun. Later peers of that operation
are untouched. Workers::dispatch contains the unwind and may continue to other
operations. This theorem covers unwinding, not process abort. -/
theorem unwindPrefix (width : Nat) (steps : Steps) (f : Frame) (start : Nat)
    (before : List Nat) (bad : Nat) (after : List Nat)
    (gate : ∀ i p, start ≤ i → i ≤ start + before.length → admits width (steps i p).gateWord = true)
    (normal : ∀ i p, start ≤ i → i < start + before.length → (steps i p).outcome ≠ .unwind)
    (panicAt : (steps (start+before.length) bad).outcome = .unwind) :
    visit width steps f start (before ++ bad :: after) =
      ⟨before ++ [bad], (before ++ [bad]).map (·,f), true⟩ := by
  induction before generalizing start with
  | nil =>
    simp only [List.length_nil, Nat.add_zero] at gate panicAt
    simp [visit, gate start bad (by omega) (by omega), panicAt]
  | cons p rest ih =>
    simp only [List.length_cons] at gate normal panicAt
    have next := ih (start+1) (fun i k lo hi => gate i k (by omega) (by omega))
      (fun i k lo hi => normal i k (by omega) (by omega))
      (by simpa [Nat.add_assoc, Nat.add_comm, Nat.add_left_comm] using panicAt)
    simp [visit, gate start p (by omega) (by omega), normal start p (by omega) (by omega), next]

/-- Compose the FIFO bound with a reached dispatch invocation. One successful
encode supplies the exact instance, traffic class and bytes to every physical
Net call, in order and including repeated recipients. No result here asserts
that an individual call admitted its frame or that a peer received it. -/
theorem pollToNet (own to : List Nat) (packet : Nat) (old after : List Op) (loads : List (List Op))
    (remote : recipients own to ≠ []) (enough : old.length / limit < loads.length)
    (width outer : Nat) (wire : Wire) (steps : Steps) (bytes : List UInt8)
    (entered : admits width outer = true) (encoded : wire.encode packet = some bytes)
    (gate : ∀ i p, i < (recipients own to).length → admits width (steps i p).gateWord = true)
    (normal : ∀ i p, i < (recipients own to).length → (steps i p).outcome ≠ .unwind) :
    let peers := recipients own to
    let op := Op.send peers packet
    let f : Frame := ⟨wire.instanceOf packet, wire.classOf packet, bytes⟩
    op ∈ polls (effect false own to packet old ++ after) loads ∧
      dispatchOp width outer wire steps op = some ⟨false, [packet], ⟨peers,peers.map (·,f),false⟩⟩ := by
  refine ⟨publishedSend own to packet old after loads remote enough, ?_⟩
  have all := fullLoop width steps ⟨wire.instanceOf packet,wire.classOf packet,bytes⟩ 0 (recipients own to)
    (fun i p _ hi => gate i p (by simpa using hi)) (fun i p _ hi => normal i p (by simpa using hi))
  simp [dispatchOp, dispatchSend, entered, frame, encoded, all]

def rustRules : List (String × String) := [
  ("transportOpGate", "let Some(_operation) = self.node_gate.enter() else { return Err(Worker::Loop); };"),
  ("transportOp", "Op::Send { to, msg } => contained(\"transport\", || {
    if let Some(frame) = serve::frame(&msg) { for peer in &to { drop(self.net.send(peer, &frame)); } } }),"),
  ("transportFrame", "pub fn frame(msg: &WireMessage) -> Option<Frame> { match msg.encode() {
    Ok(bytes) => Some(Frame { instance: *msg.instance(), class: msg.traffic_class(), bytes: bytes.into(), }),
    Err(error) => { iroha_logger::error!(%error,\"sumeragi message does not encode\"); None } } }"),
  ("transportContain", "fn contained(what: &str, f: impl FnOnce()) {
    if catch_unwind(AssertUnwindSafe(f)).is_err() { iroha_logger::error!(what, \"sumeragi driver backend panicked\"); } }"),
  ("physicalSend", "fn send(&self, to: &PublicKey, frame: &Frame) -> SendOutcome {
    let Some(_send) = self.gate.enter() else { return SendOutcome::Closed; }; gate_send(self.net.send(to, frame), &self.gate) }"),
  ("wrapBackpressure", "fn gate_send(outcome: SendOutcome, gate: &Arc<NodeGate>) -> SendOutcome { match outcome {
    SendOutcome::Backpressured(pending) => SendOutcome::Backpressured(Box::new(GatedSend {
    pending, gate: Arc::clone(gate), })), terminal => terminal, } }"),
  ("enterTransportGate", "pub(crate) fn enter(&self) -> Option<Operation<'_>> { self.state
    .try_update(Ordering::AcqRel, Ordering::Acquire, |state| { if state & CLOSED != 0 { return None; }
    state.checked_add(OPERATION) }).ok().map(|_| Operation(self)) }"),
  ("transportGateConstants", "const CLOSED: usize = " ++ toString closedBit ++
    "; const OPERATION: usize = " ++ toString operation ++ ";"),
  ("wrapTransport", "let net: Arc<dyn Net> = Arc::new(NodeNet {
    net: Arc::clone(&driver.net), gate: Arc::clone(&shared.node_gate), });"),
  ("dispatchOwners", "let workers = Workers { node_gate: Arc::clone(&shared.node_gate), net, observer,
    persist: persist_tx, exec: exec_tx, serve: serve_tx, };")]

private def controls : Prop :=
  let wire : Wire := ⟨fun _ => some [3,5], fun _ => 7, fun _ => 1⟩
  let f : Frame := ⟨7,1,[3,5]⟩
  let peers := [7,8,7,9]
  let steps : Steps := fun i _ => ⟨if i = 1 then 2^64-2 else 2, if i = 3 then .unwind else .backpressured⟩
  let closing : Steps := fun i _ => ⟨if i = 0 then 2 else 3, .rejected⟩
  dispatchSend 64 0 wire steps peers 45 = ⟨false,[45],⟨peers,[(7,f),(7,f),(9,f)],true⟩⟩ ∧
    dispatchSend 64 0 wire steps (peers ++ [10]) 45 = ⟨false,[45],⟨peers,[(7,f),(7,f),(9,f)],true⟩⟩ ∧
    dispatchSend 64 1 wire steps peers 45 = ⟨true,[],{}⟩ ∧
    dispatchSend 64 0 wire closing peers 45 = ⟨false,[45],⟨peers,[(7,f)],false⟩⟩ ∧
    dispatchSend 3 6 wire steps peers 45 = ⟨true,[],{}⟩ ∧
    dispatchSend 64 0 wire steps [] 45 = ⟨false,[45],{}⟩ ∧
    dispatchSend 64 0 {wire with encode := fun _ => none} steps peers 45 = ⟨false,[45],{}⟩

example : controls := by unfold controls; decide +kernel

end Sumeragi.DriverTransport
