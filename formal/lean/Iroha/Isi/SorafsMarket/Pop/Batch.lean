import Iroha.Isi.SorafsMarket.Pop.Registry

/-! # SoraFS PoP registry: credential batches and revocation publications -/

namespace Iroha.Isi.SorafsMarket.Pop

/-- `active_policy` after the permission check. -/
def State.active (b : Block) (s : State) (a : AccountId) : Option (PolicyRec × Status) := do
  chk (b.now != 0)
  chk s.policyReadable
  let p ← s.policy
  chk (p.at_ ≤ b.now)
  chk (p.policy.account == a)
  chk (!p.policy.paused)
  let c ← s.status
  chk (s.statusOk c)
  chk (c.updated ≤ b.now)
  some (p, c)

structure Batch where
  digest : Nat
  root : Root
  list : RevList
  items : List Commitment
  /-- Canonical bytes of the whole batch. -/
  payload : Nat

/-- Strictly increasing credential commitments. -/
def ordered : List Commitment → Bool
  | a :: b :: t => decide (a.id < b.id) && ordered (b :: t)
  | _ => true

/-- `PopCredentialCommitmentBatchV1::validate` and the signed payloads. -/
def Batch.valid (o : Opaque) (x : Batch) : Bool :=
  x.digest != 0 && !x.items.isEmpty && decide (x.items.length ≤ 256) &&
  x.items.all Commitment.valid && ordered x.items && decide (x.items.map (·.nonce)).Nodup &&
  o.rootSigned x.root && x.list.valid o

/-- What the batch continues: previous times and the expected tree size. -/
structure Base where
  rootAt : Option Nat
  listAt : Option Nat
  size : Nat

/-- The exact successor of the active publications. -/
def Batch.base (x : Batch) (s : State) (c : Status) : Option Base :=
  if c.tree = 0 then do
    chk (x.root.version == 1 && x.root.previous.isNone && x.list.version == 1 &&
      x.list.entries.isEmpty)
    some ⟨none, none, x.items.length⟩
  else do
    let r ← s.root c.tree
    let l ← s.list c.list
    chk (c.tree + 1 ≤ u64Max && c.list + 1 ≤ u64Max)
    chk (x.root.version == c.tree + 1 && x.root.previous == c.root && x.list.version == c.list + 1)
    chk (x.list.entries == l.body.entries)
    let n ← addMax u64Max r.body.size x.items.length
    some ⟨some r.body.at_, some l.body.at_, n⟩

/-- `validate_publication_time`. -/
def timeOk (published : Nat) (previous : Option Nat) (now skew : Nat) : Bool :=
  decide (now + skew ≤ u64Max) && decide (published ≤ now + skew) &&
  previous.all (fun p => decide (p ≤ published))

/-- Every commitment is bound to this publication, inside the policy lifetime, and new. -/
def Batch.fresh (x : Batch) (s : State) (p : PolicyRec) : Bool :=
  x.items.all (fun i => i.root == x.root.digest && i.tree == x.root.version &&
    i.list == x.list.version && decide (i.issued ≤ i.expires) &&
    decide (i.expires - i.issued ≤ p.policy.maxLifetime) && decide (i.issued ≤ x.root.at_) &&
    decide (x.root.at_ < i.expires) && (s.credentials.get i.id).isNone &&
    (s.nonces.get i.nonce).isNone)

/-- Identity and cross-binding of the two publications. -/
def Batch.bound (x : Batch) (p : PolicyRec) : Bool :=
  x.digest == p.digest && decide (x.items.length ≤ p.policy.maxCredentials) &&
  x.root.issuerId == p.policy.issuerId && x.root.key == p.policy.key &&
  x.list.issuerId == p.policy.issuerId && x.list.key == p.policy.key && x.root.at_ == x.list.at_ &&
  x.list.root == x.root.digest

def putItems (t : Table Nat (Pub Commitment)) (f : Commitment → Pub Commitment) :
    List Commitment → Table Nat (Pub Commitment)
  | [] => t
  | i :: l => putItems (t.put i.id (f i)) f l

def putNonces (t : Table Nat Nat) : List Commitment → Table Nat Nat
  | [] => t
  | i :: l => putNonces (t.put i.nonce i.id) l

def Batch.state (x : Batch) (s : State) (p : PolicyRec) (c : Status) (n : Nat) (u : Audit) : State :=
  let mk : {α : Type} → α → Pub α := fun v => ⟨v, u.at_, u.by_, p.digest, (u.seq, u.digest)⟩
  { s with
    credentials := putItems s.credentials mk x.items
    nonces := putNonces s.nonces x.items
    roots := s.roots.put x.root.version (mk x.root)
    lists := s.lists.put x.list.version (mk x.list)
    audits := s.audits.put u.seq u
    status := some (Status.link { c with
      root := some x.root.digest, tree := x.root.version, list := x.list.version
      revRoot := some x.list.revRoot, credentials := n } u) }

def Commit.exec (b : Block) (a : AccountId) (x : Batch) : Prog State Unit := do
  let w ← view
  require (x.valid w.fam.op) .malformed
  require (may b w.authz a operates) .unauthorized
  let pc ← expect (w.fam.active b a) .policy
  require (x.bound pc.1) .policy
  let y ← expect (x.base w.fam pc.2) .policy
  require (x.root.size == y.size) .policy
  require (timeOk x.root.at_ y.rootAt b.now pc.1.policy.maxSkew) .policy
  require (timeOk x.list.at_ y.listAt b.now pc.1.policy.maxSkew) .policy
  require (x.fresh w.fam pc.1) .policy
  let n ← expect (addMax u64Max pc.2.credentials x.items.length) .arithmetic
  let u ← expect (w.fam.nextAudit pc.2 .batch (w.fam.op.payload .batch x.payload) b.now a)
    .arithmetic
  setFam (x.state w.fam pc.1 pc.2 n u)

theorem Commit.ok_iff (b a x w w') : (Commit.exec b a x).run w = .ok ((), w') ↔
    x.valid w.fam.op = true ∧ may b w.authz a operates = true ∧
    ∃ pc, w.fam.active b a = some pc ∧ x.bound pc.1 = true ∧
    ∃ y, x.base w.fam pc.2 = some y ∧ x.root.size = y.size ∧
    timeOk x.root.at_ y.rootAt b.now pc.1.policy.maxSkew = true ∧
    timeOk x.list.at_ y.listAt b.now pc.1.policy.maxSkew = true ∧ x.fresh w.fam pc.1 = true ∧
    ∃ n, addMax u64Max pc.2.credentials x.items.length = some n ∧
    ∃ u, w.fam.nextAudit pc.2 .batch (w.fam.op.payload .batch x.payload) b.now a = some u ∧
    w' = { w with fam := x.state w.fam pc.1 pc.2 n u } := by
  isi_ok [Commit.exec]

theorem Commit.within (b a x) : (Commit.exec b a x).Within Effects.tables := by
  unfold Commit.exec; effects

theorem active_spec {b s a p c} (h : State.active b s a = some (p, c)) :
    s.policy = some p ∧ s.status = some c ∧ p.policy.account = a ∧ p.policy.paused = false := by
  simp only [State.active, Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some,
    Option.some.injEq, Prod.mk.injEq, beq_iff_eq, Bool.not_eq_true'] at h
  obtain ⟨_, _, _, _, q, hq, _, _, _, ha, _, hp, d, hd, _, _, _, _, rfl, rfl⟩ := h
  exact ⟨hq, hd, ha, hp⟩

/-- Only the exact governed issuer account, holding the operator permission, publishes. -/
theorem Commit.authority {b a x w w'} (h : (Commit.exec b a x).run w = .ok ((), w')) :
    (b.height = 1 ∨ w.authz.holds a operates = true) ∧
    ∃ p, w.fam.policy = some p ∧ p.policy.account = a ∧ p.policy.paused = false := by
  obtain ⟨_, hm, ⟨p, c⟩, hp, _⟩ := (Commit.ok_iff ..).1 h
  obtain ⟨h1, _, h2, h3⟩ := active_spec hp
  exact ⟨by simpa [may] using hm, p, h1, h2, h3⟩

/-- Versions advance by exactly one, the revocation snapshot is carried over unchanged, every
credential and nonce is new, and the audit chain grows by one link on its head. -/
theorem Commit.successor {b a x w w' c} (hc : w.fam.status = some c)
    (h : (Commit.exec b a x).run w = .ok ((), w')) :
    x.root.version = c.tree + 1 ∧
    (∀ i ∈ x.items, w.fam.credentials.get i.id = none ∧ w.fam.nonces.get i.nonce = none) ∧
    ∃ c', w'.fam.status = some c' ∧ c'.tree = c.tree + 1 ∧ c'.seq = c.seq + 1 := by
  obtain ⟨_, _, ⟨p, c0⟩, hp, _, y, hy, _, _, _, hf, n, _, u, hu, rfl⟩ := (Commit.ok_iff ..).1 h
  obtain ⟨_, hst, _⟩ := active_spec hp
  rw [hc] at hst; cases hst
  have hv : x.root.version = c.tree + 1 := by
    unfold Batch.base at hy
    split at hy
    · rename_i h0
      have h0 : c.tree = 0 := h0
      simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Bool.and_eq_true,
        beq_iff_eq] at hy
      obtain ⟨_, ⟨⟨⟨h1, _⟩, _⟩, _⟩, _⟩ := hy
      rw [h0]
      exact h1
    · simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Bool.and_eq_true,
        beq_iff_eq] at hy
      obtain ⟨_, _, _, _, _, _, _, ⟨⟨h1, _⟩, _⟩, _⟩ := hy
      exact h1
  refine ⟨hv, fun i hi => ?_, _, rfl, hv, (nextAudit_spec hu).1⟩
  have := List.all_eq_true.1 hf i hi
  simp only [Bool.and_eq_true, Option.isNone_iff_eq_none] at this
  exact ⟨this.1.2, this.2⟩

/-! ## Revocation publications -/

structure Publish where
  digest : Nat
  list : RevList
  payload : Nat

/-- Entries that the previous publication did not have. -/
def Publish.added (x : Publish) (prev : List Entry) : List Entry :=
  x.list.entries.filter (fun e => !prev.any (·.nonce == e.nonce))

/-- Nothing already revoked is dropped or changed. -/
def Publish.keeps (x : Publish) (prev : List Entry) : Bool :=
  prev.all (fun e => (x.list.entries.find? (·.nonce == e.nonce)) == some e)

/-- A new entry names a committed credential and is not revoked yet. -/
def Publish.entryOk (x : Publish) (s : State) (e : Entry) : Bool :=
  decide (e.at_ ≤ x.list.at_) &&
  (s.nonces.get (s.op.nonce e.nonce)).any (fun id =>
    (s.credentials.get id).any (fun c => c.body.valid && c.body.id == id &&
      c.body.nonce == s.op.nonce e.nonce && decide (c.body.issued ≤ e.at_) &&
      s.bound c.audit [.batch] c.by_ c.at_)) &&
  (s.revocations.get (s.op.nonce e.nonce)).isNone

def Publish.record (x : Publish) (s : State) (p : PolicyRec) (u : Audit) (e : Entry) : Revocation :=
  ⟨(s.nonces.get (s.op.nonce e.nonce)).getD 0, x.list.version, x.list.root, e.at_, e.reason, u.at_,
    u.by_, p.digest, (u.seq, u.digest)⟩

def putRevocations (t : Table Nat Revocation) (k : Entry → Nat) (f : Entry → Revocation) :
    List Entry → Table Nat Revocation
  | [] => t
  | e :: l => putRevocations (t.put (k e) (f e)) k f l

def Publish.state (x : Publish) (s : State) (p : PolicyRec) (c : Status) (prev : List Entry)
    (n : Nat) (u : Audit) : State :=
  { s with
    revocations := putRevocations s.revocations (fun e => s.op.nonce e.nonce) (x.record s p u)
      (x.added prev)
    lists := s.lists.put x.list.version ⟨x.list, u.at_, u.by_, p.digest, (u.seq, u.digest)⟩
    audits := s.audits.put u.seq u
    status := some (Status.link { c with
      revoked := n, list := x.list.version, revRoot := some x.list.revRoot } u) }

def Publish.bound (x : Publish) (p : PolicyRec) (c : Status) : Bool :=
  x.digest == p.digest && c.tree != 0 && x.list.issuerId == p.policy.issuerId &&
  x.list.key == p.policy.key && some x.list.root == c.root && decide (c.list + 1 ≤ u64Max) &&
  x.list.version == c.list + 1

def Publish.exec (b : Block) (a : AccountId) (x : Publish) : Prog State Unit := do
  let w ← view
  require (x.list.valid w.fam.op) .verification
  require (may b w.authz a operates) .unauthorized
  let pc ← expect (w.fam.active b a) .policy
  require (x.bound pc.1 pc.2) .policy
  let l ← expect (w.fam.list pc.2.list) .malformed
  require (timeOk x.list.at_ (some l.body.at_) b.now pc.1.policy.maxSkew) .policy
  require (x.keeps l.body.entries) .policy
  require (!(x.added l.body.entries).isEmpty &&
    decide ((x.added l.body.entries).length ≤ pc.1.policy.maxRevocations)) .policy
  let u ← expect (w.fam.nextAudit pc.2 .revocations (w.fam.op.payload .revocations x.payload)
    b.now a) .arithmetic
  require ((x.added l.body.entries).all (x.entryOk w.fam)) .policy
  let n ← expect (addMax u64Max pc.2.revoked (x.added l.body.entries).length) .arithmetic
  require (n ≤ pc.2.credentials) .malformed
  setFam (x.state w.fam pc.1 pc.2 l.body.entries n u)

theorem Publish.ok_iff (b a x w w') : (Publish.exec b a x).run w = .ok ((), w') ↔
    x.list.valid w.fam.op = true ∧ may b w.authz a operates = true ∧
    ∃ pc, w.fam.active b a = some pc ∧ x.bound pc.1 pc.2 = true ∧
    ∃ l, w.fam.list pc.2.list = some l ∧
    timeOk x.list.at_ (some l.body.at_) b.now pc.1.policy.maxSkew = true ∧
    x.keeps l.body.entries = true ∧ (x.added l.body.entries).isEmpty = false ∧
    (x.added l.body.entries).length ≤ pc.1.policy.maxRevocations ∧
    ∃ u, w.fam.nextAudit pc.2 .revocations (w.fam.op.payload .revocations x.payload) b.now a
      = some u ∧ (x.added l.body.entries).all (x.entryOk w.fam) = true ∧
    ∃ n, addMax u64Max pc.2.revoked (x.added l.body.entries).length = some n ∧
    n ≤ pc.2.credentials ∧ w' = { w with fam := x.state w.fam pc.1 pc.2 l.body.entries n u } := by
  isi_ok [Publish.exec]

theorem Publish.within (b a x) : (Publish.exec b a x).Within Effects.tables := by
  unfold Publish.exec; effects

theorem Publish.authority {b a x w w'} (h : (Publish.exec b a x).run w = .ok ((), w')) :
    (b.height = 1 ∨ w.authz.holds a operates = true) ∧
    ∃ p, w.fam.policy = some p ∧ p.policy.account = a ∧ p.policy.paused = false := by
  obtain ⟨_, hm, ⟨p, c⟩, hp, _⟩ := (Publish.ok_iff ..).1 h
  obtain ⟨h1, _, h2, h3⟩ := active_spec hp
  exact ⟨by simpa [may] using hm, p, h1, h2, h3⟩

/-- No revocation is ever dropped or changed, and revoked credentials never exceed committed ones. -/
theorem Publish.monotone {b a x w w'} (h : (Publish.exec b a x).run w = .ok ((), w')) :
    ∃ c l c', w.fam.status = some c ∧ w.fam.list c.list = some l ∧
      (∀ e ∈ l.body.entries, e ∈ x.list.entries) ∧ w'.fam.status = some c' ∧
      c'.list = c.list + 1 ∧ c.revoked < c'.revoked ∧ c'.revoked ≤ c'.credentials ∧
      c'.seq = c.seq + 1 := by
  obtain ⟨_, _, ⟨p, c⟩, hp, hb, l, hl, _, hk, hne, _, u, hu, _, n, hn, hle, rfl⟩ :=
    (Publish.ok_iff ..).1 h
  obtain ⟨_, hst, _⟩ := active_spec hp
  simp only [Publish.bound, Bool.and_eq_true, beq_iff_eq] at hb
  rw [addMax_some] at hn
  refine ⟨c, l, _, hst, hl, fun e he => ?_, rfl, hb.2, ?_, hle, (nextAudit_spec hu).1⟩
  · have := List.all_eq_true.1 hk e he
    simp only [beq_iff_eq] at this
    exact List.mem_of_find?_eq_some this
  · have : 0 < (x.added l.body.entries).length := by
      cases h1 : x.added l.body.entries with
      | nil => rw [h1] at hne; cases hne
      | cons y t => simp
    have e : n = c.revoked + (x.added l.body.entries).length := hn.2
    show c.revoked < n
    omega

end Iroha.Isi.SorafsMarket.Pop
