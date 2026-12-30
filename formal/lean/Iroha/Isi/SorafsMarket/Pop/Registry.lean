import Iroha.Isi.SorafsMarket.Common

/-!
# SoraFS PoP credential registry

Issuer policy rotation, atomic credential batches with their root and revocation publications, and
revocation-only publications. Signatures, Merkle roots, digests and canonical text are opaque;
versions, sizes, times, counters, snapshots and the audit chain are exact.
-/

namespace Iroha.Isi.SorafsMarket.Pop

structure Policy where
  version : Nat
  revision : Nat
  predecessor : Option Nat
  issuerId : Nat
  account : AccountId
  key : Nat
  maxCredentials : Nat
  maxRevocations : Nat
  maxLifetime : Nat
  maxSkew : Nat
  paused : Bool
  deriving DecidableEq, Repr

/-- `PopIssuerPolicyV1::validate`; `keyOk` is Ed25519 key decoding and issuer text syntax. -/
def Policy.valid (keyOk : Policy → Bool) (p : Policy) : Bool :=
  p.version == 1 && p.revision != 0 &&
  (if p.revision == 1 then p.predecessor.isNone else p.predecessor.any (· != 0)) && keyOk p &&
  p.key != 0 && decide (1 ≤ p.maxCredentials ∧ p.maxCredentials ≤ 256) &&
  decide (1 ≤ p.maxRevocations ∧ p.maxRevocations ≤ 4096) &&
  decide (1 ≤ p.maxLifetime ∧ p.maxLifetime ≤ 315360000) && decide (p.maxSkew ≤ 3600)

inductive Kind where | policy | batch | revocations deriving DecidableEq, Repr

/-- `PopRegistryAuditDigestRecordV1`. -/
structure Audit where
  seq : Nat
  kind : Kind
  payload : Nat
  previous : Option Nat
  digest : Nat
  at_ : Nat
  by_ : AccountId
  deriving DecidableEq, Repr

structure PolicyRec where
  policy : Policy
  digest : Nat
  at_ : Nat
  by_ : AccountId
  audit : Nat × Nat
  deriving DecidableEq, Repr

structure Status where
  root : Option Nat := none
  tree : Nat := 0
  list : Nat := 0
  revRoot : Option Nat := none
  credentials : Nat := 0
  revoked : Nat := 0
  seq : Nat := 0
  head : Option Nat := none
  updated : Nat := 0
  deriving DecidableEq, Repr

/-- `PopCommitmentRootV1`. -/
structure Root where
  digest : Nat
  version : Nat
  size : Nat
  previous : Option Nat
  issuerId : Nat
  key : Nat
  at_ : Nat
  deriving DecidableEq, Repr

structure Entry where
  nonce : Nat
  at_ : Nat
  reason : Nat
  deriving DecidableEq, Repr

/-- `PopRevocationListV1`. -/
structure RevList where
  version : Nat
  root : Nat
  revRoot : Nat
  issuerId : Nat
  key : Nat
  at_ : Nat
  entries : List Entry
  deriving DecidableEq, Repr

/-- `PopCredentialCommitmentV1`. -/
structure Commitment where
  id : Nat
  nonce : Nat
  root : Nat
  tree : Nat
  list : Nat
  issued : Nat
  expires : Nat
  deriving DecidableEq, Repr

def Commitment.valid (c : Commitment) : Bool :=
  c.id != 0 && c.nonce != 0 && c.root != 0 && c.tree != 0 && c.list != 0 && c.issued != 0 &&
  decide (c.issued < c.expires)

/-- A stored publication: payload, its time, its policy and its audit link. -/
structure Pub (α : Type) where
  body : α
  at_ : Nat
  by_ : AccountId
  policy : Nat
  audit : Nat × Nat
  deriving DecidableEq

structure Revocation where
  credential : Nat
  list : Nat
  root : Nat
  revokedAt : Nat
  reason : Nat
  at_ : Nat
  by_ : AccountId
  policy : Nat
  audit : Nat × Nat
  deriving DecidableEq, Repr

structure Opaque where
  keyOk : Policy → Bool
  policy : Policy → Nat
  payload : Kind → Nat → Nat
  audit : Nat → Kind → Nat → Option Nat → Nat → AccountId → Nat
  rootSigned : Root → Bool
  listSigned : RevList → Bool
  /-- `pop_revocation_nonce_commitment_v1`. -/
  nonce : Nat → Nat

structure State where
  op : Opaque
  policy : Option PolicyRec
  status : Option Status
  audits : Table Nat Audit
  credentials : Table Nat (Pub Commitment)
  nonces : Table Nat Nat
  roots : Table Nat (Pub Root)
  lists : Table Nat (Pub RevList)
  revocations : Table Nat Revocation

/-- `validate_audit_binding`. -/
def State.bound (s : State) (a : Nat × Nat) (ks : List Kind) (by_ : AccountId) (at_ : Nat) : Bool :=
  (s.audits.get a.1).any (fun r => r.seq == a.1 && r.digest == a.2 && ks.contains r.kind &&
    r.by_ == by_ && r.at_ == at_ &&
    r.digest == s.op.audit r.seq r.kind r.payload r.previous r.at_ r.by_)

def State.policyReadable (s : State) : Bool :=
  match s.policy with
  | none => true
  | some p => p.policy.valid s.op.keyOk && s.op.policy p.policy == p.digest && p.at_ != 0 &&
    s.bound p.audit [.policy] p.by_ p.at_

/-- `read_root`. -/
def State.root (s : State) (v : Nat) : Option (Pub Root) := do
  let r ← s.roots.get v
  chk (s.op.rootSigned r.body && r.body.version == v && r.at_ != 0 && r.policy != 0 &&
    s.bound r.audit [.batch] r.by_ r.at_)
  some r

/-- Strictly increasing nonces. -/
def sorted : List Entry → Bool
  | a :: b :: t => decide (a.nonce < b.nonce) && sorted (b :: t)
  | _ => true

/-- `verify_pop_revocation_list_signature_v1`: signature, root, order and the entry bound. -/
def RevList.valid (o : Opaque) (l : RevList) : Bool :=
  o.listSigned l && sorted l.entries && decide (l.entries.length ≤ 4096)

/-- `read_revocation_publication`. -/
def State.list (s : State) (v : Nat) : Option (Pub RevList) := do
  let r ← s.lists.get v
  chk (r.body.valid s.op && r.body.version == v && r.at_ != 0 && r.policy != 0 &&
    s.bound r.audit [.batch, .revocations] r.by_ r.at_)
  some r

/-- `read_status`, when a status is stored. -/
def State.statusOk (s : State) (c : Status) : Bool :=
  c.seq != 0 && c.head.isSome && c.updated != 0 &&
  (s.audits.get c.seq).any (fun a => a.seq == c.seq && some a.digest == c.head && a.at_ == c.updated) &&
  ((c.root.isNone && c.tree == 0 && c.list == 0 && c.revRoot.isNone && c.credentials == 0 &&
      c.revoked == 0) ||
    (c.root.isSome && c.tree != 0 && c.list != 0 && c.revRoot.isSome && c.credentials != 0 &&
      decide (c.revoked ≤ c.credentials) &&
      (s.root c.tree).any (fun r => some r.body.digest == c.root &&
        (s.list c.list).any (fun l => l.body.root == r.body.digest &&
          some l.body.revRoot == c.revRoot))))

def State.statusReadable (s : State) : Bool := s.status.all s.statusOk

/-- `prepare_audit`. -/
def State.nextAudit (s : State) (c : Status) (k : Kind) (payload now : Nat) (a : AccountId) :
    Option Audit := do
  let n ← addMax u64Max c.seq 1
  chk ((n == 1) == c.head.isNone)
  some ⟨n, k, payload, c.head, s.op.audit n k payload c.head now a, now, a⟩

/-- `apply_audit`. -/
def Status.link (c : Status) (a : Audit) : Status :=
  { c with seq := a.seq, head := some a.digest, updated := a.at_ }

def manages : Perm := unit "CanManageSorafsPopRegistry"
def operates : Perm := unit "CanOperateSorafsPopIssuer"

/-- `has_permission`: genesis bootstraps without the token. -/
def may (b : Block) (z : Authz) (a : AccountId) (p : Perm) : Bool := b.height == 1 || z.holds a p

theorem nextAudit_spec {s c k payload now a x} (h : State.nextAudit s c k payload now a = some x) :
    x.seq = c.seq + 1 ∧ x.previous = c.head ∧ x.kind = k ∧ x.by_ = a ∧ x.at_ = now := by
  simp only [State.nextAudit, Option.bind_eq_bind, Option.bind_eq_some_iff, addMax_some,
    Option.some.injEq] at h
  obtain ⟨_, ⟨_, rfl⟩, _, _, rfl⟩ := h
  exact ⟨rfl, rfl, rfl, rfl, rfl⟩

/-! ## Issuer policy -/

/-- The status a new policy continues from, or a refusal. -/
def State.activates (s : State) (p : Policy) : Option Status :=
  match s.policy, s.status with
  | none, none => do
    chk (p.revision == 1 && p.predecessor.isNone)
    some {}
  | some cur, some c => do
    chk (cur.policy.revision + 1 ≤ u64Max && p.revision == cur.policy.revision + 1)
    chk (p.predecessor == some cur.digest)
    chk (p.issuerId == cur.policy.issuerId)
    some c
  | _, _ => none

def SetPolicy.state (s : State) (p : Policy) (c : Status) (x : Audit) : State :=
  { s with
    policy := some ⟨p, s.op.policy p, x.at_, x.by_, (x.seq, x.digest)⟩
    audits := s.audits.put x.seq x
    status := some (c.link x) }

def SetPolicy.exec (b : Block) (a : AccountId) (p : Policy) : Prog State Unit := do
  let w ← view
  require (may b w.authz a manages) .unauthorized
  require (p.valid w.fam.op.keyOk) .malformed
  require (w.ledger.account p.account) .notFound
  require (b.now != 0) .policy
  require (w.fam.policyReadable && w.fam.statusReadable) .malformed
  let c ← expect (w.fam.activates p) .policy
  let x ← expect (w.fam.nextAudit c .policy (w.fam.op.payload .policy (w.fam.op.policy p)) b.now a)
    .arithmetic
  setFam (SetPolicy.state w.fam p c x)

theorem SetPolicy.ok_iff (b a p w w') : (SetPolicy.exec b a p).run w = .ok ((), w') ↔
    may b w.authz a manages = true ∧ p.valid w.fam.op.keyOk = true ∧
    w.ledger.account p.account = true ∧ (b.now != 0) = true ∧ w.fam.policyReadable = true ∧
    w.fam.statusReadable = true ∧
    ∃ c, w.fam.activates p = some c ∧
    ∃ x, w.fam.nextAudit c .policy (w.fam.op.payload .policy (w.fam.op.policy p)) b.now a = some x ∧
    w' = { w with fam := SetPolicy.state w.fam p c x } := by
  isi_ok [SetPolicy.exec]

theorem SetPolicy.within (b a p) : (SetPolicy.exec b a p).Within Effects.tables := by
  unfold SetPolicy.exec; effects

theorem SetPolicy.authority {b a p w w'} (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    b.height = 1 ∨ w.authz.holds a manages = true := by
  simpa [may] using ((SetPolicy.ok_iff ..).1 h).1

/-- The revision strictly increases, the predecessor is bound and the issuer identity is fixed. -/
theorem SetPolicy.revision {b a p w w' cur} (hc : w.fam.policy = some cur)
    (h : (SetPolicy.exec b a p).run w = .ok ((), w')) :
    p.revision = cur.policy.revision + 1 ∧ p.predecessor = some cur.digest ∧
    p.issuerId = cur.policy.issuerId := by
  obtain ⟨_, _, _, _, _, _, c, ha, _⟩ := (SetPolicy.ok_iff ..).1 h
  simp only [State.activates, hc] at ha
  split at ha
  · rename_i h1 _; cases h1
  · rename_i h1 _
    cases h1
    simp only [Option.bind_eq_bind, Option.bind_eq_some_iff, chk_some, Bool.and_eq_true,
      beq_iff_eq] at ha
    obtain ⟨_, ⟨_, h1⟩, _, h2, _, h3, _⟩ := ha
    exact ⟨h1, h2, h3⟩
  · cases ha

isi "iroha.instruction.v1::sorafs::SetSorafsPopIssuerPolicy" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::impl Execute for SetSorafsPopIssuerPolicy",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn read_status_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn read_policy_with_current(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn prepare_audit(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn apply_audit(",
    "crates/iroha_core/src/smartcontracts/isi/sorafs_pop_registry.rs::fn has_permission(",
    "crates/iroha_data_model/src/sorafs/pop_registry.rs::impl PopIssuerPolicyV1 {"]
  model := SetPolicy.exec
  characterization := [SetPolicy.ok_iff]
  effects := [SetPolicy.within]
  authority := [SetPolicy.authority]
  invariant := [SetPolicy.revision]

end Iroha.Isi.SorafsMarket.Pop
