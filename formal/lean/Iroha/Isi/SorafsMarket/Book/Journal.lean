import Iroha.Isi.SorafsMarket.Book.Types

/-! # SoraFS orderbook: policy and status reads, event journal, native locks -/

namespace Iroha.Isi.SorafsMarket.Book

def State.policyReadable (s : State) : Bool :=
  match s.policy with
  | none => true
  | some p => p.policy.valid && s.op.policy p.policy == p.digest && p.at_ != 0

/-- `active_policy`. -/
def active (b : Block) (s : State) (digest : Nat) : Option PolicyRec := do
  chk (b.now != 0)
  chk s.policyReadable
  let p ← s.policy
  chk (p.at_ ≤ b.now)
  chk (digest == p.digest)
  some p

/-- `active_status`. -/
def State.live (s : State) (now : Nat) : Option Status := do
  let c ← s.status
  chk c.valid
  chk (c.updated ≤ now)
  some c

def Event.valid (e : Event) (seq : Nat) : Bool :=
  e.seq != 0 && e.seq == seq && e.height != 0 && e.atMs != 0

def State.journalOk (s : State) : Bool :=
  match s.head with
  | none => s.events.isEmpty
  | some h => h.seq != 0 && h.height != 0 &&
    (match s.events.get h.seq with
     | none => false
     | some e => e.valid h.seq && e.height == h.height && e.index == h.index) &&
    (s.events.get 1).isSome && s.events.all (fun e => decide (1 ≤ e.1 ∧ e.1 ≤ h.seq))

def State.initial (s : State) (e : Event) : Bool :=
  e.kind == .policy && e.order.isNone && e.trade.isNone && e.channel.isNone && e.receipt.isNone &&
  e.provider.isNone && s.policyReadable && s.policy.any (·.policy.revision == 1) &&
  s.status.any (fun c => c.valid && c.pristine)

def State.slot (b : Block) (s : State) (e : Event) : Option (Nat × Nat) :=
  match s.head with
  | some h => do
    let q ← addMax u64Max h.seq 1
    if h.height < b.height then some (q, 0)
    else if h.height == b.height then (addMax u32Max h.index 1).map (fun i => (q, i))
    else none
  | none => if s.initial e then some (1, 0) else none

/-- `emit_orderbook_event`. -/
def State.emit (b : Block) (s : State) (e : Event) : Option State := do
  let t ← addMax u64Max b.parents 1
  chk (t == b.height)
  chk (b.now * 1000 ≤ u64Max)
  chk s.journalOk
  let n ← s.slot b e
  chk (s.events.get n.1).isNone
  let r : Event := { e with seq := n.1, height := t, index := n.2, atMs := b.now * 1000 }
  chk (r.valid n.1)
  some { s with events := s.events.put n.1 r, head := some ⟨n.1, t, n.2⟩ }

/-- Emit a list of events in order. -/
def State.emits (b : Block) (s : State) : List Event → Option State
  | [] => some s
  | e :: t => do
    let s1 ← s.emit b e
    s1.emits b t

theorem emit_spec {b s e s'} (h : State.emit b s e = some s') :
    ∃ n h', s' = { s with events := s.events.put h'.seq n, head := some h' } ∧
      h'.height = b.height ∧ s.events.get h'.seq = none ∧
      (match s.head with | none => h'.seq = 1 | some x => h'.seq = x.seq + 1) := by
  simp only [State.emit, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, addMax_some,
    Option.some.injEq, beq_iff_eq, Option.isNone_iff_eq_none] at h
  obtain ⟨t, ⟨_, rfl⟩, _, ht, _, _, _, _, n, hn, _, hfree, _, _, rfl⟩ := h
  refine ⟨_, ⟨n.1, b.parents + 1, n.2⟩, rfl, ht, hfree, ?_⟩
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

theorem emits_spec {b} : ∀ {es : List Event} {s s' : State}, State.emits b s es = some s' →
    ∃ v h', s' = { s with events := v, head := h' }
  | [], s, s', h => by cases h; exact ⟨_, _, rfl⟩
  | e :: t, s, s', h => by
    simp only [State.emits, Option.bind_eq_bind, Option.bind_eq_some_iff] at h
    obtain ⟨s1, h1, h2⟩ := h
    obtain ⟨n, h', rfl, _⟩ := emit_spec h1
    obtain ⟨v, h'', rfl⟩ := emits_spec h2
    exact ⟨_, _, rfl⟩

/-! ## Native locks -/

/-- `validate_native_orderbook_lock_record`: the custody balance must equal the recorded remainder. -/
def State.native (s : State) (l : Ledger) (id : Nat) (order : Bool) : Option Lock := do
  chk (if order then s.orderMarks.contains id && !s.channelMarks.contains id
    else s.channelMarks.contains id && !s.orderMarks.contains id)
  let r ← s.locks.get id
  chk (r.id == id && r.custody == s.op.custody id r.asset && r.custody != r.seller &&
    decide (r.remaining ≤ r.amount) && r.amount != 0)
  chk (l.amount r.key == r.remaining)
  some r

/-- `validate_orderbook_order_lock_binding`. -/
def State.bound (s : State) (l : Ledger) (b : Binding) (owner : AccountId) (expMs : Nat)
    (drawn : Bool) : Option Lock := do
  let r ← s.native l b.escrow true
  chk ((r.status == .locked && (drawn || r.remaining != 0 && r.closed.isNone)) ||
    (drawn && r.status == .drawn && r.remaining == 0 && r.closed.isSome))
  chk (r.seller == owner && r.buyer == some owner && r.release == some owner &&
    r.asset == b.asset && r.amount == b.locked && r.expires == some expMs)
  some r

def State.setLock (s : State) (r : Lock) : State := { s with locks := s.locks.put r.id r }
def State.unmarkOrder (s : State) (id : Nat) : State :=
  { s with orderMarks := s.orderMarks.filter (· != id) }
def State.unmarkChannel (s : State) (id : Nat) : State :=
  { s with channelMarks := s.channelMarks.filter (· != id) }

inductive Close where | cancelled | expired | filled deriving DecidableEq, Repr

def Close.status : Close → LStatus
  | .cancelled => .cancelled | .expired => .expired | .filled => .drawn

/-- The lock may be refunded now. -/
def Lock.refundable (b : Block) (r : Lock) (c : Close) : Bool :=
  r.status == .locked && r.remaining != 0 && r.closed.isNone &&
  (c != .expired || r.expires.any (fun e => decide (e ≤ b.nowMs)))

def Lock.close (b : Block) (r : Lock) (c : Close) : Lock :=
  { r with remaining := 0, closed := some b.nowMs, status := c.status }

/-- Remove the marker of one lock. -/
def State.unmark (s : State) (id : Nat) (order : Bool) : State :=
  if order then s.unmarkOrder id else s.unmarkChannel id

/-- The refund leg of `close_native_orderbook_asset_lock`. -/
def refund (K : Kernel) (b : Block) (r : Lock) (c : Close) : Prog State Unit := do
  require (r.refundable b c) .policy
  pay K (.escrow r.id) r.key (holding r.asset r.seller) r.remaining
  modifyFam (fun s => s.setLock (r.close b c))

def Lock.done (r : Lock) (c : Close) : Bool :=
  c == .filled && r.status == .drawn && r.remaining == 0 && r.closed.isSome

/-- `close_native_orderbook_asset_lock`: refund the remainder once, then drop the marker. -/
def closeLock (K : Kernel) (b : Block) (id : Nat) (order : Bool) (c : Close) : Prog State Unit := do
  let w ← view
  let r ← expect (w.fam.native w.ledger id order) .policy
  if r.done c then pure () else refund K b r c
  modifyFam (fun s => s.unmark id order)

theorem closeLock_within {K b id order c} : (closeLock K b id order c).Within Effects.transfers := by
  unfold closeLock refund; effects [pay_within rfl]

/-- What closing one lock did. -/
def Closed (K : Kernel) (b : Block) (id : Nat) (order : Bool) (c : Close) (w w' : World State) :
    Prop :=
  ∃ r, w.fam.native w.ledger id order = some r ∧
    if r.done c then w' = { w with fam := w.fam.unmark id order }
    else r.refundable b c = true ∧
      ∃ l, Paid K (.escrow r.id) r.key (holding r.asset r.seller) r.remaining w.ledger l ∧
        w' = ⟨l, w.authz, (w.fam.setLock (r.close b c)).unmark id order⟩

theorem closeLock_ok {K b id order c} {w w' : World State} {u : Unit} :
    (closeLock K b id order c).run w = .ok (u, w') ↔ Closed K b id order c w w' := by
  unfold Closed
  simp only [closeLock, bind_ok_iff, view_ok_iff, expect_ok_iff]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, r, _, ⟨hr, rfl⟩, h⟩
    refine ⟨r, hr, ?_⟩
    by_cases hd : r.done c = true
    · rw [if_pos hd] at h ⊢
      simp only [bind_ok_iff, pure_ok_iff, modifyFam_ok_iff] at h
      obtain ⟨_, _, ⟨_, rfl⟩, rfl⟩ := h
      rfl
    · rw [if_neg hd] at h ⊢
      simp only [bind_ok_iff, refund, require_ok_iff, pay_ok, modifyFam_ok_iff] at h
      obtain ⟨_, _, ⟨_, _, ⟨h1, rfl⟩, _, _, ⟨l, h2, rfl⟩, rfl⟩, rfl⟩ := h
      exact ⟨h1, l, h2, rfl⟩
  · rintro ⟨r, hr, h⟩
    refine ⟨w, w, ⟨rfl, rfl⟩, r, w, ⟨hr, rfl⟩, ?_⟩
    by_cases hd : r.done c = true
    · rw [if_pos hd] at h ⊢
      simp only [bind_ok_iff, pure_ok_iff, modifyFam_ok_iff]
      exact ⟨(), w, ⟨trivial, rfl⟩, h⟩
    · rw [if_neg hd] at h ⊢
      obtain ⟨h1, l, h2, rfl⟩ := h
      simp only [bind_ok_iff, refund, require_ok_iff, pay_ok, modifyFam_ok_iff]
      exact ⟨(), _, ⟨(), w, ⟨h1, rfl⟩, (), _, ⟨l, h2, rfl⟩, rfl⟩, rfl⟩

end Iroha.Isi.SorafsMarket.Book
