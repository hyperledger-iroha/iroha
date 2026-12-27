import Sumeragi.DriverPersistence

/-! The driver stores one exact candidate from a dispatched record. A successful
write can update only a local slot of the reducer's bounded replay pool.
This projection treats signature validation, matching the live local vote,
identity checks, retirement and the aggregation backend as explicit inputs.
The ordinary signer, lock and body-release transitions are outside this projection.
See BodyRetention.replayPrepareHolder for the authenticated-quorum argument. -/
namespace Sumeragi.PrepareReplay

open DriverPersistence

/-- `bytes` identifies the original signed message, including the signature.
`value` identifies the full (block, result) pair in one instance and epoch. -/
structure Vote where
  bytes : Nat
  signer : Nat
  view : Nat
  value : Nat
  deriving DecidableEq, Repr

abbrev Slot := Option (Nat × Vote)

/-- The projection of a successfully matched local Prepare is supplied only
for an exact record. A new dispatch replaces any prior association. -/
def poll (slot : Slot) (work : Option Entry) (lookup : Key → Nat → Option Vote) : Slot :=
  match work with
  | none => slot
  | some e =>
    match e.write with
    | .record k contents => (lookup k contents).map (fun vote => (e.seq, vote))
    | _ => none

theorem dispatched {slot : Slot} {e : Entry} {lookup : Key → Nat → Option Vote} {n v}
    (found : poll slot (some e) lookup = some (n, v)) :
    e.seq = n ∧ ∃ k bytes, e.write = .record k bytes ∧ lookup k bytes = some v := by
  cases e with
  | mk seq write =>
    cases write <;> simp [poll] at found ⊢
    grind

/-- The driver passes the reported sequence and the returned watermark
separately, consuming the slot on an exact success even if Core declines it. -/
def ack (slot : Slot) (seq durable : Nat) : Slot × Option Vote :=
  match slot with
  | none => (none, none)
  | some (id,v) =>
    if durable = seq ∧ id = seq then (none, some v) else (slot, none)

theorem ackExact {slot : Slot} {seq durable : Nat} {v : Vote}
    (sent : (ack slot seq durable).2 = some v) :
    durable = seq ∧ slot = some (seq,v) ∧ (ack slot seq durable).1 = none := by
  unfold ack at *
  split at sent <;> simp_all
  split at sent <;> simp_all

/-- A queued or failed write can leave a stale slot. When that sequence is
above the old watermark, even a stale completion cannot make it durable. -/
theorem acceptedWrite {q : Queue} {seq id : Nat} {v w : Vote} (future : q.durable < id)
    (sent : (ack (some (id,v)) seq (done q seq).durable).2 = some w) :
    id = seq ∧ v = w ∧ ∃ e, accepted q seq = some e := by
  obtain ⟨equal, binding, _⟩ := ackExact sent
  obtain ⟨rfl, rfl⟩ := Prod.mk.inj (Option.some.inj binding)
  refine ⟨rfl, rfl, ?_⟩
  cases h : accepted q id with
  | none => simp [done,h] at equal; omega
  | some e => exact ⟨e, rfl⟩

theorem flightAbove {q : Queue} {e : Entry} (ordered : Ordered q)
    (flight : q.flight = some e) : q.durable < e.seq :=
  (ordered.bounds e (by simp [live, flight])).1

/-- Collector projection. Only an exact local vote initializes it when the
current local signer and live-pool equality checks still succeed. -/
def install (pool : List Vote) (candidate : Option Vote) (valid : Bool) : List Vote :=
  match pool, candidate with
  | [], some v => if valid then [v] else []
  | _, _ => pool

/-- A peer can only append to an occupied collector. `verified` includes ordinary
wire guards, Prepare kind, height, instance, epoch and signature checks. -/
def receive (pool : List Vote) (incoming : Vote) (q view : Nat) (verified : Bool) : List Vote :=
  match pool with
  | [] => []
  | own :: _ =>
    if verified ∧ incoming.view = own.view ∧ incoming.view + 1 < view ∧
       incoming.value = own.value ∧ pool.length < q ∧
       incoming.signer ∉ pool.map Vote.signer then
      pool ++ [incoming]
    else pool

theorem origin (pool : List Vote) (incoming : Vote) (q view : Nat) (verified : Bool) :
    (receive pool incoming q view verified).head? = pool.head? := by
  cases pool <;> simp [receive]
  split <;> rfl

theorem bounded {pool : List Vote} {q : Nat} (bound : pool.length ≤ q)
    (distinct : (pool.map Vote.signer).Nodup) (incoming : Vote) (view : Nat) (verified : Bool) :
    let next := receive pool incoming q view verified
    next.length ≤ q ∧ (next.map Vote.signer).Nodup := by
  dsimp
  unfold receive
  split
  · simp
  · split
    · simp [List.nodup_append]
      grind
    · exact ⟨bound, distinct⟩

inductive Output where
  | own (message : Vote)
  | qc (votes : List Vote)
  deriving DecidableEq

/-- `retired` is evaluated first. The caller supplies the current certified
context and a bounded pool. Failed aggregation or verification sends nothing. -/
def emit (pool : List Vote) (q view : Nat) (retired requested certOK : Bool) : Option Output :=
  if retired then none else
  match pool with
  | [] => none
  | own :: _ =>
    if requested ∧ own.view + 1 < view then
      if pool.length = q then (if certOK then some (.qc pool) else none)
      else some (.own own)
    else none

theorem exactQuorum {pool votes : List Vote} {q view : Nat} {retired requested ok : Bool}
    (sent : emit pool q view retired requested ok = some (.qc votes)) :
    votes = pool ∧ votes.length = q ∧ ok ∧ requested ∧ ¬retired := by
  cases pool <;> simp [emit] at sent <;> grind

/-- Before any newer local acknowledgment, individual replay comes from the exact
successful writer acknowledgment. The remote message cannot replace it. -/
theorem replayOwn {slot : Slot} {seq durable q view : Nat} {incoming sent : Vote}
    {valid verified retired requested ok : Bool}
    (released : emit (receive (install [] (ack slot seq durable).2 valid) incoming q view verified)
      q view retired requested ok = some (.own sent)) :
    durable = seq ∧ slot = some (seq,sent) ∧ valid := by
  have head : ∀ xs, emit xs q view retired requested ok = some (.own sent) →
      xs.head? = some sent := by
    intro xs h
    cases xs <;> simp [emit] at h ⊢ <;> grind
  have h := head _ released
  rw [origin] at h
  cases hb : (ack slot seq durable).2 with
  | none => simp [install,hb] at h
  | some v =>
    cases valid <;> simp [install,hb] at h
    subst v
    exact ⟨(ackExact hb).1, (ackExact hb).2.1, rfl⟩

/-! Mixed restart. The collector projection keeps the order of the Rust
vector filtered to its first view. This projection also includes the head of
a possible newer collector, always an exact vote by that same local seat.
`Pair` below accounts for that entire second collector. -/

structure Pool where
  collector : List Vote
  relay : Option Vote
  requested : Bool
  relayNext : Bool
  deriving DecidableEq

/-- The first local vote comes from an acknowledged record or a verified
durable startup record. Each seed starts without peers or requests. -/
def seed (v : Vote) : Pool := ⟨install [] (some v) true, none, false, false⟩

/-- `trusted` covers the original durable local statement, not a peer
signature. The live context and local signer are fixed until retirement. -/
structure Valid (p : Pool) (q f : Nat) (trusted : Vote → Prop) : Prop where
  size : p.collector.length ≤ q
  unique : (p.collector.map Vote.signer).Nodup
  first : ∀ v, p.collector.head? = some v → trusted v
  same : ∀ v, p.collector.head? = some v →
    ∀ w ∈ p.collector, w.view = v.view ∧ w.value = v.value
  saved : ∀ r, p.relay = some r → 0 < f ∧ trusted r ∧
    ∃ v, p.collector.head? = some v ∧ r.signer = v.signer ∧ v.view < r.view

variable {p : Pool} {q f : Nat} {trusted : Vote → Prop}

theorem validSeed {v : Vote} (positive : 0 < q) (auth : trusted v) :
    Valid (seed v) q f trusted := by
  constructor <;> simp [seed, install, auth]
  exact positive

/-- A candidate must have survived the exact dispatch/ack match, be
strictly newer than every retained view and match the current local seat.
Revalidate at acknowledgment even if a newer record was dispatched. -/
def acknowledge (p : Pool) (candidate : Option Vote) (f : Nat) (valid : Bool) : Pool :=
  match p.collector.head?, candidate with
  | _, none => p
  | none, some v => if valid then seed v else p
  | some first, some v =>
    if valid ∧ 0 < f ∧ v.signer = first.signer ∧ first.view < v.view ∧
        p.relay.all (fun old => decide (old.view < v.view)) then
      {p with relay := some v}
    else p

theorem validAcknowledge (inv : Valid p q f trusted) (positive : 0 < q)
    (candidate : Option Vote) (valid : Bool)
    (localVote : ∀ v, candidate = some v → valid → trusted v) :
    Valid (acknowledge p candidate f valid) q f trusted := by
  unfold acknowledge
  split
  · exact inv
  · split
    · exact validSeed positive (localVote _ rfl ‹valid = true›)
    · exact inv
  · rename_i first v head
    split
    · rename_i ok
      refine ⟨inv.size, inv.unique, inv.first, inv.same, ?_⟩
      intro r hr
      change some v = some r at hr
      cases hr
      exact ⟨ok.2.1, localVote _ rfl ok.1, first, head, ok.2.2.1, ok.2.2.2.1⟩
    · exact inv

/-- Replacing a relay requires a new exact acknowledgment, including a
matching sequence, and cannot change the original quorum candidate. -/
theorem relayExact {slot : Slot} {seq durable : Nat} {valid : Bool} {first : Vote}
    (head : p.collector.head? = some first)
    (changed : (acknowledge p (ack slot seq durable).2 f valid).relay ≠ p.relay) :
    ∃ v, durable = seq ∧ slot = some (seq,v) ∧ valid ∧ 0 < f ∧
      v.signer = first.signer ∧ first.view < v.view ∧
      (∀ old, p.relay = some old → old.view < v.view) ∧
      acknowledge p (ack slot seq durable).2 f valid = {p with relay := some v} := by
  cases ha : (ack slot seq durable).2 with
  | none => simp [acknowledge, head, ha] at changed
  | some v =>
    obtain ⟨eq, binding, _⟩ := ackExact ha
    simp only [acknowledge, head, ha] at changed ⊢
    split at changed
    · rename_i ok
      refine ⟨v, eq, binding, ok.1, ok.2.1, ok.2.2.1, ok.2.2.2.1, ?_, if_pos ok⟩
      intro old h
      simpa [h] using ok.2.2.2.2
    · exact False.elim (changed rfl)

/-- Given the in-flight driver entry, a changed relay is the exact
signature from that accepted record, including its original bytes. -/
theorem relayRecord {slot : Slot} {seq : Nat} {valid : Bool} {first : Vote}
    {queue : Queue} {entry : Entry} {lookup : Key → Nat → Option Vote}
    (head : p.collector.head? = some first) (flight : queue.flight = some entry)
    (changed : (acknowledge p (ack (poll slot (some entry) lookup)
        seq (done queue seq).durable).2 f valid).relay ≠ p.relay) :
    accepted queue seq = some entry ∧ valid ∧
      ∃ v k bytes, entry.write = .record k bytes ∧ lookup k bytes = some v ∧
        acknowledge p (ack (poll slot (some entry) lookup)
          seq (done queue seq).durable).2 f valid = {p with relay := some v} := by
  obtain ⟨v, _, binding, checked, _, _, _, _, saved⟩ := relayExact head changed
  obtain ⟨eq, k, bytes, record, exactVote⟩ := dispatched binding
  exact ⟨(accepted_iff ..).mpr ⟨flight, eq⟩, checked, v, k, bytes, record, exactVote, saved⟩

/-- One view requests replay only upon an actual insertion. In particular,
a duplicate signer, a full collector and an unverified packet leave this
view's request unchanged. The complete vector joins both requests below. -/
def intake (p : Pool) (v : Vote) (q view : Nat) (verified : Bool) : Pool :=
  let next := receive p.collector v q view verified
  {p with collector := next, requested := p.requested || p.collector.length < next.length}

theorem remoteRelay {first v : Vote} (head : p.collector.head? = some first)
    (other : v.view ≠ first.view) (view : Nat) (verified : Bool) :
    intake p v q view verified = p := by
  cases hc : p.collector with
  | nil => simp [hc] at head
  | cons own rest =>
    simp [hc] at head
    subst own
    simp [intake, hc, receive, other]
    rw [← hc]

theorem validIntake (inv : Valid p q f trusted) (v : Vote) (view : Nat) (verified : Bool) :
    Valid (intake p v q view verified) q f trusted := by
  obtain ⟨bound, distinct⟩ := bounded inv.size inv.unique v view verified
  refine ⟨bound, distinct, ?_, ?_, ?_⟩
  · simpa only [intake, origin] using inv.first
  · simp only [intake, origin]
    intro first hf w hw
    cases hc : p.collector with
    | nil => simp [hc] at hf
    | cons own rest =>
      have eq : own = first := by simpa [hc] using hf
      subst own
      simp only [hc, receive] at hw
      split at hw
      · rename_i ok
        rcases List.mem_append.mp hw with left | right
        · exact inv.same first hf w (hc.symm ▸ left)
        · simp at right
          subst w
          exact ⟨ok.2.1, ok.2.2.2.1⟩
      · exact inv.same first hf w (hc.symm ▸ hw)
  · simpa only [intake, origin] using inv.saved

/-- The return bit is the next cadence phase. The exact collector has
priority even on an aggregation refusal. Only an individual vote can
be replaced by the strictly newer relay. Retirement clears the phase. -/
def broadcast (p : Pool) (q view : Nat) (retired certOK : Bool) : Option Output × Bool :=
  if retired then (none, false) else
  match emit p.collector q view false p.requested certOK, p.relay with
  | some (.own first), some r =>
    if r.view + 1 < view then
      (some (.own (if p.relayNext then r else first)), !p.relayNext)
    else (some (.own first), p.relayNext)
  | out, _ => (out, p.relayNext)

/-- The QC path receives the exact filtered collector, with distinct
signers, one view and one value. A second vote of our own seat is never
counted. The cryptographic and aggregation verdicts are still required. -/
theorem broadcastQuorum (inv : Valid p q f trusted) {votes : List Vote} {view : Nat}
    {retired ok : Bool} (sent : (broadcast p q view retired ok).1 = some (.qc votes)) :
    votes = p.collector ∧ votes.length = q ∧ (votes.map Vote.signer).Nodup ∧
    ok ∧ p.requested ∧ ¬retired ∧
    (∀ first, votes.head? = some first →
      ∀ v ∈ votes, v.view = first.view ∧ v.value = first.value) ∧
    (∀ r, p.relay = some r → r ∉ votes) := by
  cases retired
  · have selected : emit p.collector q view false p.requested ok = some (.qc votes) := by
      unfold broadcast at sent
      simp only [Bool.false_eq_true, ↓reduceIte] at sent
      split at sent <;> grind
    obtain ⟨eq, count, checked, requested, _⟩ := exactQuorum selected
    subst votes
    refine ⟨rfl, count, inv.unique, checked, requested, by simp, inv.same, ?_⟩
    intro r hr member
    obtain ⟨_, _, first, head, _, newer⟩ := inv.saved r hr
    exact (Nat.ne_of_lt newer) (inv.same first head r member).1.symm
  · simp [broadcast] at sent

theorem broadcastLocal (inv : Valid p q f trusted) {v : Vote} {view : Nat}
    {retired ok : Bool} (sent : (broadcast p q view retired ok).1 = some (.own v)) :
    trusted v ∧ v.view + 1 < view ∧ p.requested ∧ ¬retired := by
  have own : ∀ w, emit p.collector q view false p.requested ok = some (.own w) →
      trusted w ∧ w.view + 1 < view ∧ p.requested := by
    intro w out
    have exactOwn : p.collector.head? = some w ∧ w.view + 1 < view ∧ p.requested := by
      cases hc : p.collector <;> simp [emit, hc] at out ⊢ <;> grind
    exact ⟨inv.first _ exactOwn.1, exactOwn.2⟩
  cases retired
  · unfold broadcast at sent
    simp only [Bool.false_eq_true, ↓reduceIte] at sent
    split at sent
    · rename_i first r hfirst hr
      have accepted := own first hfirst
      have relay := (inv.saved r hr).2.1
      split at sent <;> grind
    · grind
  · simp [broadcast] at sent

/-- With both collectors incomplete, two consecutive opportunities with an
eligible relay and continuing request send both local votes in either phase. -/
theorem twoOpportunities {first r : Vote} {view : Nat} {ok : Bool}
    (head : p.collector.head? = some first) (saved : p.relay = some r)
    (request : p.requested) (short : p.collector.length < q)
    (old : first.view + 1 < view) (eligible : r.view + 1 < view) :
    let a := broadcast p q view false ok
    let b := broadcast {p with relayNext := a.2} q view false ok
    b.2 = p.relayNext ∧
      ((a.1 = some (.own first) ∧ b.1 = some (.own r)) ∨
       (a.1 = some (.own r) ∧ b.1 = some (.own first))) := by
  have single : emit p.collector q view false p.requested ok = some (.own first) := by
    cases hc : p.collector with
    | nil => simp [hc] at head
    | cons v rest =>
      simp [hc] at head
      subst v
      rw [hc] at short
      simp only [List.length_cons] at short
      simp [emit, request, old, Nat.ne_of_lt short]
  cases phase : p.relayNext <;> simp [broadcast, single, saved, eligible, phase]

/-- The restarted recipient's authenticated first vote may be the newer
view. One additional signer can then occupy exactly one collector slot. -/
theorem mixedIntake {first r : Vote} {view : Nat} (room : 1 < q)
    (old : r.view + 1 < view) (same : r.view = first.view ∧ r.value = first.value)
    (peer : r.signer ≠ first.signer) :
    (intake (seed first) r q view true).collector = [first, r] ∧
      (intake (seed first) r q view true).requested := by
  simp [intake, seed, install, receive, peer, same.1, same.2, room, same.1 ▸ old]

/-- Rust's saturating one-view lookback has the same strict gap test at
the maximum representable view. -/
theorem saturatedGap {v current limit : Nat} (fits : current ≤ limit) :
    min (v + 1) limit < current ↔ v + 1 < current := by omega

/-! Separate collectors for a split first view and a common latest view.
The projections filter the same ordered vector by view. Each head must be
local and durable. A peer seat can occur once in each collector. -/
structure Pair where
  first : Pool
  latest : List Vote

def newer (r : Pair) : Pool := ⟨r.latest, none, r.first.requested, false⟩

structure ValidPair (r : Pair) (q f : Nat) (trusted : Vote → Prop) : Prop where
  first : Valid r.first q f trusted
  latest : Valid (newer r) q f trusted
  head : r.latest.head? = r.first.relay

variable {r : Pair}

def updatePair (r : Pair) (candidate : Option Vote) (f : Nat) (valid : Bool) : Pair :=
  let next := acknowledge r.first candidate f valid
  ⟨next, if next.relay = r.first.relay then r.latest else next.relay.toList⟩

/-- A newer acknowledgment retires exactly the old second collector and
its peer copies. It cannot replace the first local seed. -/
theorem validUpdatePair (inv : ValidPair r q f trusted) (positive : 0 < q)
    (candidate : Option Vote) (valid : Bool)
    (localVote : ∀ v, candidate = some v → valid → trusted v) :
    ValidPair (updatePair r candidate f valid) q f trusted := by
  have first := validAcknowledge inv.first positive candidate valid localVote
  unfold updatePair
  dsimp only
  split
  · rename_i h
    exact ⟨first, ⟨inv.latest.size, inv.latest.unique, inv.latest.first,
      inv.latest.same, by simp [newer]⟩, inv.head.trans h.symm⟩
  · refine ⟨first, ?_, by simp⟩
    cases hr : (acknowledge r.first candidate f valid).relay with
    | none => constructor <;> simp [newer]
    | some v =>
      have auth := (first.saved v hr).2.1
      constructor <;> simp [newer, auth]
      exact positive

/-- The two filters have disjoint views. Insert into the matching view and
join the request bits, retaining the original alternation phase. -/
def intakePair (r : Pair) (v : Vote) (q view : Nat) (verified : Bool) : Pair :=
  let a := intake r.first v q view verified
  let b := intake (newer r) v q view verified
  ⟨{a with requested := a.requested || b.requested}, b.collector⟩

theorem intakeRequested (v : Vote) (view : Nat) (verified : Bool) :
    let next := intakePair r v q view verified
    next.first.requested ↔ r.first.requested ∨
      r.first.collector.length < next.first.collector.length ∨
      r.latest.length < next.latest.length := by
  simp [intakePair, intake, newer]
  grind

theorem validIntakePair (inv : ValidPair r q f trusted) (v : Vote) (view : Nat)
    (verified : Bool) : ValidPair (intakePair r v q view verified) q f trusted := by
  have early := validIntake inv.first v view verified
  have late := validIntake inv.latest v view verified
  exact ⟨⟨early.size, early.unique, early.first, early.same, early.saved⟩,
    ⟨late.size, late.unique, late.first, late.same, by simp [newer]⟩,
    (origin r.latest v q view verified).trans inv.head⟩

/-- Replacing the latest seed drops all peer signatures from its former
view, retaining the entire original collector including its peer votes. -/
theorem replaceLatest {candidate : Option Vote} {valid : Bool} {first : Vote}
    (head : r.first.collector.head? = some first)
    (change : (acknowledge r.first candidate f valid).relay ≠ r.first.relay) :
    (updatePair r candidate f valid).latest = (acknowledge r.first candidate f valid).relay.toList ∧
    (updatePair r candidate f valid).first.collector = r.first.collector := by
  simp only [updatePair, if_neg change, true_and]
  cases candidate <;> simp [acknowledge, head]
  split <;> rfl

/-- Both views occupy one bounded vector. No peer can consume an extra
slot during replacement, and a zero-fault committee has no second view. -/
theorem pairBound (inv : ValidPair r q f trusted) :
    r.first.collector.length + r.latest.length ≤ if f = 0 then q else 2 * q := by
  have h := inv.first.size
  have l : r.latest.length ≤ q := inv.latest.size
  split
  · cases hlate : r.latest with
    | nil => simpa using h
    | cons v rest =>
      have rem := inv.head
      rw [hlate] at rem
      have pos := (inv.first.saved v rem.symm).1
      omega
  · omega

/-- Exact capacity of prepare_replay_slots. With a representable committee
vector of at least eight bytes per element, the doubling fits in usize
(ProfileSites.replay_footprint_fits). -/
def slots (n f : Nat) : Nat :=
  let q := n - f
  if q = n then q else 2 * q

section
variable {raw : List Vote} {first : Vote}

/-- The Rust vector may interleave views. Its first entry is the first
durable seed. Each stable filter preserves insertion and signer order. -/
structure Packed (r : Pair) (raw : List Vote) (first : Vote) : Prop where
  head : raw.head? = some first
  collector : raw.filter (fun v => v.view == first.view) = r.first.collector
  latest : raw.filter (fun v => v.view != first.view) = r.latest

theorem packedSeed (v : Vote) : Packed ⟨seed v, []⟩ [v] v := by
  constructor <;> simp [seed, install]

theorem Packed.firstHead (flat : Packed r raw first) :
    r.first.collector.head? = some first := by
  rw [← flat.collector]
  have head := flat.head
  cases raw with
  | nil => contradiction
  | cons x xs =>
    simp at head
    subst x
    simp

private theorem receiveShape (xs : List Vote) (v : Vote) (q view : Nat) (verified : Bool) :
    receive xs v q view verified = xs ∨
      receive xs v q view verified = xs ++ [v] ∧
        ∃ own, xs.head? = some own ∧ v.view = own.view := by
  cases xs with
  | nil => exact Or.inl rfl
  | cons own rest =>
    simp only [receive]
    split
    · rename_i accepted
      exact Or.inr ⟨rfl, own, rfl, accepted.2.1⟩
    · exact Or.inl rfl

private theorem laterView (inv : ValidPair r q f trusted) (flat : Packed r raw first)
    {v : Vote} (head : r.latest.head? = some v) : first.view < v.view := by
  obtain ⟨_, _, own, same, _, lt⟩ := inv.first.saved v (inv.head.symm.trans head)
  rw [flat.firstHead] at same
  cases same
  exact lt

/-- A remote insert grows exactly one filter and appends exactly one
entry. An unchanged pair consumes no slot and preserves both filters. -/
theorem packedIntake (inv : ValidPair r q f trusted) (flat : Packed r raw first)
    (v : Vote) (view : Nat) (verified : Bool) :
    let next := intakePair r v q view verified
    Packed next (if r.first.collector.length < next.first.collector.length ∨
                     r.latest.length < next.latest.length then raw ++ [v] else raw) first := by
  have keep : (raw ++ [v]).head? = some first := by
    have h := flat.head
    cases raw <;> simp_all
  have early := receiveShape r.first.collector v q view verified
  have late := receiveShape r.latest v q view verified
  rcases early with e | ⟨e, own, head, eq⟩
  · rcases late with l | ⟨l, later, head, eq⟩
    · constructor <;> simp [intakePair, intake, newer, e, l, flat.head, flat.collector, flat.latest]
    · have ne := Nat.ne_of_gt (eq.symm ▸ laterView inv flat head : first.view < v.view)
      constructor <;> simp [intakePair, intake, newer, e, l, keep, flat.collector, flat.latest, ne]
  · rw [flat.firstHead] at head
    cases head
    rcases late with l | ⟨_, later, head, eq'⟩
    · constructor <;> simp [intakePair, intake, newer, e, l, keep, flat.collector, flat.latest, eq]
    · have gt := laterView inv flat head
      omega

/-- Retaining entries of the original view before appending the next local
seed implements replacement independently of prior interleavings. -/
theorem packedReplace (flat : Packed r raw first) {candidate : Option Vote} {valid : Bool}
    {v : Vote} (inv : ValidPair (updatePair r candidate f valid) q f trusted)
    (change : (acknowledge r.first candidate f valid).relay ≠ r.first.relay)
    (saved : (acknowledge r.first candidate f valid).relay = some v) :
    Packed (updatePair r candidate f valid)
      (raw.filter (fun w => w.view == first.view) ++ [v]) first := by
  obtain ⟨latest, retain⟩ := replaceLatest flat.firstHead change
  obtain ⟨_, _, own, head, _, lt⟩ := inv.first.saved v saved
  rw [retain, flat.firstHead] at head
  cases head
  have ne := Nat.ne_of_gt lt
  have same : ∀ w ∈ r.first.collector, w.view = first.view := by
    intro w hw
    rw [← flat.collector] at hw
    simpa using (List.mem_filter.mp hw).2
  have all : r.first.collector.filter (fun w => w.view == first.view) = r.first.collector :=
    List.filter_eq_self.mpr fun w hw => by simp [same w hw]
  have none : r.first.collector.filter (fun w => w.view != first.view) = [] :=
    List.filter_eq_nil_iff.mpr fun w hw => by simp [same w hw]
  rw [flat.collector]
  constructor
  · have h := flat.firstHead
    cases h' : r.first.collector <;> simp_all
  · simp [retain, all, ne]
  · simp [latest, saved, none, ne]

/-- Looking up an incoming view, or filtering a quorum for aggregation,
returns one whole collector in its original order or no votes at all. -/
theorem packedFilter (inv : ValidPair r q f trusted) (flat : Packed r raw first) (view : Nat) :
    raw.filter (fun v => v.view == view) =
      if first.view = view then r.first.collector
      else if r.latest.head?.any (fun v => v.view == view) then r.latest else [] := by
  split
  · rename_i eq
    exact eq ▸ flat.collector
  · rename_i ne
    have other : raw.filter (fun v => v.view == view) =
        r.latest.filter (fun v => v.view == view) := by
      rw [← flat.latest, List.filter_filter]
      apply List.filter_congr
      intro w _
      by_cases eq : w.view = view
      · simp [eq, Ne.symm ne]
      · simp [eq]
    rw [other]
    cases head : r.latest with
    | nil => simp
    | cons v rest =>
      have same := inv.latest.same v (by simp [newer, head])
      simp only [newer, head] at same
      by_cases eq : v.view = view
      · simp only [List.head?_cons, Option.any_some, eq, beq_self_eq_true, if_true]
        apply List.filter_eq_self.mpr
        intro w hw
        simp [(same w hw).1, eq]
      · simp only [List.head?_cons, Option.any_some, beq_iff_eq, if_neg eq]
        apply List.filter_eq_nil_iff.mpr
        intro w hw
        simp [(same w hw).1, eq]

/-- The first view and all remaining entries partition the actual Rust vector.
The local vote heading the second projection is counted once. -/
theorem flatBound (inv : ValidPair r q f trusted) {n : Nat}
    (quorum : q = n - f)
    (flat : Packed r raw first) :
    raw.length ≤ slots n f ∧ slots n f ≤ 2 * n := by
  let view := first.view
  have partition : ∀ xs : List Vote,
      (xs.filter (fun v => v.view == view)).length +
        (xs.filter (fun v => v.view != view)).length = xs.length := by
    intro xs
    induction xs with
    | nil => rfl
    | cons v xs ih =>
      by_cases eq : v.view = view <;> simp [eq] <;> omega
  have counted := partition raw
  dsimp [view] at counted
  rw [flat.collector, flat.latest] at counted
  have bound := pairBound inv
  unfold slots
  dsimp only
  split at bound <;> split <;> omega

/-- Global committee bound for the vector, the separate dispatch cell and
the Core observation. Use conservative 64-bit bounds of 272 bytes per vote,
280 for the optional dispatch cell and 3309 per detached signature, excluding
allocator overhead. -/
theorem flatGlobal (inv : ValidPair r q f trusted) {n live : Nat}
    (size : n = 3 * f + 1) (legal : f ≤ 10) (quorum : q = n - f) (pools : live ≤ 6 * n)
    (flat : Packed r raw first) :
    raw.length ≤ slots n f ∧ slots n f ≤ 42 ∧ slots n f * 272 + 280 + 43 * 3309 ≤ 153991 ∧
    live + raw.length ≤ 6 * n + slots n f ∧ live + raw.length + 1 ≤ 229 := by
  have bound := (flatBound inv quorum flat).1
  unfold slots at *
  dsimp only at *
  split at bound <;> split <;> omega

end

/-- Priority goes to a complete first collector. If it is short, an exact
second collector may emit its own verified QC at the same cadence. -/
def broadcastPair (r : Pair) (q view : Nat) (retired ok : Bool) : Option Output × Bool :=
  if r.first.collector.length < q ∧ r.latest.length = q ∧
      r.latest.head?.any (fun v => decide (v.view + 1 < view)) then
    (emit r.latest q view retired r.first.requested ok, if retired then false else r.first.relayNext)
  else broadcast r.first q view retired ok

theorem pairQuorum (inv : ValidPair r q f trusted) {votes : List Vote} {view : Nat}
    {retired ok : Bool} (sent : (broadcastPair r q view retired ok).1 = some (.qc votes)) :
    (votes = r.first.collector ∨ votes = r.latest) ∧ votes.length = q ∧
    (votes.map Vote.signer).Nodup ∧ ok ∧ r.first.requested ∧ ¬retired ∧
    (∀ first, votes.head? = some first →
      ∀ v ∈ votes, v.view = first.view ∧ v.value = first.value) := by
  unfold broadcastPair at sent
  split at sent
  · obtain ⟨eq, count, checked, requested, active⟩ := exactQuorum sent
    subst votes
    exact ⟨Or.inr rfl, count, inv.latest.unique, checked, requested, active, inv.latest.same⟩
  · obtain ⟨eq, count, unique, checked, requested, active, same, _⟩ :=
      broadcastQuorum inv.first sent
    exact ⟨Or.inl eq, count, unique, checked, requested, active, same⟩

/-- Only exact trusted and eligible local votes can be rebroadcast. A full
newer collector never falls back to an individual vote on refusal. -/
theorem pairLocal (inv : ValidPair r q f trusted) {v : Vote} {view : Nat}
    {retired ok : Bool} (sent : (broadcastPair r q view retired ok).1 = some (.own v)) :
    trusted v ∧ v.view + 1 < view ∧ r.first.requested ∧ ¬retired := by
  unfold broadcastPair at sent
  split at sent
  · rename_i eligible
    have complete := eligible.2.1
    cases h : r.latest <;> simp [emit, h] at sent
    rw [h] at complete
    simp only [List.length_cons] at complete
    grind
  · exact broadcastLocal inv.first sent

/-- For two short collectors, both views continue to be retransmitted
within two eligible opportunities, in the original alternation phase. -/
theorem pairCadence {first latest : Vote} {view : Nat} {ok : Bool}
    (head : r.first.collector.head? = some first) (saved : r.first.relay = some latest)
    (request : r.first.requested) (short : r.first.collector.length < q)
    (shorter : r.latest.length < q) (old : first.view + 1 < view)
    (eligible : latest.view + 1 < view) :
    let a := broadcastPair r q view false ok
    let b := broadcastPair {r with first.relayNext := a.2} q view false ok
    b.2 = r.first.relayNext ∧
      ((a.1 = some (.own first) ∧ b.1 = some (.own latest)) ∨
       (a.1 = some (.own latest) ∧ b.1 = some (.own first))) := by
  simpa [broadcastPair, Nat.ne_of_lt shorter] using
    twoOpportunities (ok := ok) head saved request short old eligible

/-- Once all exact votes for the newer view arrive and aggregation succeeds,
the next eligible opportunity can recover it without a restart. -/
theorem latestProgress {view : Nat} {v : Vote}
    (short : r.first.collector.length < q) (complete : r.latest.length = q)
    (head : r.latest.head? = some v) (old : v.view + 1 < view) (request : r.first.requested) :
    (broadcastPair r q view false true).1 = some (.qc r.latest) := by
  have eligible : r.latest.head?.any (fun x => decide (x.view + 1 < view)) := by
    simp [head, old]
  simp only [broadcastPair, if_pos (And.intro short (And.intro complete eligible))]
  cases h : r.latest with
  | nil => simp [h] at head
  | cons a rest =>
    simp [h] at head
    subst a
    rw [h] at complete
    simp [emit, request, old, complete]

/-! Dispatch and R4 restart. A durable entry separates the opaque reservation
projection from optional evidence. The driver holds the decorated entry while
the queue tracks its sequence. The existing poll and ack lemmas use only the
reservation projection. The fixed signer and live context are inputs. -/

structure Record where
  reservation : Nat
  view : Option Nat
  earlier : Option Vote

def retainFirst (record : Record) (raw : List Vote) (live : Bool) : Record :=
  match record.earlier, raw.head?, record.view with
  | none, some v, some view =>
    if live ∧ v.view < view then {record with earlier := some v} else record
  | _, _, _ => record

theorem dispatchPreserves (record : Record) (raw : List Vote) (live : Bool) :
    (retainFirst record raw live).reservation = record.reservation ∧
    (retainFirst record raw live).view = record.view := by
  unfold retainFirst
  split
  · split <;> exact ⟨rfl, rfl⟩
  · exact ⟨rfl, rfl⟩

/-- Only the first durable local vote in the packed collector can supply
new evidence. Peer signatures cannot replace it, including on retry. -/
theorem retainedHead {raw : List Vote} {v : Vote} {id view : Nat}
    (inv : ValidPair r q f trusted) (flat : Packed r raw v) (lt : v.view < view) :
    retainFirst ⟨id, some view, none⟩ raw true = ⟨id, some view, some v⟩ ∧ trusted v ∧
    ∀ other live, retainFirst ⟨id, some view, some v⟩ other live = ⟨id, some view, some v⟩ := by
  refine ⟨?_, inv.first.first _ flat.firstHead, ?_⟩
  · simp [retainFirst, flat.head, lt]
  · intros; rfl

/-- R4 starts with an empty vector. The two inputs are the exact signed
candidates after separate stored-body, signer and certificate checks. -/
def revive (earlier latest : Option Vote) (f : Nat) : Pair :=
  match earlier, latest with
  | none, none => ⟨⟨[], none, false, false⟩, []⟩
  | none, some v | some v, none => ⟨seed v, []⟩
  | some v, some w =>
    if f = 0 then ⟨seed v, []⟩ else ⟨{seed v with relay := some w}, [w]⟩

theorem validRevive {earlier latest : Option Vote} (positive : 0 < q)
    (firstOk : ∀ v, earlier = some v → trusted v)
    (lastOk : ∀ w, latest = some w → trusted w)
    (ordered : ∀ v w, earlier = some v → latest = some w →
      w.signer = v.signer ∧ v.view < w.view) :
    ValidPair (revive earlier latest f) q f trusted := by
  have single : ∀ v, trusted v → ValidPair ⟨seed v, []⟩ q f trusted := by
    intro v auth
    exact ⟨validSeed positive auth, by constructor <;> simp [newer], rfl⟩
  match earlier, latest with
  | none, none =>
    exact ⟨by constructor <;> simp [revive], by constructor <;> simp [revive, newer], rfl⟩
  | some v, none => exact single v (firstOk v rfl)
  | none, some w => exact single w (lastOk w rfl)
  | some v, some w =>
    have ord := ordered v w rfl rfl
    have auth := lastOk w rfl
    by_cases zero : f = 0
    · simpa [revive, zero] using single v (firstOk v rfl)
    · have pos : 0 < f := Nat.pos_of_ne_zero zero
      have agree : revive (some v) (some w) f = updatePair ⟨seed v, []⟩ (some w) f true := by
        simp [revive, zero, updatePair, seed, install, acknowledge, pos, ord.1, ord.2]
      rw [agree]
      apply validUpdatePair (single v (firstOk v rfl)) positive
      simpa using auth

/-- Neither missing body suppresses the other seed. With two eligible votes
the packed vector consists of exactly the two original local statements. -/
theorem packedRestart {v w : Vote} (eligible : Vote → Bool) (positive : 0 < f)
    (ordered : v.view < w.view) :
    let a := (some v).filter eligible
    let b := (some w).filter eligible
    let pair := revive a b f
    match (a.toList ++ b.toList) with
    | [] => pair.first.collector = [] ∧ pair.latest = []
    | x :: xs => Packed pair (x :: xs) x := by
  have ne := Nat.ne_of_gt ordered
  cases hv : eligible v <;> cases hw : eligible w <;>
    simp [Option.filter, hv, hw, revive, Nat.ne_of_gt positive]
  · exact packedSeed w
  · exact packedSeed v
  · constructor <;> simp [seed, install, ne]

/-- Reviewed original method and branch tokens. The checker also verifies
their unconditional owners and the single driver call after PersistQueue.done. -/
def rustRules : List (String × String) := [
  ("replayThreshold", r#"pub const fn fault_threshold(n: usize) -> usize {
    n.saturating_sub(1) / 3
}"#),
  ("replayQuorum", r#"pub const fn quorum(n: usize) -> usize {
    if cfg!(sumeragi_mutation = "MS13") {
        return 2 * fault_threshold(n) + 1;
    }
    n - fault_threshold(n)
}"#),
  ("replaySlots", r#"pub(crate) const fn prepare_replay_slots(n: usize) -> usize {
    let q = crate::types::quorum(n);
    if q == n { q } else { q.saturating_mul(2) }
}"#),
  ("replayBound", r#"pub fn bound(n: usize, local: &LocalParams, window: u64) -> Self {
    let sync_batch = usize::from(local.sync_batch);
    let window = usize::try_from(window).unwrap_or(usize::MAX);
    Self {
        votes: 3 * 2 * n + prepare_replay_slots(n),
        timeouts: n,
        fresh_payloads: 1,
        control_peers: n,
        blocks: 6,
        exec_entries: 6,
        wants: 5,
        pending_apply: 2,
        sync_entries: 2 * sync_batch,
        sync_bytes: 2 * usize::try_from(local.sync_max_bytes).unwrap_or(usize::MAX),
        peers: n + usize::try_from(local.max_observers).unwrap_or(usize::MAX),
        recent_headers: window.saturating_add(2),
        configs: 4,
        cert_cache: 4 * n,
        evidence_keys: 3 * (3 * n + 1),
        probe: n,
    }
}"#),
  ("replayFootprint", r#"fn footprint(&self) -> Footprint {
    Footprint {
        votes: self.votes.len() + self.prepare_replay.votes.len(),
        timeouts: self.timeouts.iter().flatten().count(),
        fresh_payloads: usize::from(
            self.fresh_build
                .as_ref()
                .is_some_and(|build| build.payload.is_some()),
        ),
        control_peers: self.control_received.len(),
        blocks: self.blocks.len(),
        exec_entries: self.exec.len(),
        wants: self.wants.len(),
        pending_apply: self.pending_apply.len(),
        sync_entries: self.sync.buffer.len(),
        sync_bytes: self.sync.buffer_bytes,
        peers: self.peers.len(),
        recent_headers: self.recent_headers.len(),
        configs: self.configs.len(),
        cert_cache: self.cert_cache.set.len(),
        evidence_keys: self.reported.len(),
        probe: self.probe.len(),
    }
}"#),
  ("replayRecover", r#"pub(super) fn recover_prepare(
    &mut self,
    parent: u64,
    actions: &[crate::api::Action],
    stored: &[(u64, crate::types::Hash32, u64)],
) {
    // Only the original R4 state may seed this slot. A re-committed or
    // advanced tip needs its own catch-up. No live safety write can be
    // mistaken for a record read from the durable store.
    if self.tip.height != parent
        || Some(self.height) != parent.checked_add(1)
        || actions
            .iter()
            .any(|action| matches!(action, crate::api::Action::PersistSafety(_)))
    {
        return;
    }
    let Some(record) = self.safety.as_ref() else {
        return;
    };
    let first = record
        .first_prepare
        .clone()
        .filter(|_| !cfg!(sumeragi_mutation = "ML40"));
    let last = record.prepare.zip(record.prepare_signature.clone());
    let capacity = crate::api::prepare_replay_slots(self.n());
    for (prepared, sig) in [first, last].into_iter().flatten() {
        if let Some(vote) = self.stored_prepare(stored, prepared, sig) {
            if self.prepare_replay.votes.is_empty() {
                self.prepare_replay.votes = Vec::with_capacity(capacity);
            }
            self.prepare_replay.votes.push(vote);
            if self.cfg.committee.f() == 0 {
                break;
            }
        }
    }
}"#),
  ("replayRetain", r#"pub fn retain_first_prepare(&self, record: &mut SafetyRecord) {
    let Some(first) = self.prepare_replay.votes.first() else {
        return;
    };
    let Some(me) = self.signer() else {
        return;
    };
    if cfg!(sumeragi_mutation = "ML39")
        || self.halted.is_some()
        || self.high_pqc.is_some()
        || record.lock.is_some()
        || record.first_prepare.is_some()
        || record.instance != self.instance
        || record.epoch != self.cfg.epoch.id
        || record.height != self.height
        || self.key_of_slot(me.slot) != Some(&record.key)
        || first.kind != VoteKind::Prepare
        || first.signer != me.index
        || first.instance != record.instance
        || first.epoch != record.epoch
        || first.height != record.height
        || record.prepare.is_none_or(|last| first.view >= last.view)
    {
        return;
    }
    record.first_prepare = Some((
        RecordedVote {
            view: first.view,
            block_hash: first.block_hash,
            result: first.result,
        },
        first.sig.clone(),
    ));
}"#),
  ("replayStored", r#"fn stored_prepare(
    &self,
    stored: &[(u64, crate::types::Hash32, u64)],
    prepared: RecordedVote,
    sig: crate::types::Signature,
) -> Option<Vote> {
    let me = self.signer()?;
    let record = self.safety.as_ref()?;
    if self.halted.is_some()
        || self.high_pqc.is_some()
        || record.lock.is_some()
        || record
            .high_tc
            .as_ref()
            .is_some_and(|tc| tc.high_pqc.is_some())
        || record
            .timeout
            .as_ref()
            .is_some_and(|t| t.high_pqc.is_some())
        || record
            .proposal
            .as_ref()
            .and_then(|p| p.justify.as_ref())
            .is_some_and(|tc| tc.high_pqc.is_some())
        || record.instance != self.instance
        || record.epoch != self.cfg.epoch.id
        || record.height != self.height
        || self.key_of_slot(me.slot) != Some(&record.key)
        || !stored.iter().any(|&(height, hash, len)| {
            height == record.height && hash == prepared.block_hash && len != 0
        })
    {
        return None;
    }
    let vote = Vote {
        kind: VoteKind::Prepare,
        instance: record.instance,
        epoch: record.epoch,
        height: record.height,
        view: prepared.view,
        block_hash: prepared.block_hash,
        result: prepared.result,
        signer: me.index,
        sig,
    };
    self.verifier(&self.cfg).verify_vote(&vote).ok()?;
    Some(vote)
}"#),
  ("replayAck", r#"fn acknowledge_dispatched_prepare(&mut self, seq: u64, durable: u64) {
    if durable == seq
        && self
            .dispatched_prepare
            .as_ref()
            .is_some_and(|(id, _)| *id == seq)
        && let Some((_, vote)) = self.dispatched_prepare.take()
        && !cfg!(all(test, sumeragi_core_mutation = "HC1006"))
    {
        self.core.acknowledge_prepare(vote);
    }
}"#),
  ("replayDispatch", r#"pub fn dispatched_prepare(&self, record: &SafetyRecord) -> Option<Vote> {
    let me = self.signer()?;
    if self.halted.is_some()
        || self.high_pqc.is_some()
        || record.instance != self.instance
        || record.epoch != self.cfg.epoch.id
        || record.height != self.height
        || self.key_of_slot(me.slot) != Some(&record.key)
    {
        return None;
    }
    let prepared = record.prepare?;
    if self
        .prepare_replay
        .votes
        .iter()
        .any(|v| v.view >= prepared.view)
    {
        return None;
    }
    let vote = self.votes.get(VoteKind::Prepare, prepared.view, me.index)?;
    (vote.value() == (prepared.block_hash, prepared.result)
        && &vote.sig == record.prepare_signature.as_ref()?)
    .then(|| vote.clone())
}"#),
  ("replayAccept", r#"pub fn acknowledge_prepare(&mut self, vote: Vote) {
    if self.halted.is_some()
        || self.high_pqc.is_some()
        || vote.kind != VoteKind::Prepare
        || vote.height != self.height
        || vote.instance != self.instance
        || vote.epoch != self.cfg.epoch.id
        || self.signer().map(|me| me.index) != Some(vote.signer)
        || self.votes.get(vote.kind, vote.view, vote.signer) != Some(&vote)
    {
        return;
    }
    let capacity = crate::api::prepare_replay_slots(self.n());
    let votes = &mut self.prepare_replay.votes;
    let Some(first_view) = votes.first().map(|vote| vote.view) else {
        *votes = Vec::with_capacity(capacity);
        votes.push(vote);
        return;
    };
    // Replacing the newer vote retires all its peer signatures as well.
    // Preserve the entire first collector, including its received votes.
    // ML41 omits the newer collector, including its local vote for restarted peers.
    if self.cfg.committee.f() == 0
        || cfg!(sumeragi_mutation = "ML41")
        || votes.iter().any(|v| v.view >= vote.view)
    {
        return;
    }
    votes.retain(|v| v.view == first_view);
    votes.push(vote);
}"#),
  ("replayRequest", r#"pub fn request_prepare_replay(&mut self) {
    if !self.prepare_replay.votes.is_empty() {
        self.prepare_replay.requested = true;
    }
}"#),
  ("replayRetire", r#"pub(super) fn retire_prepare_replay(&mut self) {
    if let Some(own) = self.prepare_replay.votes.first()
        && (self.halted.is_some()
            || self.high_pqc.is_some()
            || own.height != self.height
            || own.epoch != self.cfg.epoch.id
            || self.signer().map(|me| me.index) != Some(own.signer))
    {
        self.prepare_replay = PrepareReplay::default();
    }
}"#),
  ("replayIntake", r#"pub(super) fn receive_prepare_replay(&mut self, message: &WireMessage) {
    let WireMessage::Vote(vote) = message else {
        return;
    };
    let votes = &self.prepare_replay.votes;
    let Some(first) = votes.first() else {
        return;
    };
    if vote.kind != VoteKind::Prepare
        || vote.height != self.height
        || vote.view.saturating_add(1) >= self.view
    {
        return;
    }
    let mut collector = votes.iter().filter(|v| v.view == vote.view);
    let Some(own) = collector.clone().next() else {
        return;
    };
    if vote.value() != own.value()
        || collector.clone().count() >= self.cfg.committee.q()
        || collector.any(|prior| prior.signer == vote.signer)
        || self.verifier(&self.cfg).verify_vote(vote).is_err()
    {
        return;
    }
    // ML38 keeps the original relay and request but drops its validated
    // peer votes. Split first views can then stall despite a common latest quorum.
    if cfg!(sumeragi_mutation = "ML38") && vote.view != first.view {
        self.prepare_replay.requested = true;
        return;
    }
    self.prepare_replay.votes.push(vote.clone());
    self.prepare_replay.requested = true;
}"#),
  ("replayBroadcast", r#"pub(super) fn replay_prepare(&mut self) {
    self.retire_prepare_replay();
    let Some(own) = self.prepare_replay.votes.first() else {
        return;
    };
    if !self.prepare_replay.requested || own.view.saturating_add(1) >= self.view {
        return;
    }
    let pool = &self.prepare_replay.votes;
    let q = self.cfg.committee.q();
    let relay = pool
        .iter()
        .find(|v| v.view != own.view)
        .filter(|v| v.view.saturating_add(1) < self.view);
    // Prefer the first exact quorum. If the first views were split, the
    // latest stable view can still finish without a validator restart.
    let complete = std::iter::once(own)
        .chain(relay)
        .find(|candidate| pool.iter().filter(|v| v.view == candidate.view).count() == q);
    let message = if let Some(candidate) = complete {
        let collector = pool.iter().filter(|v| v.view == candidate.view);
        let mut votes = Vec::with_capacity(q);
        votes.extend(collector);
        let qc = match form_qc(&*self.crypto, self.n(), &votes) {
            Ok(qc) => qc,
            Err(crate::crypto::FormError::AggregationFailed(error)) => {
                self.local_fault(crate::api::LocalFault::AggregationFailed {
                    kind: crate::api::CertificateKind::Prepare,
                    height: candidate.height,
                    view: candidate.view,
                    error,
                });
                return;
            }
            Err(_) => return,
        };
        if self.verifier(&self.cfg).verify_qc(&qc).is_err() {
            return;
        }
        WireMessage::Qc(qc)
    } else if let Some(relay) = relay {
        // One message per opportunity, alternating while both are old.
        let send = if self.prepare_replay.relay_next {
            relay
        } else {
            own
        };
        self.prepare_replay.relay_next = !self.prepare_replay.relay_next;
        WireMessage::Vote(send.clone())
    } else {
        WireMessage::Vote(own.clone())
    };
    self.broadcast(self.members_except_me(), message);
}"#),
  ("replayRound", r#"round => {
    if !self.round_contradicts_record(&round) {
        self.receive_prepare_replay(&round);
        self.on_round_message(from, round);
    }
}"#),
  ("replayRefusal", r#"if self.custody.refused() != self.replay_refusals {
    self.replay_refusals = self.custody.refused();
    #[cfg(not(all(test, sumeragi_core_mutation = "HC1007")))]
    self.core.request_prepare_replay();
}"#),
  ("replayWrite", r#"if let Some((seq, mut write)) = self.persist.next(now) {
    self.dispatched_prepare = match &mut write {
        Write::Record(record) => {
            self.core.retain_first_prepare(record);
            self.core.dispatched_prepare(record).map(|vote| (seq, vote))
        }
        _ => None,
    };
    if matches!(&write, Write::Body(_)) {
        self.custody.publish_applied(self.exec.applied());
    }
    ops.push(Op::Persist { seq, write });
}"#)]

end Sumeragi.PrepareReplay
