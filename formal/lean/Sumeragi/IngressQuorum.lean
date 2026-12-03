import Sumeragi.ReceivedQuorum

/-! A finite, quiet burst of authenticated, compatible votes at one stable
receiver. Ordering among peers is determined by ingress. Each counted turn
services ingress; priority ticks, other local inputs, and arrivals are outside
the counted turns. The authenticated relay need not be the vote's signer. -/
namespace Sumeragi.IngressQuorum
open VotePool VoteIngress ReceivedQuorum

def envelope (peer : Vote → Nat) (x : Vote) : Entry Vote := Envelope (peer x) x

/-- A sequence of actual queue insertions, before servicing this burst. -/
def pushBurst (cap : Nat) (peer : Vote → Nat) (q : Queue Vote) (xs : List Vote) :=
  xs.foldl (fun acc x => pushVote acc cap (peer x) x) q

private theorem pushRoom {q : Queue Vote} {cap : Nat} (peer : Vote → Nat) (x : Vote)
    (room : q.rows.length < cap) :
    pushVote q cap (peer x) x = {q with rows := q.rows ++ [envelope peer x]} := by
  simp only [pushVote,envelope]
  split
  · rename_i full
    have bound := Nat.le_trans full (List.length_filter_le _ _)
    omega
  · rfl

/-- Total room suffices for repeated deliveries by one relay, even with no
assumption about how votes are distributed among peer queues. -/
theorem noEviction (cap : Nat) (peer : Vote → Nat) (q : Queue Vote) (xs : List Vote)
    (room : q.rows.length + xs.length ≤ cap) :
    pushBurst cap peer q xs = {q with rows := q.rows ++ xs.map (envelope peer)} := by
  induction xs generalizing q with
  | nil => simp [pushBurst]
  | cons x xs ih =>
    have one : q.rows.length < cap := by simp at room; omega
    have later : (q.rows ++ [envelope peer x]).length + xs.length ≤ cap := by simp at room ⊢; omega
    change pushBurst cap peer (pushVote q cap (peer x) x) xs = _
    rw [pushRoom peer x one,ih _ later]
    simp

/-- A burst of (authenticated peer, frame bytes) passed to the node's
delivery path. A failed decode or gate check stops this successful-run projection. -/
def admitBurst (decode : List UInt8 → Option Vote) (a : Admission) :
    Queue Vote → List (Nat × List UInt8) → Option (Queue Vote)
  | q, [] => some q
  | q, (peer, bytes) :: rest =>
    (admitFrame decode (fun v => v.fields.instanceId) true a peer bytes q).bind
      (fun admitted => admitBurst decode a admitted rest)

theorem admittedFrames (decode : List UInt8 → Option Vote) (a : Admission)
    (peer : Vote → Nat) (bytes : Vote → List UInt8) (q : Queue Vote) (xs : List Vote)
    (gates : a.gateOpen = true ∧ a.alive = true ∧ a.lockAcquired = true ∧ a.stillOpen = true ∧ a.stillAlive = true)
    (frames : ∀ v ∈ xs, decode (bytes v) = some v ∧ v.fields.instanceId = a.instanceId ∧ peer v ∉ a.own) :
    admitBurst decode a q (xs.map (fun v => (peer v, bytes v))) = some (pushBurst a.cap peer q xs) := by
  induction xs generalizing q with
  | nil => rfl
  | cons v xs ih =>
    obtain ⟨decoded,context,remote⟩ := frames v (by simp)
    have first := (admission_iff (decode := decode) (instanceOf := fun v : Vote => v.fields.instanceId)
      (wireGateOpen := true) (a := a) (peer := peer v) (bytes := bytes v) (q := q)).mpr
      ⟨rfl,v,decoded,gates.1,gates.2.1,context,remote,gates.2.2.1,gates.2.2.2.1,gates.2.2.2.2,rfl⟩
    simpa only [List.map_cons,admitBurst,first,Option.bind_some,pushBurst,List.foldl_cons] using
      ih (pushVote q a.cap (peer v) v) (fun w member => frames w (List.mem_cons_of_mem _ member))

private def getVote (e : Entry Vote) := match e.payload with | .vote x => some x | _ => none

private theorem restoreEntries (peer : Vote → Nat) (batch : List (Entry Vote))
    (images : ∀ e ∈ batch, ∃ v, e = envelope peer v) :
    batch = (batch.filterMap getVote).map (envelope peer) := by
  induction batch with
  | nil => rfl
  | cons e es ih =>
    obtain ⟨v,rfl⟩ := images e (by simp)
    have tail := ih (fun e he => images e (List.mem_cons_of_mem _ he))
    change envelope peer v :: es = envelope peer v :: (es.filterMap getVote).map (envelope peer)
    rw [← tail]

/-- Order the votes by actual pop service. The witness equality retains the
peer as well as the signed vote in every position, including repeated peers. -/
theorem drainOrder (peer : Vote → Nat) (q : Queue Vote) (xs : List Vote) (every : Nat)
    (rows : q.rows = xs.map (envelope peer)) (room : q.sinceBulk + xs.length < 2^32) :
    ∃ served : List Vote, served.Perm xs ∧ drain every q xs.length = served.map (envelope peer) := by
  have perm := drain_perm q every xs.length (by simp [rows]) room
  rw [rows] at perm
  let actual := drain every q xs.length
  refine ⟨actual.filterMap getVote, ?_, ?_⟩
  · simpa [actual, List.filterMap_map,Function.comp_def,envelope,Envelope,getVote] using perm.filterMap getVote
  · apply restoreEntries
    intro e he
    obtain ⟨v,_,eq⟩ := List.mem_map.mp (perm.mem_iff.mp he)
    exact ⟨v,eq.symm⟩

/-- Starting with empty ingress and an empty receiver vote pool, a finite
burst is fully retained and reordered by ingress. The actual service order
first forms the QC on the q-th receive invocation. A stable current height,
eligible phase and view, verification, and available aggregation are explicit. -/
theorem queuedQuorum (r : Receiver) (agg : Aggregate) (raise : Raise) (peer : Vote → Nat)
    (x : Vote) (xs : List Vote) (q : Queue Vote) (cap every : Nat)
    (fit : Fits r.config.committee.length (x :: xs) x.fields)
    (valid : ∀ y ∈ x :: xs, ReceiveVote.Valid r.config y)
    (current : r.halted = false ∧ r.tip < x.fields.height ∧ x.fields.height = r.core.height ∧
      r.awaiting = false ∧ ReceiveVote.near r.core.view x.fields.view = true)
    (stage : 2 ≤ r.stage ∨ r.core.myIndex = some (r.core.proxy r.core.view)) (active : blocked r.site.high x = false)
    (available : CanAggregate agg (x::xs))
    (initial : q.rows = []) (capacity : quorum r.config.committee.length ≤ cap)
    (room : q.sinceBulk + quorum r.config.committee.length < 2^32) :
    let n := quorum r.config.committee.length
    let queued := pushBurst cap peer q (x :: xs)
    ∃ ordered qc, ordered.Perm (x :: xs) ∧ drain every queued n = ordered.map (envelope peer) ∧
      run r agg raise peer 0 empty ordered = some (n,qc) ∧ qc.fields = x.fields := by
  let queued := pushBurst cap peer q (x :: xs)
  have full := noEviction cap peer q (x :: xs) (by simpa [initial,fit.1] using capacity)
  have rows : queued.rows = (x :: xs).map (envelope peer) := by simp [queued,full,initial]
  have space : queued.sinceBulk + (x :: xs).length < 2^32 := by simpa only [queued,full,fit.1] using room
  obtain ⟨ordered,perm,drained⟩ := drainOrder peer queued (x :: xs) every rows space
  cases ordered with
  | nil => simp at perm
  | cons y ys =>
    have headFields := (fit.2.2 y (perm.mem_iff.mp (by simp))).1
    have suitable : Fits r.config.committee.length (y :: ys) y.fields :=
      ⟨perm.length_eq.trans fit.1,(perm.map Vote.signer).nodup_iff.mpr fit.2.1,
        fun v member => headFields ▸ fit.2.2 v (perm.mem_iff.mp member)⟩
    obtain ⟨qc,formed,same⟩ := receivedFreshQuorum r agg raise peer y ys suitable
      (fun v member => valid v (perm.mem_iff.mp member)) (headFields ▸ current) stage
      (by simpa [blocked,headFields] using active) (by simpa only [CanAggregate,sortedPerm perm fit.2.1] using available)
    exact ⟨y :: ys,qc,perm,fit.1 ▸ drained,formed,same.trans headFields⟩

private def demoVote (signer : Nat) : Vote :=
  ⟨⟨.commit,17,8,41,7,⟨13,21⟩⟩,signer,40 + signer⟩
private def demoPeer (v : Vote) := if v.signer = 1 then 2 else 9
private def demoReceiver : Receiver where
  config := ⟨17,8,[40,41,42,43],fun key _ sig => key == sig⟩
  core := ⟨41,7,empty,none,fun _ => 3,none,fun _ _ => false,fun _ => false⟩
  stage := 2
  tip := 40
  halted := false
  awaiting := false

-- At stage zero, the current proxy forms a QC in three serviced votes even
-- if stage reentry would halt. A non-proxy facing the identical votes takes
-- the reentrant branch under that callback and cannot return the outer QC.
example :
    let proxy := {demoReceiver with stage := 0, core := {demoReceiver.core with myIndex := some 3}}
    let other := {proxy with core := {proxy.core with myIndex := some 0}}
    let stop : Raise := fun p s => (p,{s with halted := true})
    let agg : Aggregate := fun sigs => if sigs == [40,41,42] then some 71 else none
    let order := [demoVote 1,demoVote 2,demoVote 0]
    run proxy agg stop demoPeer 0 empty order = some (3,⟨(demoVote 1).fields,[0,1,2],71⟩) ∧
    run other agg stop demoPeer 0 empty order = none := by decide +kernel

-- The second relay dequeues first. The two votes of the first relay retain
-- their FIFO order. Restricting a single relay to two slots evicts its oldest vote.
example :
    let burst := [demoVote 2,demoVote 0,demoVote 1]
    let q := pushBurst 3 demoPeer {} burst
    let order := [demoVote 1,demoVote 2,demoVote 0]
    let tooSmall := pushBurst 2 (fun _ => 9) {} burst
    drain 4 q 3 = order.map (envelope demoPeer) ∧
    run demoReceiver (fun sigs => if sigs == [40,41,42] then some 71 else none) (fun p s => (p,s))
      demoPeer 0 empty order = some (3,⟨(demoVote 1).fields,[0,1,2],71⟩) ∧
    tooSmall.rows = [Envelope 9 (demoVote 0), Envelope 9 (demoVote 1)] := by decide +kernel

end Sumeragi.IngressQuorum
