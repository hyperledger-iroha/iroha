import Iroha.Isi.SorafsMarket.Moderation.Valid

/-! # SoraFS moderation: counters, the event journal and the anchor schedule -/

namespace Iroha.Isi.SorafsMarket.Moderation

/-- `status_for_mutation`, a counter update and the new timestamp. -/
def State.tick (s : State) (now : Nat) (f : Counters → Option Counters) : Option State := do
  let c ← s.counters
  chk c.valid
  chk (c.updated ≤ now)
  let c' ← f c
  some { s with counters := some { c' with updated := now } }

/-- `checked_inc`. -/
def inc (n : Nat) : Option Nat := addMax u64Max n 1

/-- `read_policy`. -/
def State.policyReadable (s : State) : Bool :=
  match s.policy with
  | none => true
  | some p => p.policy.valid && s.op.policy p.policy == p.digest && p.digest != 0 && p.at_ != 0

def Event.valid (idOk : Nat → Bool) (e : Event) (seq : Nat) : Bool :=
  e.seq != 0 && e.seq == seq && e.height != 0 && e.at_ != 0 &&
  (match e.kind, e.key with
   | .policy, none => true
   | .policy, some _ => false
   | _, some k => idOk k.1 && idOk k.2
   | _, none => false)

/-- `read_event_journal_head` and `ensure_no_event_after_head`. -/
def State.journalOk (s : State) : Bool :=
  match s.head with
  | none => s.events.isEmpty
  | some h => h.seq != 0 && h.height != 0 &&
    (match s.events.get h.seq with
     | none => false
     | some e => e.valid s.op.idOk h.seq && e.height == h.height && e.index == h.index) &&
    (s.events.get 1).isSome && s.events.all (fun e => decide (1 ≤ e.1 ∧ e.1 ≤ h.seq))

/-- The first event of the journal is the initial policy activation. -/
def State.initial (s : State) (k : EKind) (key : Option Key) : Bool :=
  k == .policy && key.isNone && s.policyReadable && s.policy.any (·.policy.revision == 1) &&
  s.counters.any (fun c => c.valid && c.empty)

def State.slot (b : Block) (s : State) (k : EKind) (key : Option Key) : Option (Nat × Nat) :=
  match s.head with
  | some h => do
    let q ← addMax u64Max h.seq 1
    if h.height < b.height then some (q, 0)
    else if h.height == b.height then (addMax u32Max h.index 1).map (fun i => (q, i))
    else none
  | none => if s.initial k key then some (1, 0) else none

/-- `emit_moderation_ledger_event`. -/
def State.emit (b : Block) (s : State) (k : EKind) (key : Option Key) (a : AccountId) :
    Option State := do
  let t ← addMax u64Max b.parents 1
  chk (t == b.height)
  chk s.journalOk
  let n ← s.slot b k key
  chk (s.events.get n.1).isNone
  let e : Event := ⟨n.1, t, n.2, k, key, a, b.nowMs⟩
  chk (e.valid s.op.idOk n.1)
  some { s with events := s.events.put n.1 e, head := some ⟨n.1, t, n.2⟩ }

/-- Counter update followed by the journal event: the tail of every moderation handler. -/
def State.finish (b : Block) (s : State) (f : Counters → Option Counters) (k : EKind) (key : Key)
    (a : AccountId) : Option State := do
  let s1 ← s.tick b.nowMs f
  s1.emit b k (some key) a

theorem emit_spec {b s k key a s'} (h : State.emit b s k key a = some s') :
    ∃ n h', s' = { s with events := s.events.put n.seq n, head := some h' } ∧
      h'.seq = n.seq ∧ h'.height = b.height ∧ s.events.get n.seq = none ∧
      (match s.head with | none => n.seq = 1 | some x => n.seq = x.seq + 1) := by
  simp only [State.emit, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, addMax_some,
    Option.some.injEq, beq_iff_eq, Option.isNone_iff_eq_none] at h
  obtain ⟨t, ⟨_, rfl⟩, _, ht, _, _, n, hn, _, hfree, _, _, rfl⟩ := h
  refine ⟨⟨n.1, _, n.2, k, key, a, b.nowMs⟩, _, rfl, rfl, ht, hfree, ?_⟩
  cases hh : s.head with
  | none =>
    simp only [State.slot, hh] at hn
    split at hn
    · cases hn; rfl
    · cases hn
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

/-- The journal sequence strictly increases by one. -/
theorem emit_seq {b s k key a s' h} (he : State.emit b s k key a = some s')
    (hh : s.head = some h) : ∃ h', s'.head = some h' ∧ h'.seq = h.seq + 1 := by
  obtain ⟨n, h', rfl, h1, _, _, h2⟩ := emit_spec he
  rw [hh] at h2
  exact ⟨h', rfl, h1.trans h2⟩

theorem finish_spec {b s f k key a s'} (h : State.finish b s f k key a = some s') :
    ∃ c c' e h', s.counters = some c ∧ f c = some c' ∧ c.updated ≤ b.nowMs ∧
      s' = { s with counters := some { c' with updated := b.nowMs }, events := e, head := h' } := by
  simp only [State.finish, State.tick, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, decide_eq_true_eq] at h
  obtain ⟨s1, ⟨c, hc, _, _, _, hu, c', hf, rfl⟩, he⟩ := h
  obtain ⟨n, h', rfl, _⟩ := emit_spec he
  exact ⟨c, c', _, _, hc, hf, hu, rfl⟩

/-! ## Sortition anchor schedule -/

/-- Canonical order of the schedule. -/
def Pending.lt (p q : Pending) : Bool :=
  decide (p.deadline < q.deadline) || p.deadline == q.deadline &&
    (decide (p.key.1 < q.key.1) || p.key.1 == q.key.1 && decide (p.key.2 < q.key.2))

def ordered : List Pending → Bool
  | p :: q :: t => p.lt q && ordered (q :: t)
  | _ => true

/-- `validate_sortition_anchor_schedule`. -/
def scheduleOk (idOk : Nat → Bool) (l : List Pending) : Bool :=
  decide (l.length ≤ 1024) &&
  l.all (fun p => p.deadline != 0 && p.digest != 0 && idOk p.key.1 && idOk p.key.2) &&
  ordered l && decide (l.map (·.key)).Nodup

def insertPending (p : Pending) : List Pending → List Pending
  | [] => [p]
  | q :: t => if p.lt q then p :: q :: t else q :: insertPending p t

/-- `insert_sortition_anchor_schedule_entry` and the validated write. -/
def State.schedule (s : State) (p : Pending) : Option (List Pending) := do
  chk (scheduleOk s.op.idOk s.anchors)
  chk (s.anchors.length < 1024)
  chk (!s.anchors.any (·.key == p.key))
  chk (scheduleOk s.op.idOk (insertPending p s.anchors))
  some (insertPending p s.anchors)

/-! ## Authority -/

def manages : Perm := unit "CanManageSorafsModeration"

/-- `require_manage_permission`: genesis bootstraps without the token. -/
def mayManage (b : Block) (z : Authz) (a : AccountId) : Bool := b.height == 1 || z.holds a manages

end Iroha.Isi.SorafsMarket.Moderation
