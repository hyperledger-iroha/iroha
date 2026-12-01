import Iroha.Isi.SorafsMarket.Reputation.Types

/-! # SoraFS reputation journal: policy activation and appends -/

namespace Iroha.Isi.SorafsMarket.Reputation

def manages : Perm := unit "CanManageSorafsReputationJournalPolicy"
def records : Perm := unit "CanRecordSorafsReputationJournal"

/-- `require_permission`: a registered account that holds the token. -/
def allowed (w : World State) (a : AccountId) (p : Perm) : Bool :=
  w.ledger.account a && w.authz.holds a p

/-! ## Policy -/

structure SetPolicy where
  policy : Policy
  /-- Exact direct signed source custody of this instruction for this authority and block time. -/
  origin : Option Nat

/-- The candidate exactly extends the active policy. -/
def State.extends (s : State) (p : Policy) : Bool :=
  match s.active with
  | none => p.revision == 1 && p.predecessor.isNone
  | some c => decide (c.policy.revision + 1 ≤ u64Max) && p.revision == c.policy.revision + 1 &&
    p.predecessor == some c.digest

/-- Activation must follow every retained event and delivery source time. -/
def State.afterAll (s : State) (now : Nat) : Bool :=
  s.terminal.all (fun t => decide (t.at_ < now)) && s.watermark.all (fun t => decide (t < now))

def SetPolicy.row (x : SetPolicy) (b : Block) (a : AccountId) (s : State) (o : Nat) : PolicyRec :=
  ⟨x.policy, s.op.digest x.policy, a, b.nowMs, o⟩

/-- A first activation, or the exact replay of a recorded one. -/
def SetPolicy.next (x : SetPolicy) (b : Block) (a : AccountId) (l : Ledger) (s : State) (o : Nat) :
    Option State :=
  match s.history.get (s.op.digest x.policy) with
  | some _ => do
    let r ← s.policyAt (s.op.digest x.policy)
    chk (s.linked r && r.policy == x.policy && r.by_ == a)
    some s
  | none => do
    chk (l.account x.policy.por && l.account x.policy.dispute && l.account x.policy.token)
    chk (s.extends x.policy && s.linked (x.row b a s o) && s.afterAll b.nowMs)
    some { s with active := some (x.row b a s o),
                  history := s.history.put (s.op.digest x.policy) (x.row b a s o) }

def SetPolicy.exec (b : Block) (a : AccountId) (x : SetPolicy) : Prog State Unit := do
  let o ← expect x.origin .policy
  require (timeOk b) .policy
  let w ← view
  require (allowed w a manages) .unauthorized
  require w.fam.journalOk .malformed
  require (x.policy.valid w.fam.op.termsOk && decide (x.policy.revision ≤ maxRevisions)) .malformed
  let s ← expect (x.next b a w.ledger w.fam o) .policy
  setFam s

theorem SetPolicy.ok_iff (b a x w w') : (SetPolicy.exec b a x).run w = .ok ((), w') ↔
    ∃ o, x.origin = some o ∧ timeOk b = true ∧ allowed w a manages = true ∧
    w.fam.journalOk = true ∧ x.policy.valid w.fam.op.termsOk = true ∧
    x.policy.revision ≤ maxRevisions ∧
    ∃ s, x.next b a w.ledger w.fam o = some s ∧ w' = { w with fam := s } := by
  isi_ok [SetPolicy.exec]

theorem SetPolicy.within (b a x) : (SetPolicy.exec b a x).Within Effects.tables := by
  unfold SetPolicy.exec; effects

theorem SetPolicy.authority {b a x w w'} (h : (SetPolicy.exec b a x).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a manages = true ∧ x.origin.isSome = true := by
  obtain ⟨o, ho, _, ha, _⟩ := (SetPolicy.ok_iff ..).1 h
  simp only [allowed, Bool.and_eq_true] at ha
  exact ⟨ha.1, ha.2, by rw [ho]; rfl⟩

/-- Either nothing changes (exact replay) or the revision advances by one, bound to the active
digest, and strictly after every retained event. -/
theorem SetPolicy.revision {b a x w w' c} (hc : w.fam.active = some c)
    (h : (SetPolicy.exec b a x).run w = .ok ((), w')) :
    w' = w ∨ (x.policy.revision = c.policy.revision + 1 ∧
      x.policy.predecessor = some c.digest ∧ w'.fam.events = w.fam.events) := by
  obtain ⟨o, _, _, _, _, _, _, s, hs, rfl⟩ := (SetPolicy.ok_iff ..).1 h
  cases hg : w.fam.history.get (w.fam.op.digest x.policy) with
  | some r =>
    simp only [SetPolicy.next, hg, Option.bind_eq_bind, Option.bind_eq_some_iff,
      Option.some.injEq] at hs
    obtain ⟨_, _, _, _, rfl⟩ := hs
    exact Or.inl rfl
  | none =>
    simp only [SetPolicy.next, hg, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Option.some.injEq,
      Bool.and_eq_true] at hs
    obtain ⟨_, _, _, ⟨⟨he, _⟩, _⟩, rfl⟩ := hs
    simp only [State.extends, hc, Bool.and_eq_true, beq_iff_eq] at he
    exact Or.inr ⟨he.1.2, he.2, rfl⟩

/-! ## Appends -/

/-- `exact_entry_replay`: `some true` for an identical stored entry, `some false` for a free source,
`none` for a conflict. -/
def State.replay (s : State) (e : Entry) : Option Bool :=
  match s.ids.get e.id with
  | some q => do
    let r ← s.events.get q
    chk (s.head.any (fun h => decide (q ≤ h.seq)))
    chk (r.entry == e && s.indexed r)
    some true
  | none => if (s.sources.get e.source).isNone then some false else none

/-- A new entry: kind, policy at source time, recorder and provider binding. -/
def State.admits (b : Block) (s : State) (l : Ledger) (a : AccountId) (e : Entry) : Bool :=
  timeOk b && s.context e b.nowMs && e.by_ == a && s.bound l e.provider

/-- The journal after a PoR append. -/
def Por.next (b : Block) (a : AccountId) (l : Ledger) (s : State) (e : Entry) : Option State := do
  let r ← s.replay e
  if r then do
    chk (e.by_ == a)
    some s
  else do
    chk (s.admits b l a e)
    let x ← s.append b e
    some x.1

def Por.exec (b : Block) (a : AccountId) (e : Entry) : Prog State Unit := do
  let w ← view
  require (allowed w a records) .unauthorized
  require (e.valid w.fam.op) .malformed
  require (e.kind == .por) .malformed
  require w.fam.journalOk .malformed
  let s ← expect (Por.next b a w.ledger w.fam e) .policy
  setFam s

theorem Por.ok_iff (b a e w w') : (Por.exec b a e).run w = .ok ((), w') ↔
    allowed w a records = true ∧ e.valid w.fam.op = true ∧ e.kind = .por ∧
    w.fam.journalOk = true ∧
    ∃ s, Por.next b a w.ledger w.fam e = some s ∧ w' = { w with fam := s } := by
  isi_ok [Por.exec]

theorem Por.within (b a e) : (Por.exec b a e).Within Effects.tables := by
  unfold Por.exec; effects

/-- The recorder holds the permission and signs the entry it records. -/
theorem Por.authority {b a e w w'} (h : (Por.exec b a e).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a records = true ∧ e.by_ = a := by
  obtain ⟨ha, _, _, _, s, hs, _⟩ := (Por.ok_iff ..).1 h
  simp only [allowed, Bool.and_eq_true] at ha
  refine ⟨ha.1, ha.2, ?_⟩
  simp only [Por.next, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
  obtain ⟨r, _, hs⟩ := hs
  cases r
  · simp only [Bool.false_eq_true, if_false, Option.bind_eq_some_iff, chk_some, State.admits,
      Bool.and_eq_true, beq_iff_eq] at hs
    obtain ⟨_, ⟨⟨_, h1⟩, _⟩, _⟩ := hs
    exact h1
  · simp only [if_true, Option.bind_eq_some_iff, chk_some, beq_iff_eq] at hs
    obtain ⟨_, h1, _⟩ := hs
    exact h1

/-- Stream-token append bound to its retained native source. -/
structure TokenArgs where
  entry : Entry
  /-- Gateway and sequence of the outcome. -/
  key : Nat × Nat
  /-- Digest of the sole exact external payload of this transaction, when it is bound to the call. -/
  payload : Option Nat

/-- The retained delivery row of the admission. -/
def TokenArgs.row (x : TokenArgs) (s : State) : Option Delivery := s.deliveries.get x.key

def Delivery.expired (d : Delivery) (b : Block) : Bool :=
  decide (d.endMs < b.nowMs) || decide (d.endHeight < b.height)

def TokenArgs.next (x : TokenArgs) (b : Block) (a : AccountId) (l : Ledger) (s : State)
    (d : Delivery) : Option State :=
  match d.state with
  | .delivered _ => some s
  | .pending => do
    chk (decide (d.sourceHeight ≤ b.height) && decide (d.sourceMs ≤ b.nowMs) && !d.expired b)
    chk (s.admits b l a x.entry)
    let r ← s.append b x.entry
    some { r.1 with deliveries := r.1.deliveries.put x.key { d with state := .delivered r.2 } }
  | _ => none

def Token.exec (b : Block) (a : AccountId) (x : TokenArgs) : Prog State Unit := do
  let p ← expect x.payload .policy
  let w ← view
  require (allowed w a records) .unauthorized
  require (x.entry.kind == .token) .malformed
  let d ← expect (x.row w.fam) .notFound
  require (d.entry == some x.entry && d.payload == p && x.entry.by_ == a) .policy
  require w.fam.journalOk .malformed
  let s ← expect (x.next b a w.ledger w.fam d) .policy
  setFam s

theorem Token.ok_iff (b a x w w') : (Token.exec b a x).run w = .ok ((), w') ↔
    ∃ p, x.payload = some p ∧ allowed w a records = true ∧ x.entry.kind = .token ∧
    ∃ d, x.row w.fam = some d ∧ d.entry = some x.entry ∧ d.payload = p ∧ x.entry.by_ = a ∧
    w.fam.journalOk = true ∧
    ∃ s, x.next b a w.ledger w.fam d = some s ∧ w' = { w with fam := s } := by
  isi_ok [Token.exec]

theorem Token.within (b a x) : (Token.exec b a x).Within Effects.tables := by
  unfold Token.exec; effects

theorem Token.authority {b a x w w'} (h : (Token.exec b a x).run w = .ok ((), w')) :
    w.ledger.account a = true ∧ w.authz.holds a records = true ∧ x.entry.by_ = a := by
  obtain ⟨p, _, ha, _, d, _, _, _, hb, _⟩ := (Token.ok_iff ..).1 h
  simp only [allowed, Bool.and_eq_true] at ha
  exact ⟨ha.1, ha.2, hb⟩

/-- A delivery is appended at most once, never after it expired or was cancelled. -/
theorem Token.once {b a x w w' d} (h : (Token.exec b a x).run w = .ok ((), w'))
    (hd : x.row w.fam = some d) :
    (∃ q, d.state = .delivered q ∧ w' = w) ∨
    (d.state = .pending ∧ d.expired b = false ∧ ∃ q d', x.row w'.fam = some d' ∧
      d'.state = .delivered q ∧ w'.fam.ids.get x.entry.id = some q ∧
      w.fam.ids.get x.entry.id = none) := by
  obtain ⟨p, _, _, _, d', hd', _, _, _, _, s, hs, rfl⟩ := (Token.ok_iff ..).1 h
  rw [hd] at hd'; cases hd'
  unfold TokenArgs.next at hs
  split at hs
  · rename_i q hq; cases hs; exact Or.inl ⟨q, hq, rfl⟩
  · rename_i hp
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Option.some.injEq,
      Bool.and_eq_true, Bool.not_eq_true'] at hs
    obtain ⟨_, ⟨_, hx⟩, _, _, ⟨s1, q⟩, ha, rfl⟩ := hs
    obtain ⟨r, rfl, _, hi, _⟩ := append_spec ha
    exact Or.inr ⟨hp, hx, q, { d with state := .delivered q }, by simp [TokenArgs.row], rfl,
      by simp, hi⟩
  · cases hs

/-! ## Every reachable journal grows by one at a time -/

/-- The journal only ever extends: the head sequence does not go back and no event identifier is
released. -/
def Grows (s s' : State) : Prop :=
  (∀ h, s.head = some h → ∃ h', s'.head = some h' ∧ h.seq ≤ h'.seq) ∧
  (∀ i q, s.ids.get i = some q → s'.ids.get i = some q) ∧
  (∀ q e, s.events.get q = some e → s'.events.get q = some e)

theorem Grows.refl (s) : Grows s s :=
  ⟨fun h hh => ⟨h, hh, Nat.le_refl _⟩, fun _ _ h => h, fun _ _ h => h⟩

theorem Grows.trans {a b c} (h1 : Grows a b) (h2 : Grows b c) : Grows a c := by
  refine ⟨fun h hh => ?_, fun i q hi => h2.2.1 i q (h1.2.1 i q hi),
    fun q e he => h2.2.2 q e (h1.2.2 q e he)⟩
  obtain ⟨h', hh', hl⟩ := h1.1 h hh
  obtain ⟨h'', hh'', hl'⟩ := h2.1 h' hh'
  exact ⟨h'', hh'', Nat.le_trans hl hl'⟩

theorem append_grows {b s e s' q} (h : State.append b s e = some (s', q)) : Grows s s' := by
  obtain ⟨r, rfl, _, hi, he, _, _, hq⟩ := append_spec h
  refine ⟨fun x hx => ⟨_, rfl, ?_⟩, fun i p hp => ?_, fun p y hp => ?_⟩
  · rw [hx] at hq; simp only at hq ⊢; omega
  · simp only [Table.get_put]
    by_cases hid : e.id = i
    · subst hid; rw [hi] at hp; cases hp
    · rw [if_neg hid]; exact hp
  · simp only [Table.get_put]
    by_cases hid : q = p
    · subst hid; rw [he] at hp; cases hp
    · rw [if_neg hid]; exact hp

inductive Step : World State → World State → Prop where
  | policy {w w'} (b a x) (h : (SetPolicy.exec b a x).run w = .ok ((), w')) : Step w w'
  | por {w w'} (b a e) (h : (Por.exec b a e).run w = .ok ((), w')) : Step w w'
  | token {w w'} (b a x) (h : (Token.exec b a x).run w = .ok ((), w')) : Step w w'

theorem Step.grows {w w' : World State} (h : Step w w') : Grows w.fam w'.fam := by
  cases h with
  | policy b a x h =>
    obtain ⟨o, _, _, _, _, _, _, s, hs, rfl⟩ := (SetPolicy.ok_iff ..).1 h
    cases hg : w.fam.history.get (w.fam.op.digest x.policy) with
    | some r =>
      simp only [SetPolicy.next, hg, Option.bind_eq_bind, Option.bind_eq_some_iff,
        Option.some.injEq] at hs
      obtain ⟨_, _, _, _, rfl⟩ := hs
      exact Grows.refl _
    | none =>
      simp only [SetPolicy.next, hg, Option.bind_eq_bind, Option.bind_eq_some_iff,
        Option.some.injEq] at hs
      obtain ⟨_, _, _, _, rfl⟩ := hs
      exact Grows.refl _
  | por b a e h =>
    obtain ⟨_, _, _, _, s, hs, rfl⟩ := (Por.ok_iff ..).1 h
    simp only [Por.next, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
    obtain ⟨r, _, hs⟩ := hs
    cases r
    · simp only [Bool.false_eq_true, if_false, Option.bind_eq_some_iff, Option.some.injEq] at hs
      obtain ⟨_, _, ⟨s1, q⟩, ha, rfl⟩ := hs
      exact append_grows ha
    · simp only [if_true, Option.bind_eq_some_iff, Option.some.injEq] at hs
      obtain ⟨_, _, rfl⟩ := hs
      exact Grows.refl _
  | token b a x h =>
    obtain ⟨p, _, _, _, d, _, _, _, _, _, s, hs, rfl⟩ := (Token.ok_iff ..).1 h
    unfold TokenArgs.next at hs
    split at hs
    · cases hs; exact Grows.refl _
    · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, Option.some.injEq] at hs
      obtain ⟨_, _, _, _, ⟨s1, q⟩, ha, rfl⟩ := hs
      have g := append_grows ha
      exact ⟨g.1, g.2.1, g.2.2⟩
    · cases hs

inductive Reach (init : World State) : World State → Prop where
  | init : Reach init init
  | step {w w'} : Reach init w → Step w w' → Reach init w'

/-- Append-only over all reachable states: committed events, their identifiers and the sequence. -/
theorem reachable_grows {init w : World State} (h : Reach init w) : Grows init.fam w.fam := by
  induction h with
  | init => exact Grows.refl _
  | step _ hs ih => exact ih.trans hs.grows

/-- A new PoR entry takes the next sequence number and consumes its event identifier and source. -/
theorem Por.sequence {b a e w w'} (h : (Por.exec b a e).run w = .ok ((), w'))
    (hn : w.fam.ids.get e.id = none) : ∃ q, w'.fam.ids.get e.id = some q ∧
      w.fam.events.get q = none ∧
      (match w.fam.head with | none => q = 1 | some x => q = x.seq + 1) := by
  obtain ⟨_, _, _, _, s, hs, rfl⟩ := (Por.ok_iff ..).1 h
  simp only [Por.next, State.replay, hn, Option.bind_eq_bind, Option.bind_eq_some_iff] at hs
  obtain ⟨r, hr, hs⟩ := hs
  split at hr
  · cases hr
    simp only [Bool.false_eq_true, if_false, Option.bind_eq_some_iff, Option.some.injEq] at hs
    obtain ⟨_, _, ⟨s1, q⟩, ha, rfl⟩ := hs
    obtain ⟨x, rfl, _, _, he, _, _, hq⟩ := append_spec ha
    exact ⟨q, by simp, he, hq⟩
  · cases hr

isi "iroha.instruction.v1::sorafs::SetSorafsReputationJournalAuthorityPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::impl Execute for SetSorafsReputationJournalAuthorityPolicy",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn validate_policy_predecessor(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn read_active_policy(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn validate_journal_head(",
    "crates/iroha_data_model/src/sorafs/reputation.rs::impl ReputationJournalAuthorityPolicyV1 {"]
  model := SetPolicy.exec
  characterization := [SetPolicy.ok_iff]
  effects := [SetPolicy.within]
  authority := [SetPolicy.authority]
  invariant := [SetPolicy.revision]

isi "iroha.instruction.v1::sorafs::AppendSorafsPorReputationJournalEntry" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::impl Execute for AppendSorafsPorReputationJournalEntry",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn execute_standalone_append(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn exact_entry_replay(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn validate_new_entry(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn prepare_validated_entry(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn read_policy_at_source_time(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::fn validate_event_indexes("]
  model := Por.exec
  characterization := [Por.ok_iff]
  effects := [Por.within]
  authority := [Por.authority]
  invariant := [Por.sequence]

isi "iroha.instruction.v1::sorafs::AppendSorafsStreamTokenReputationJournalEntry" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_reputation.rs::impl Execute for AppendSorafsStreamTokenReputationJournalEntry",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation/stream_token_delivery.rs::pub fn execute_append(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_reputation/stream_token_delivery.rs::fn expected_entry("]
  model := Token.exec
  characterization := [Token.ok_iff]
  effects := [Token.within]
  authority := [Token.authority]
  invariant := [Token.once]

end Iroha.Isi.SorafsMarket.Reputation
