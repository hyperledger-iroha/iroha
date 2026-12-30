import Iroha.Isi.SorafsMarket.Reserve.Types

/-! # SoraFS reserve: reads, the event journal and the provider projection -/

namespace Iroha.Isi.SorafsMarket.Reserve

/-- `validate_event_journal_head`. -/
def State.headOk (s : State) (h : Head) : Bool :=
  match s.events.get h.seq with
  | none => false
  | some r => r.valid h.seq && r.height == h.height && r.index == h.index &&
    (if h.seq == 1 then Event.follows none r else
      match s.events.get (h.seq - 1) with
      | none => false
      | some p => p.valid (h.seq - 1) && Event.follows (some p) r)

/-- `ReserveStateV1::validate` and the journal head check of `read_reserve_state`. -/
def State.readable (s : State) : Bool :=
  match s.head with
  | none => true
  | some h => h.policy.policy.valid && s.digest h.policy.policy == h.policy.digest &&
    h.policy.at_ != 0 && h.seq != 0 && h.height != 0 && s.headOk h

/-- `active_policy`: the policy record the instruction is bound to. -/
def active (b : Block) (s : State) (digest : Nat) : Option PolicyRec := do
  chk (b.now != 0)
  chk s.readable
  let h ← s.head
  chk (h.policy.digest == digest)
  chk (h.policy.at_ ≤ b.now)
  some h.policy

/-- `ensure_no_event_after_head`. -/
def State.eventsClosed (s : State) : Bool :=
  match s.head with
  | none => s.events.isEmpty
  | some h => (s.events.get 1).isSome && s.events.all (fun e => decide (1 ≤ e.1 ∧ e.1 ≤ h.seq))

/-- `ensure_reserve_namespace_empty`, for the tables under the reserve prefix. -/
def State.empty (s : State) : Bool :=
  s.events.isEmpty && s.providers.isEmpty && s.movements.isEmpty && s.appeals.isEmpty

/-- Sequence number and block index of the next event. -/
def State.slot (b : Block) (s : State) (e : Event) (next : Option PolicyRec) : Option (Nat × Nat) :=
  match s.head with
  | some h => do
    let q ← addMax u64Max h.seq 1
    if h.height < b.height then some (q, 0)
    else if h.height == b.height then (addMax u32Max h.index 1).map (fun i => (q, i))
    else none
  | none => do
    chk s.empty
    let p ← next
    chk (e.kind == .policy && e.provider.isNone && e.op.isNone && e.revision == 0 &&
      e.stage.isNone && p.policy.revision == 1 && p.digest == e.digest)
    some (1, 0)

/-- The policy stored next to the new head. -/
def State.nextPolicy (s : State) (e : Event) (next : Option PolicyRec) : Option PolicyRec :=
  match s.head, next with
  | none, some p => some p
  | some _, some p => if e.kind == .policy then some p else none
  | some h, none => if e.kind != .policy then some h.policy else none
  | none, none => none

/-- The predecessor event, validated when it is stored. -/
def State.previous (s : State) (seq : Nat) : Option (Option Event) :=
  if seq == 1 then some none else
    match s.events.get (seq - 1) with
    | none => some none
    | some p => if p.valid (seq - 1) then some (some p) else none

/-- `append_reserve_event_journal`. -/
def State.append (b : Block) (s : State) (e : Event) (next : Option PolicyRec) : Option State := do
  let target ← addMax u64Max b.parents 1
  chk (target == b.height)
  chk s.readable
  chk s.eventsClosed
  let n ← s.slot b e next
  chk (s.events.get n.1).isNone
  let r : Event := { e with seq := n.1, height := target, index := n.2 }
  chk (r.valid n.1)
  let prev ← s.previous n.1
  chk (Event.follows prev r)
  let p ← s.nextPolicy e next
  some { s with events := s.events.put n.1 r, head := some ⟨p, n.1, target, n.2⟩ }

/-- `emit_reserve_event` on the state after the handler's own writes. -/
def State.emit (b : Block) (s : State) (kind : Kind) (pid : Nat) (op : Option Nat) (digest rev : Nat)
    (who : AccountId) : Option State := do
  let a ← s.providers.get pid
  chk (a.valid pid)
  chk (a.digest == digest && a.revision == rev && a.updatedAt == b.now)
  chk (b.now * 1000 ≤ u64Max)
  s.append b ⟨0, 0, 0, kind, some pid, op, digest, rev, some a.stage, who, b.now * 1000⟩ none

/-- What an appended event may have changed. -/
structure Appended (b : Block) (s s' : State) (next : Option PolicyRec) : Prop where
  rows : s'.providers = s.providers ∧ s'.movements = s.movements ∧ s'.appeals = s.appeals ∧
    s'.owners = s.owners ∧ s'.credit = s.credit ∧ s'.stake = s.stake ∧ s'.digest = s.digest
  head : ∃ h' r, s'.head = some h' ∧ s'.events = s.events.put h'.seq r ∧
    s.events.get h'.seq = none ∧ h'.height = b.height ∧
    (match s.head with
      | none => h'.seq = 1 ∧ next = some h'.policy
      | some h => h'.seq = h.seq + 1 ∧ h.height ≤ b.height ∧
        (h'.policy = h.policy ∨ next = some h'.policy))

theorem append_spec {b : Block} {s s' : State} {e : Event} {next : Option PolicyRec}
    (h : s.append b e next = some s') : Appended b s s' next := by
  simp only [State.append, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, addMax_some,
    Option.some.injEq, beq_iff_eq, Option.isNone_iff_eq_none] at h
  obtain ⟨t, ⟨_, rfl⟩, _, ht, _, _, _, _, n, hn, _, hfree, _, _, prev, _, _, _, p, hp, rfl⟩ := h
  refine ⟨⟨rfl, rfl, rfl, rfl, rfl, rfl, rfl⟩, _, _, rfl, rfl, hfree, ht, ?_⟩
  cases hh : s.head with
  | none =>
    simp only [State.slot, hh, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
      Option.some.injEq] at hn
    obtain ⟨_, _, q, hq, _, _, rfl⟩ := hn
    simp only [State.nextPolicy, hh, hq, Option.some.injEq] at hp
    exact ⟨rfl, by rw [hq, hp]⟩
  | some h =>
    simp only [State.slot, hh, Option.bind_eq_bind, Option.bind_eq_some_iff, addMax_some] at hn
    obtain ⟨q, ⟨_, rfl⟩, hn⟩ := hn
    have hseq : n.1 = h.seq + 1 ∧ h.height ≤ b.height := by
      by_cases h1 : h.height < b.height
      · rw [if_pos h1] at hn; cases hn; exact ⟨rfl, Nat.le_of_lt h1⟩
      · by_cases h2 : h.height = b.height
        · simp only [h2, Nat.lt_irrefl, if_false, beq_self_eq_true, if_true,
            Option.map_eq_some_iff] at hn
          obtain ⟨_, _, rfl⟩ := hn
          exact ⟨rfl, Nat.le_of_eq h2⟩
        · simp [h1, h2] at hn
    refine ⟨hseq.1, hseq.2, ?_⟩
    simp only [State.nextPolicy, hh] at hp
    cases next with
    | none => split at hp <;> simp_all
    | some p' => split at hp <;> simp_all

theorem emit_spec {b : Block} {s s' : State} {k : Kind} {pid : Nat} {op : Option Nat} {d r : Nat}
    {who : AccountId} (h : s.emit b k pid op d r who = some s') :
    Appended b s s' none ∧ ∃ a, s.providers.get pid = some a ∧ a.valid pid = true ∧
      a.digest = d ∧ a.revision = r ∧ a.updatedAt = b.now := by
  simp only [State.emit, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Bool.and_eq_true, beq_iff_eq] at h
  obtain ⟨a, ha, _, hv, _, ⟨⟨h1, h2⟩, h3⟩, _, _, happ⟩ := h
  exact ⟨append_spec happ, a, ha, hv, h1, h2, h3⟩

end Iroha.Isi.SorafsMarket.Reserve
