import Iroha.Core.Tx

/-! Same-World gateway policy and mutation history consulted by the two scoped SoraFS gateway
permissions. Public-key identities, canonical frame lengths/decodes and domain-separated hash
computations are parameters. Time, version, row ordering and administrator separation are checked.
Each operator and observer carries its controller, which must bind to its account before any of
its keys is read (`specs/account_id_commitment.md` section 6.2). -/
namespace Iroha.Isi.Registry.Permissions.Gateway

structure Execution where
  height : UInt64
  entry : UInt32
  instruction : UInt32
  txHash : Nat
  atMs : UInt64
  authority : AccountId

def Execution.valid (e : Execution) : Bool :=
  e.height != 0 && e.txHash != 0 && e.atMs != 0 && e.atMs.toNat < 2^64-1

def follows (e prev : Execution) : Bool :=
  e.valid && prev.valid &&
    (e.height > prev.height || (e.height == prev.height &&
      (e.entry > prev.entry || (e.entry == prev.entry && e.instruction > prev.instruction)))) &&
    e.atMs ≥ prev.atMs && (e.height != prev.height || e.atMs == prev.atMs)

structure Head where
  revision : UInt64
  high : UInt64
  ack : UInt64
  live : UInt32
  last : UInt64
  deriving DecidableEq, Inhabited

def Head.valid (h : Head) : Bool :=
  h.ack ≤ h.high && h.high ≤ h.revision && h.live.toNat ≤ h.high.toNat &&
  (if h.revision == 0 then h == default else h.last != 0 && h.last.toNat < 2^64-1)

structure Policy where
  /-- Network hash interpreted as a big-endian integer. -/
  network : Nat
  name : String
  gateway : Nat
  revision : UInt64
  digest : Nat
  pending : UInt32
  tokens : UInt32
  ttl : UInt64
  /-- Each operator with its carried controller (an identity of the controller value), in
  account order. -/
  operators : List (AccountId × Nat)
  /-- Each observer with its carried controller, as `operators`. -/
  observers : List (AccountId × Nat)
  start : UInt64
  stop : UInt64
  age : UInt64
  enabled : Bool

structure PolicyRecord where
  policy : Policy
  previous : Nat
  instruction : Nat
  execution : Execution

structure PolicyHead where
  revision : UInt64
  policy : Nat
  record : Nat

structure MutationRecord where
  previous : Nat
  policyRevision : UInt64
  policyDigest : Nat
  recordDigest : Nat
  instruction : Nat
  execution : Execution
  before : Head
  after : Head
  writes : Nat
  count : UInt32

inductive Value where
  | policy (record : PolicyRecord)
  | policyHead (head : PolicyHead)
  | head (head : Head) (lastMutation : Nat)
  | mutation (record : MutationRecord)
  | other

structure Frame where
  bytes : Nat
  decoded : Option Value

/-- Keys within one exact gateway namespace. The empty suffix is the namespace key itself.
All suffixes are retained, including malformed and unexpected descendants. -/
structure Store where
  rows : Nat → List (String × Frame)
  /-- `AccountId::is_bound_to` of an account and a carried controller. -/
  binds : AccountId → Nat → Bool
  /-- Public keys of a carried controller: its single key or its multisig members. -/
  keys : Nat → List Nat
  deriveId : Nat → String → Nat
  policyBytes : Policy → Option Nat
  policyDigest : Policy → Option Nat
  /-- Hashes fail on a non-encodable record or one exceeding the 64 KiB frame bound. -/
  recordDigest : PolicyRecord → Option Nat
  mutationDigest : MutationRecord → Option Nat

def Policy.valid (p : Policy) (s : Store) : Bool :=
  p.gateway != 0 && p.revision != 0 && p.digest != 0 && p.pending != 0 && p.pending ≤ 1000000 &&
  p.tokens != 0 && p.tokens ≤ 1000000 && p.ttl != 0 && p.ttl ≤ 300000 &&
  p.network % 2 == 1 && !p.name.isEmpty && p.name.utf8ByteSize ≤ 128 &&
  p.name.toList.all (fun c => ('a' ≤ c && c ≤ 'z') || c.isDigit || ['.','-','_',':'].contains c) &&
  s.deriveId p.network p.name == p.gateway &&
  !p.operators.isEmpty && p.operators.length ≤ 16 && !p.observers.isEmpty && p.observers.length ≤ 16 &&
  p.start != 0 && p.stop > p.start && p.stop.toNat < 2^64-1 && p.age != 0 && p.age ≤ 300000 &&
  (s.policyBytes p).any (· ≤ 16384) && s.policyDigest p == some p.digest &&
  (p.operators ++ p.observers).all (fun (a,c) => s.binds a c) &&
  p.operators.all (fun o => !(p.observers.map Prod.fst).contains o.1) &&
  (p.operators.flatMap (s.keys ·.2)).all (fun key => !(p.observers.flatMap (s.keys ·.2)).contains key)

def frame (rows : List (String × Frame)) (key : String) : Option Frame :=
  (rows.find? (·.1 == key)).map Prod.snd

def read (rows : List (String × Frame)) (key : String) : Option Value := do
  let f ← frame rows key
  guard (f.bytes > 0 && f.bytes ≤ 65536)
  f.decoded

def latest (rows : List (String × Frame)) (stem : String) : Option String :=
  ((rows.map Prod.fst).filter (·.startsWith stem)).foldl (fun best key =>
    some (best.elim key (fun prev => if key < prev then prev else key))) none

def revKey (stem : String) (rev : UInt64) : String :=
  let digits := toString rev
  stem ++ String.ofList (List.replicate (20 - digits.length) '0') ++ digits

def policyBare (s : Store) (network id : Nat) (rev : UInt64) : Option PolicyRecord := do
  guard (rev != 0)
  let .policy r ← read (s.rows id) (revKey "policy/revision/" rev) | none
  guard (r.policy.valid s && r.execution.valid && r.policy.network == network && r.policy.gateway == id &&
    r.policy.revision == rev && r.instruction != 0 && ((rev == 1) == (r.previous == 0)))
  return r

def policyRecord (s : Store) (network id : Nat) (rev : UInt64) : Option PolicyRecord := do
  let p ← policyBare s network id rev
  if rev > 1 then
    let prev ← policyBare s network id (rev-1)
    guard (s.recordDigest prev == some p.previous && p.policy.name == prev.policy.name &&
      follows p.execution prev.execution)
  return p

def underPolicy (s : Store) (network id : Nat) (p : PolicyRecord) (e : Execution) : Option Unit := do
  guard ((p.policy.operators.map Prod.fst).contains e.authority && follows e p.execution)
  let .policyHead h ← read (s.rows id) "policy/head" | none
  guard (h.revision ≥ p.policy.revision)
  if h.revision > p.policy.revision then
    let next ← policyRecord s network id (p.policy.revision+1)
    guard (follows next.execution e)

def mutationBare (s : Store) (network id : Nat) (rev : UInt64) : Option MutationRecord := do
  guard (rev != 0)
  let .mutation r ← read (s.rows id) (revKey "mutation/" rev) | none
  guard (r.before.valid && r.after.valid && r.execution.valid && r.after.revision == rev &&
    r.before.revision.toNat + 1 == rev.toNat && r.after.last == r.execution.atMs &&
    r.before.last ≤ r.execution.atMs && r.before.high ≤ r.after.high && r.before.ack ≤ r.after.ack &&
    r.instruction != 0 && r.writes != 0 && r.count ≤ 1024 && ((rev == 1) == (r.previous == 0)))
  let p ← policyRecord s network id r.policyRevision
  guard (p.policy.digest == r.policyDigest && s.recordDigest p == some r.recordDigest)
  underPolicy s network id p r.execution
  return r

def mutationRecord (s : Store) (network id : Nat) (rev : UInt64) : Option MutationRecord := do
  let m ← mutationBare s network id rev
  if rev > 1 then
    let prev ← mutationBare s network id (rev-1)
    guard (s.mutationDigest prev == some m.previous && prev.after == m.before &&
      follows m.execution prev.execution)
  return m

/-- None denotes a corrupt history. Some false denotes a genuinely empty namespace. -/
def current (s : Store) (network id : Nat) : Option Bool := do
  guard (id != 0)
  let rows := s.rows id
  if (frame rows "policy/head").isNone then
    guard rows.isEmpty
    return false
  let .policyHead ph ← read rows "policy/head" | none
  let p ← policyRecord s network id ph.revision
  guard (ph.policy == p.policy.digest && s.recordDigest p == some ph.record &&
    latest rows "policy/revision/" == some (revKey "policy/revision/" ph.revision))
  let .head head hash ← read rows "head" | none
  guard head.valid
  let expected := fun stem n => if n == 0 then none else some (revKey stem n)
  guard (latest rows "row/admission/" == expected "row/admission/" head.high &&
    latest rows "row/acknowledgement/" == expected "row/acknowledgement/" head.ack)
  if head.revision == 0 then
    guard (hash == 0 && (latest rows "mutation/").isNone && (latest rows "row/").isNone)
  else
    let m ← mutationRecord s network id head.revision
    guard (m.after == head && s.mutationDigest m == some hash && m.policyRevision ≤ ph.revision &&
      latest rows "mutation/" == some (revKey "mutation/" head.revision))
    if m.policyRevision == ph.revision then guard (m.recordDigest == ph.record)
    else guard (follows p.execution m.execution)
  return true

end Iroha.Isi.Registry.Permissions.Gateway
