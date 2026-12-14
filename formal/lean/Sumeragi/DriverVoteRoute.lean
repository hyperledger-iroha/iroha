import Sumeragi.DriverOrdering
import Sumeragi.DriverOutbox
import Sumeragi.CommitSelection
import Sumeragi.SafetyWitness

/-! Publication of a successfully recorded Prepare or Commit vote. Early routing
has at most one nonlocal proxy destination. Local pooling still runs when there
is no network action. The wire identity follows one full signed vote through
the O2 barrier, Kernel::effect and the outbound poll. -/
namespace Sumeragi.DriverVoteRoute
open DriverOutbox

structure Routing where
  stage : UInt8
  proxy : Nat
  myIndex : Option Nat
  committee : List Nat
  localKeys : List Nat
  deriving DecidableEq, Repr

/-- Inputs from the installed round. The topology supplies its permutation and
quorum size. Rust indexes the last seat of set A even when the permuted index
differs from the seat number. A valid round has a nonempty quorum within it. -/
def proxyAt (order : List UInt32) (q : Nat) (valid : 0 < q ∧ q ≤ order.length) : Nat :=
  (order[q - 1]'(by omega)).toNat

private def usizeOf (index : UInt32) (width : Nat) :=
  if index.toNat < 2^width then index.toNat else 2^width - 1

theorem exactIndex (index : UInt32) (width : Nat) (supported : 2^32 ≤ 2^width) :
    usizeOf index width = index.toNat := by
  have h := index.toNat_lt
  simp [usizeOf, Nat.lt_of_lt_of_le h supported]

structure Delivery where
  action : DriverBarrier.Action
  peers : List Nat
  deriving DecidableEq, Repr

/-- WireMessage::Vote, like Timeout, falls through the retained bulk-byte match. -/
def sendAction (to packet : Nat) : DriverBarrier.Action :=
  ⟨.Send,to,packet,DriverBarrier.timeoutPayloadBytes⟩

def broadcastAction (packet : Nat) : DriverBarrier.Action :=
  ⟨.Broadcast,0,packet,DriverBarrier.timeoutPayloadBytes⟩

private def broadcastStage : Nat := 2

def route (r : Routing) (packet : Nat) : Option Delivery :=
  if r.stage.toNat ≥ broadcastStage then
    let peers := recipients r.localKeys r.committee
    if peers.isEmpty then none else some ⟨broadcastAction packet,peers⟩
  else if some r.proxy != r.myIndex then do
    let key ← r.committee[r.proxy]?
    if r.localKeys.contains key then none else some ⟨sendAction key packet,[key]⟩
  else none

inductive Observation where | persist | network (d : Delivery) | pool (packet : Nat)
  deriving DecidableEq, Repr

private inductive CastStage where | route | pool
private def castStages := [CastStage.route, .pool]
private def CastStage.observe (r : Routing) (packet : Nat) : CastStage → List Observation
  | .route => ((DriverVoteRoute.route r packet).map Observation.network).toList
  | .pool => [.pool packet]
private def CastStage.rust : CastStage → String
  | .route => "self.route(&vote);"
  | .pool => "self.pool_insert(&vote);"

def cast (r : Routing) : Option Nat → List Observation
  | none => []
  | some packet => castStages.flatMap (CastStage.observe r packet)

theorem cast_success (r : Routing) (p : Nat) :
    cast r (some p) = ((route r p).map Observation.network).toList ++ [.pool p] := rfl

theorem localProxy (r : Routing) (p : Nat) (early : r.stage.toNat < 2)
    (mine : r.myIndex = some r.proxy) : cast r (some p) = [.pool p] := by
  simp [cast_success, route, broadcastStage, Nat.not_le_of_lt early, mine]

theorem remoteProxy (r : Routing) (p key : Nat) (early : r.stage.toNat < 2)
    (away : some r.proxy ≠ r.myIndex) (found : r.committee[r.proxy]? = some key)
    (remote : key ∉ r.localKeys) :
    cast r (some p) = [.network ⟨sendAction key p, [key]⟩, .pool p] := by
  simp [cast_success, route, broadcastStage, Nat.not_le_of_lt early, away, found, remote]

theorem quorumTailProxy (r : Routing) (order : List UInt32) (q : Nat) (valid : 0 < q ∧ q ≤ order.length)
    (p key : Nat) (early : r.stage.toNat < 2) (tail : r.proxy = proxyAt order q valid)
    (away : some (proxyAt order q valid) ≠ r.myIndex)
    (found : r.committee[proxyAt order q valid]? = some key) (remote : key ∉ r.localKeys) :
    cast r (some p) = [.network ⟨sendAction key p,[key]⟩, .pool p] :=
  remoteProxy r p key early (tail ▸ away) (tail ▸ found) remote

theorem atCommittee (r : Routing) (p : Nat) (late : 2 ≤ r.stage.toNat)
    (live : recipients r.localKeys r.committee ≠ []) :
    cast r (some p) = [.network ⟨broadcastAction p, recipients r.localKeys r.committee⟩, .pool p] := by
  simp [cast_success, route, broadcastStage, late, live]

/-- These are all conditions under which a stage-zero/one vote emits a
network action. The local pool is reached even for a missing or local key. -/
theorem earlyRoute_iff (r : Routing) (packet : Nat) (d : Delivery) (early : r.stage.toNat < 2) :
    route r packet = some d ↔ some r.proxy ≠ r.myIndex ∧
      ∃ key, r.committee[r.proxy]? = some key ∧ key ∉ r.localKeys ∧ ⟨sendAction key packet,[key]⟩ = d := by
  by_cases eq : some r.proxy = r.myIndex
  · simp [route, broadcastStage, Nat.not_le_of_lt early, eq]
  · cases found : r.committee[r.proxy]? with
    | none => simp [route, broadcastStage, Nat.not_le_of_lt early, eq, found]
    | some key =>
      by_cases own : key ∈ r.localKeys <;>
        simp [route, broadcastStage, Nat.not_le_of_lt early, eq, found, own]

theorem deliveryShape {r : Routing} {p : Nat} {d : Delivery} (selected : route r p = some d) :
    d.action.id = p ∧ d.action.bytes = 0 ∧
    (d.action.kind = .Broadcast ∨ d.action.kind = .Send ∧ d.peers = [d.action.source]) := by
  simp only [route] at selected
  split at selected
  · split at selected <;> cases selected
    exact ⟨rfl,rfl,.inl rfl⟩
  · split at selected
    · cases key : r.committee[r.proxy]? with
      | none => simp [key] at selected
      | some k =>
        simp only [key] at selected
        change (if r.localKeys.contains k then none else some ⟨sendAction k p,[k]⟩) = some d at selected
        split at selected <;> cases selected
        exact ⟨rfl,rfl,.inr ⟨rfl,rfl⟩⟩
    · cases selected

/-- Target metadata retained with this particular routed occurrence. Other
effects in the released batch retain their own addresses. -/
def destinations (d : Delivery) (others : DriverBarrier.Action → List Nat) (a : DriverBarrier.Action) :=
  if a = d.action then d.peers else others a

/-- For a specific occurrence returned by the barrier, both unicast and
broadcast reach the dispatcher within one plus floor(older FIFO ops / 64)
successful polls. Terminal publication recovery can instead cancel sends. -/
theorem releasedToPollAt {r : Routing} {packet : Nat} {d : Delivery} (selected : route r packet = some d)
    (own : List Nat) (others : DriverBarrier.Action → List Nat) (otherOps : DriverBarrier.Action → List Op)
    (old : List Op) (pre post : List DriverBarrier.Action) (loads : List (List Op))
    (peers : recipients own d.peers ≠ [])
    (enough : (old ++ pre.flatMap (operations own (destinations d others) otherOps)).length / limit < loads.length) :
    (polls (old ++ (pre ++ d.action :: post).flatMap (operations own (destinations d others) otherOps)) loads)[
      (old ++ pre.flatMap (operations own (destinations d others) otherOps)).length]? =
        some (.send (recipients own d.peers) packet) := by
  obtain ⟨id,_,kind⟩ := deliveryShape selected
  rw [← id]
  rcases kind with broad | ⟨one,target⟩
  · simpa only [destinations, if_pos rfl] using
      pollReleasedAt own (destinations d others) otherOps d.action broad old pre post loads
        (by simpa only [destinations, if_pos rfl] using peers) enough
  · have remote : d.action.source ∉ own := by
      intro mine
      simp [target, recipients, mine] at peers
    simpa [target,recipients,remote] using
      pollUnicastAt own (destinations d others) otherOps d.action one old pre post loads remote enough

theorem releasedToPoll {r : Routing} {packet : Nat} {d : Delivery} (selected : route r packet = some d)
    (own : List Nat) (others : DriverBarrier.Action → List Nat) (otherOps : DriverBarrier.Action → List Op)
    (old : List Op) (pre post : List DriverBarrier.Action) (loads : List (List Op))
    (peers : recipients own d.peers ≠ [])
    (enough : (old ++ pre.flatMap (operations own (destinations d others) otherOps)).length / limit < loads.length) :
    Op.send (recipients own d.peers) packet ∈
      polls (old ++ (pre ++ d.action :: post).flatMap (operations own (destinations d others) otherOps)) loads :=
  List.mem_of_getElem? (releasedToPollAt selected own others otherOps old pre post loads peers enough)

/-- With no pending safety record a retransmission passes directly from
Kernel::route to Kernel::effect. Empty recipient lists still suppress the op. -/
theorem immediateToPoll {r : Routing} {packet : Nat} {d : Delivery} (selected : route r packet = some d)
    (s : DriverPipeline.State) (clear : s.barrier.pending = none)
    (own : List Nat) (old : List Op) (loads : List (List Op)) (remote : recipients own d.peers ≠ [])
    (enough : old.length / limit < loads.length) :
    (DriverPipeline.routeHeld s d.action).2 = some d.action ∧
    Op.send (recipients own d.peers) packet ∈ polls
      (old ++ operations own (destinations d (fun _ => [])) (fun _ => []) d.action) loads := by
  constructor
  · exact (DriverBarrier.admitImmediate s.barrier d.action).mpr (.inl clear)
  · simpa only [List.nil_append, List.flatMap_cons, List.flatMap_nil, List.append_nil] using
      releasedToPoll selected own (fun _ => []) (fun _ => []) old [] [] loads remote
        (by simpa using enough)

/-- An emitted network action meets a live O2 barrier. Capacity is sufficient
at admission and the writer services all outstanding work after its retry
deadline, with no new writes or evicting arrivals during service. -/
theorem servicedRouteToPoll {r : Routing} {packet : Nat} {d : Delivery} (selected : route r packet = some d)
    {s : DriverPipeline.State} {stored seq} (path : DriverPipeline.Reached stored s)
    (waiting : s.barrier.pending = some seq) (room : s.barrier.held.length + 1 ≤ s.barrier.effectsLimit)
    (byteRoom : s.barrier.bytes ≤ s.barrier.bytesLimit) (now : DriverPersistence.Time)
    (ready : DriverPersistence.due s.writes now = true)
    (own : List Nat) (others : DriverBarrier.Action → List Nat) (otherOps : DriverBarrier.Action → List Op)
    (old : List Op) (loads : List (List Op)) (remote : recipients own d.peers ≠ [])
    (enough : (old ++ (s.barrier.held.map Prod.snd).flatMap
      (operations own (destinations d others) otherOps)).length / limit < loads.length) :
    let held := DriverPipeline.routeHeld s d.action
    let drained := DriverOrdering.cycles now (DriverPersistence.live s.writes).length held.1
    held.2 = none ∧ drained.2 = s.barrier.held.map Prod.snd ++ [d.action] ∧
      Op.send (recipients own d.peers) packet ∈
        polls (old ++ drained.2.flatMap (operations own (destinations d others) otherOps)) loads := by
  obtain ⟨_,charge,kind⟩ := deliveryShape selected
  have gated : DriverBarrier.gated d.action = true := by
    rcases kind with h | ⟨h,_⟩ <;> simp [DriverBarrier.gated, h] <;> decide
  have notFetch : d.action.kind ≠ .FetchPayload := by rcases kind with h | ⟨h,_⟩ <;> simp [h]
  let held := DriverPipeline.routeHeld s d.action
  have admitted := DriverBarrier.heldOnAdmit s.barrier seq d.action waiting gated
  have delayed : held.2 = none := congrArg Prod.snd admitted
  have retained : held.1.barrier.held = s.barrier.held ++ [(seq,d.action)] := by
    change (DriverBarrier.admit s.barrier d.action).1.held = _
    rw [admitted]
    exact DriverBarrier.holdWithinLimits notFetch room (by simpa [charge] using byteRoom)
  obtain ⟨_,_,released⟩ := DriverOrdering.drainAfterWrites (DriverPipeline.Reached.offer path d.action) now ready
  have batch : (DriverOrdering.cycles now (DriverPersistence.live s.writes).length held.1).2 =
      s.barrier.held.map Prod.snd ++ [d.action] := by
    change _ = held.1.barrier.held.map Prod.snd at released
    simpa only [retained,List.map_append,List.map_cons,List.map_nil] using released
  refine ⟨delayed,batch,?_⟩
  dsimp only
  change _ ∈ polls (old ++ (DriverOrdering.cycles now _ held.1).2.flatMap _) _
  rw [batch]
  exact releasedToPoll selected own others otherOps old _ [] loads remote enough

structure CommitFields where
  instanceId : Nat
  epoch : Nat
  height : SigningRefinement.View
  view : SigningRefinement.View
  value : Value
  deriving DecidableEq, Repr

structure SignedCommit where
  fields : CommitFields
  signer : Nat
  signature : Nat
  deriving DecidableEq, Repr

/-- The signer for the Commit domain receives the exact observed preimage
fields. A refusal terminates record_vote before routing and local pooling. -/
def recordCommit (f : CommitFields) (slot index : Nat) (sign : Nat → CommitFields → Option Nat) :=
  (sign slot f).map (fun sig => SignedCommit.mk f index sig)

structure CommitSite where
  instanceId : Nat
  epoch : Nat
  height : SigningRefinement.View
  view : SigningRefinement.View
  signer : Option (Nat × Nat)
  timeout : Option Nat
  cached : Bool
  hasSafety : Bool
  inSetA : Bool
  high : Option CommitSelection.Candidate

def CommitSite.fields (s : CommitSite) (value : Value) : CommitFields := ⟨s.instanceId,s.epoch,s.height,s.view,value⟩

def tryCommit (s : CommitSite) (r : Routing) (sign : Nat → CommitFields → Option Nat)
    (packetId : SignedCommit → Nat) : List Observation := Id.run do
  let some (slot,index) := s.signer | return []
  if SigningRefinement.voteFenced s.timeout s.view.val || s.cached || !s.hasSafety then return []
  let some x := CommitSelection.select s.high s.view false | return []
  if !s.inSetA && r.stage.toNat < 1 then return []
  return .persist :: cast r ((recordCommit (s.fields x) slot index sign).map packetId)

/-- Every Commit forwarded by this normal-build path carries both commitments
of the authenticated high PrepareQC at the current view. Successful local
pool insertion is modeled by its call, whose internal effects follow route. -/
theorem commitFromQC {c : Committee} (history : History c) (s : CommitSite) (r : Routing)
    (sign : Nat → CommitFields → Option Nat) (packetId : SignedCommit → Nat) {slot index sig x}
    (me : s.signer = some (slot,index)) (openFence : SigningRefinement.voteFenced s.timeout s.view.val = false)
    (empty : s.cached = false) (record : s.hasSafety = true) (eligible : s.inSetA = true ∨ 1 ≤ r.stage.toNat)
    (high : s.high = some ⟨s.view,x⟩) (auth : ∀ q, s.high = some q → PrepareQC history q.view.val q.value)
    (signed : sign slot (s.fields x) = some sig) :
    let packet := packetId ⟨s.fields x,index,sig⟩
    PrepareQC history s.view.val x ∧ tryCommit s r sign packetId =
      .persist :: (((route r packet).map Observation.network).toList ++ [.pool packet]) := by
  have select := (CommitSelection.select_iff s.high s.view x).mpr high
  have stage : ¬ (s.inSetA = false ∧ r.stage.toNat = 0) := by
    rcases eligible with a | late
    · simp [a]
    · intro ⟨_, zero⟩; omega
  refine ⟨CommitSelection.castHasPrepareQC history s.high auth ((CommitSelection.cast_iff ..).mpr high), ?_⟩
  simp [tryCommit, me, openFence, empty, record, select, stage, recordCommit, signed, cast_success]

def routeRust := "pub(super) fn route(&mut self, vote: &Vote) {
  if self.stage >= " ++ toString broadcastStage ++ " { let to = self.members_except_me();
    self.broadcast(to, WireMessage::Vote(vote.clone())); return; }
  let tail = self.rnd.proxy_tail();
  if Some(tail) != self.my_index() && let Some(to) = self.member_key(tail) {
    self.send(to, WireMessage::Vote(vote.clone())); } }"

def castRust := "pub(super) fn cast_vote(&mut self, me: super::Me, kind: VoteKind,
  (bh, result): (Hash32, Hash32),) { if let Some(vote) = self.record_vote(me, kind, (bh, result)) { " ++
  String.intercalate " " (castStages.map CastStage.rust) ++ " } }"

def tryCommitRust := "pub(super) fn try_commit(&mut self) {
  let Some(me) = self.signer() else { return; }; let view = self.view; " ++ SigningRefinement.voteFenceRust ++
  " if self.mine.commit.is_some() || self.safety.is_none() { return; } " ++ CommitSelection.selectRust ++
  " if !self.rnd.in_set_a(me.index) && (self.stage < 1 || cfg!(sumeragi_mutation = \"ML3\")) {
    return; } self.persist(); " ++ CommitSelection.castRust ++ " }"

def rustRules : List (String × String) := [
  ("voteRoute", routeRust), ("castVote", castRust), ("tryCommitVote", tryCommitRust),
  ("coreSendVote", "fn send(&mut self, to: PublicKey, msg: WireMessage) {
    if !self.is_local_key(&to) { self.out.push(Action::Send { to, msg }); } }"),
  ("coreBroadcastVote", "fn broadcast(&mut self, to: Vec<PublicKey>, msg: WireMessage) {
    if !to.is_empty() { self.out.push(Action::Broadcast { to, msg }); } }"),
  ("voteMyIndex", "fn my_index(&self) -> Option<ValidatorIndex> { self.me.map(|me| me.index) }"),
  ("voteMemberKey", "fn member_key(&self, index: ValidatorIndex) -> Option<PublicKey> { self.cfg.committee.get(index).cloned() }"),
  ("voteProxyTail", "pub fn proxy_tail(&self) -> ValidatorIndex { self.order[self.q - 1] }"),
  ("voteCommitteeGet", "pub fn get(&self, index: ValidatorIndex) -> Option<&PublicKey> { self.members.get(usize_of(index)) }"),
  ("voteUsizeIndex", "pub(crate) fn usize_of(index: ValidatorIndex) -> usize { usize::try_from(index).unwrap_or(usize::MAX) }"),
  ("forwardUnicast", "Action::Send { to, msg } => self.send(vec![to], msg),"),
  ("voteHeader", "let signing_kind = match kind { VoteKind::Prepare => crate::api::SigningKind::Prepare,
    VoteKind::Commit => crate::api::SigningKind::Commit, }; let preimage = crate::preimage::vote_preimage(
    kind, &self.instance, &self.cfg.epoch.id, self.height, self.view, &bh, &result, );"),
  ("commitSign", "else { self.sign(me.slot, signing_kind, self.height, self.view, &preimage)? };"),
  ("voteFooter", "let vote = Vote { kind, instance: self.instance, epoch: self.cfg.epoch.id,
    height: self.height, view: self.view, block_hash: bh, result, signer: me.index, sig, };
    match kind { VoteKind::Prepare => self.mine.prepare = Some(vote.clone()), VoteKind::Commit => self.mine.commit = Some(vote.clone()), }
    self.t_lastvote = Some(self.now); let t_retx = self.pm.t_retx(self.view);
    self.retx[usize::from(kind == VoteKind::Commit)] = Some(Retx { next: self.now.saturating_add(
    retransmit_spacing(1, t_retx, self.local.rebroadcast_interval, )), k: 1, sent: self.now, }); Some(vote)")]

private def limits : Prop :=
  let early : Routing := ⟨1,2,some 0,[22,23,24,25],[22]⟩
  let wide := {early with stage := 2}
  let sig := 931
  let remote : Delivery := ⟨sendAction 24 sig,[24]⟩
  let all : Delivery := ⟨broadcastAction sig,[23,24,25]⟩
  let before := List.replicate limit (.report 0)
  cast early (some sig) = [.network remote,.pool sig] ∧
    cast {early with myIndex := some 2} (some sig) = [.pool sig] ∧
    cast {early with localKeys := [22,24]} (some sig) = [.pool sig] ∧
    cast {early with proxy := 4} (some sig) = [.pool sig] ∧
    cast wide (some sig) = [.network all,.pool sig] ∧ cast wide none = [] ∧
    let queued := before ++ operations [22] (fun _ => []) (fun _ => []) remote.action
    Op.send [24] sig ∉ polls queued [[]] ∧ Op.send [24] sig ∈ polls queued [[],[]]

example : limits := by unfold limits; decide +kernel

private def witnessSite (x : Value) : CommitSite :=
  ⟨18,7,1,1,some (2,0),some 0,false,true,false,some ⟨1,x⟩⟩

/-- An authenticated view-one PrepareQC on a four-member execution enables
a set-B voter at stage one. The cast persists, forwards to the remote proxy
and then calls the local pool. A refusal only leaves the prior persistence. -/
theorem authenticatedExample :
    ∃ (C : Committee) (h : History C) (x : Value), C.members.length = 4 ∧ HonestRules h ∧
      PrepareQC h 1 x ∧
      let s := witnessSite x
      let r : Routing := ⟨1,2,some 0,[22,23,24,25],[22]⟩
      tryCommit s r (fun _ _ => some 187) SignedCommit.signature =
        [.persist,.network ⟨sendAction 24 187,[24]⟩,.pool 187] ∧
      tryCommit s r (fun _ _ => none) SignedCommit.signature = [.persist] ∧
      tryCommit {s with timeout := some 1} r (fun _ _ => some 187) SignedCommit.signature = [] := by
  obtain ⟨C,h,x,n,_,honest,_,qc⟩ := SafetyWitness.twoCommitViews
  exact ⟨C,h,x,n,honest,qc.honestPrepare honest,rfl,rfl,rfl⟩

end Sumeragi.DriverVoteRoute
