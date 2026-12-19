import Iroha.Isi.SorafsMarket.Common

/-!
# SoraFS reputation journal: records, policy lineage and journal validation

Digests, payload semantics and transaction provenance are opaque. Policy revisions and activation
intervals, source age, journal order, replay indexes and delivery dispositions are exact.
-/

namespace Iroha.Isi.SorafsMarket.Reputation

/-- `REPUTATION_JOURNAL_MAX_AUTHORITY_POLICY_REVISIONS_V1`. -/
@[irreducible] def maxRevisions : Nat := 1024

inductive Kind where | por | dispute | token deriving DecidableEq, Repr

structure Policy where
  revision : Nat
  predecessor : Option Nat
  por : AccountId
  dispute : AccountId
  token : AccountId
  maxAge : Nat
  /-- Stream-token delivery terms and recorder key encoding. -/
  terms : Nat
  deriving DecidableEq, Repr

def Policy.valid (termsOk : Policy → Bool) (p : Policy) : Bool :=
  termsOk p && p.revision != 0 && decide (1 ≤ p.maxAge ∧ p.maxAge ≤ 2592000000) &&
  (if p.revision == 1 then p.predecessor.isNone else p.predecessor.any (· != 0))

def Policy.recorder (p : Policy) : Kind → AccountId
  | .por => p.por | .dispute => p.dispute | .token => p.token

structure PolicyRec where
  policy : Policy
  digest : Nat
  by_ : AccountId
  at_ : Nat
  origin : Nat
  deriving DecidableEq, Repr

/-- `ReputationJournalEntryV1`. -/
structure Entry where
  id : Nat
  source : Nat
  revision : Nat
  predecessor : Option Nat
  provider : Nat
  policy : Nat
  by_ : AccountId
  time : Nat
  kind : Kind
  payload : Nat
  deriving DecidableEq, Repr

structure Event where
  seq : Nat
  height : Nat
  index : Nat
  at_ : Nat
  entry : Entry
  deriving DecidableEq, Repr

structure SourceHead where
  kind : Kind
  revision : Nat
  event : Nat
  seq : Nat
  deriving DecidableEq, Repr

structure Head where
  seq : Nat
  height : Nat
  index : Nat
  deriving DecidableEq, Repr

/-- Stream-token delivery disposition. -/
inductive Disposition where
  | pending | delivered (seq : Nat) | expired | cancelled | excluded
  deriving DecidableEq, Repr

/-- Native delivery source of one gateway admission. -/
structure Delivery where
  /-- The exact entry the retained payload appends; `none` when the admission does not count. -/
  entry : Option Entry
  /-- Digest of the retained transaction payload. -/
  payload : Nat
  sourceHeight : Nat
  sourceMs : Nat
  endHeight : Nat
  endMs : Nat
  state : Disposition
  deriving DecidableEq, Repr

structure Opaque where
  termsOk : Policy → Bool
  digest : Policy → Nat
  /-- `ReputationJournalEntryV1::validate` content: identifiers derived from the payload, payload
  semantics and encoded size. -/
  entryOk : Entry → Bool

structure State where
  op : Opaque
  active : Option PolicyRec
  history : Table Nat PolicyRec
  events : Table Nat Event
  ids : Table Nat Nat
  sources : Table Nat SourceHead
  head : Option Head
  owners : Table Nat AccountId
  /-- `capacity_declarations` keys. -/
  declared : List Nat
  watermark : Option Nat
  deliveries : Table (Nat × Nat) Delivery

def Entry.valid (o : Opaque) (e : Entry) : Bool :=
  o.entryOk e && e.id != 0 && e.source != 0 && e.id != e.source && e.provider != 0 &&
  e.policy != 0 && e.time != 0 && decide (e.time < u64Max) &&
  (match e.kind with
   | .dispute => (e.revision == 1 && e.predecessor.isNone) ||
      (e.revision == 2 && e.predecessor.isSome)
   | _ => e.revision == 1 && e.predecessor.isNone)

/-- `ReputationJournalAuthorityPolicyRecordV1::validate`. -/
def PolicyRec.valid (o : Opaque) (r : PolicyRec) : Bool :=
  r.policy.valid o.termsOk && r.digest == o.digest r.policy && r.at_ != 0 &&
  decide (r.policy.revision ≤ maxRevisions)

/-- `read_policy_history`. -/
def State.policyAt (s : State) (d : Nat) : Option PolicyRec := do
  let r ← s.history.get d
  chk (r.valid s.op && r.digest == d)
  some r

/-- `validate_policy_predecessor`. -/
def State.linked (s : State) (r : PolicyRec) : Bool :=
  match r.policy.predecessor with
  | none => r.policy.revision == 1
  | some d => (s.policyAt d).any (fun p => p.policy.revision + 1 == r.policy.revision &&
      decide (p.at_ ≤ r.at_))

/-- `read_active_policy` succeeds. -/
def State.activeOk (s : State) : Bool :=
  match s.active with
  | none => s.history.isEmpty
  | some r => r.valid s.op && s.policyAt r.digest == some r && s.linked r

/-- `read_policy_at_source_time`: walk back from the active policy; `fuel` is the history bound. -/
def State.walk (s : State) (want : PolicyRec) (time : Nat) : Nat → PolicyRec → Option Nat →
    Option PolicyRec
  | 0, _, _ => none
  | n + 1, c, next => do
    chk (s.linked c)
    if c.policy.revision = want.policy.revision then do
      chk (c == want)
      chk (c.at_ ≤ time && next.all (fun t => decide (time < t)))
      some c
    else do
      let d ← c.policy.predecessor
      let p ← s.policyAt d
      s.walk want time n p (some c.at_)

def State.policyFor (s : State) (d time : Nat) : Option PolicyRec := do
  let a ← s.active
  let want ← s.policyAt d
  chk (want.policy.revision ≤ a.policy.revision)
  s.walk want time maxRevisions a none

/-- `validate_at_commit`. -/
def Entry.fits (e : Entry) (o : Opaque) (p : PolicyRec) (now : Nat) : Bool :=
  e.valid o && e.policy == p.digest && e.by_ == p.policy.recorder e.kind && now != 0 &&
  decide (now < u64Max) && decide (e.time ≤ now) && decide (now - e.time ≤ p.policy.maxAge)

/-- `validate_event_successor`. -/
def Event.follows (p : Option Event) (e : Event) : Bool :=
  match p with
  | none => e.seq == 1 && e.index == 0
  | some p => p.seq + 1 == e.seq && decide (p.at_ ≤ e.at_) &&
    (decide (p.height < e.height) && e.index == 0 || p.height == e.height && p.index + 1 == e.index)

/-- `validate_event_indexes`: policy, replay index and source head of one stored event. -/
def State.indexed (s : State) (e : Event) : Bool :=
  (s.policyFor e.entry.policy e.entry.time).any (fun p => e.entry.fits s.op p e.at_) &&
  s.ids.get e.entry.id == some e.seq &&
  (s.sources.get e.entry.source).any (fun h => h.kind == e.entry.kind && decide (e.seq ≤ h.seq) &&
    decide (e.entry.revision ≤ h.revision) &&
    (if h.seq == e.seq then h.revision == e.entry.revision && h.event == e.entry.id
     else (s.events.get h.seq).any (fun t => t.entry.source == e.entry.source &&
       t.entry.provider == e.entry.provider && t.entry.revision == h.revision &&
       t.entry.id == h.event)))

/-- `validate_journal_head`. -/
def State.journalOk (s : State) : Bool :=
  s.activeOk &&
  (match s.head with
   | none => s.events.isEmpty
   | some h => (s.events.get 1).isSome && s.events.all (fun e => decide (1 ≤ e.1 ∧ e.1 ≤ h.seq)) &&
     (s.events.get h.seq).any (fun t => t.seq == h.seq && t.height == h.height && t.index == h.index &&
       s.indexed t &&
       (if t.seq == 1 then Event.follows none t
        else (s.events.get (t.seq - 1)).any (fun p => s.indexed p && Event.follows (some p) t))))

/-- `validate_entry_commit_context`. -/
def State.context (s : State) (e : Entry) (now : Nat) : Bool :=
  s.activeOk && s.active.any (fun a => decide (a.at_ ≤ now)) &&
  (s.policyFor e.policy e.time).any (fun p => e.fits s.op p now)

/-- `validate_new_source_revision` for a revision-one source. -/
def State.freshSource (s : State) (e : Entry) : Bool :=
  (s.ids.get e.id).isNone &&
  (match e.revision with
   | 1 => (s.sources.get e.source).isNone
   | 2 => (s.sources.get e.source).any (fun h => h.kind == e.kind && h.revision == 1 &&
      e.predecessor == some h.event && (s.events.get h.seq).any (fun p => p.entry.id == h.event &&
        p.entry.source == e.source && p.entry.provider == e.provider))
   | _ => false)

/-- `validate_provider_binding`. -/
def State.bound (s : State) (l : Ledger) (p : Nat) : Bool :=
  s.declared.contains p && (s.owners.get p).any (fun o => l.account o)

def State.slot (b : Block) (s : State) : Option (Nat × Nat) :=
  match s.head with
  | none => some (1, 0)
  | some h => do
    let q ← addMax u64Max h.seq 1
    if h.height < b.height then some (q, 0)
    else if h.height == b.height then (addMax u32Max h.index 1).map (fun i => (q, i))
    else none

/-- Finite non-zero block time. -/
def timeOk (b : Block) : Bool := b.nowMs != 0 && b.nowMs != u64Max

/-- The terminal event, when the journal has one. -/
def State.terminal (s : State) : Option Event := s.head.bind (fun h => s.events.get h.seq)

/-- `prepare_validated_entry` and its publication. -/
def State.append (b : Block) (s : State) (e : Entry) : Option (State × Nat) := do
  chk (timeOk b)
  chk (s.context e b.nowMs)
  chk (s.freshSource e)
  chk s.journalOk
  let t ← addMax u64Max b.parents 1
  chk (t == b.height)
  let n ← s.slot b
  let r : Event := ⟨n.1, t, n.2, b.nowMs, e⟩
  chk (Event.follows s.terminal r)
  chk ((s.events.get n.1).isNone && (s.ids.get e.id).isNone)
  some ({ s with
    events := s.events.put n.1 r
    ids := s.ids.put e.id n.1
    sources := s.sources.put e.source ⟨e.kind, e.revision, e.id, n.1⟩
    head := some ⟨n.1, t, n.2⟩ }, n.1)

/-- What an append did: one new event, one step of the sequence, and a consumed event identifier. -/
theorem append_spec {b s e s' q} (h : State.append b s e = some (s', q)) :
    ∃ r, s' = { s with
        events := s.events.put q r, ids := s.ids.put e.id q
        sources := s.sources.put e.source ⟨e.kind, e.revision, e.id, q⟩
        head := some ⟨q, r.height, r.index⟩ } ∧ r.entry = e ∧ s.ids.get e.id = none ∧
      s.events.get q = none ∧ s.freshSource e = true ∧ s.context e b.nowMs = true ∧
      (match s.head with | none => q = 1 | some x => q = x.seq + 1) := by
  simp only [State.append, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, addMax_some,
    Option.some.injEq, Prod.mk.injEq, Bool.and_eq_true, Option.isNone_iff_eq_none] at h
  obtain ⟨_, _, _, hc, _, hf, _, _, t, ⟨_, rfl⟩, _, _, n, hn, _, _, _, ⟨he, hi⟩, rfl, rfl⟩ := h
  refine ⟨⟨n.1, b.parents + 1, n.2, b.nowMs, e⟩, rfl, rfl, hi, he, hf, hc, ?_⟩
  cases hh : s.head with
  | none => simp only [State.slot, hh, Option.some.injEq] at hn; rw [← hn]
  | some x =>
    simp only [State.slot, hh, Option.bind_eq_bind, Option.bind_eq_some_iff, addMax_some] at hn
    obtain ⟨q, ⟨_, rfl⟩, hn⟩ := hn
    by_cases h1 : x.height < b.height
    · rw [if_pos h1] at hn; cases hn; rfl
    · by_cases h2 : x.height = b.height
      · simp only [h2, Nat.lt_irrefl, if_false, beq_self_eq_true, if_true,
          Option.map_eq_some_iff] at hn
        obtain ⟨_, _, rfl⟩ := hn
        rfl
      · simp [h1, h2] at hn

end Iroha.Isi.SorafsMarket.Reputation
