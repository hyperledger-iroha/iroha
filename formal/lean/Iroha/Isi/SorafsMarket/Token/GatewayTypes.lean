import Iroha.Isi.SorafsMarket.Token.Authority

/-!
# Stream-token gateway: records and stored-state readers

One `Gw` is one gateway namespace. Digests, canonical frames, request grammar and key disjointness of
controllers are opaque. Policy revisions, sequences, quotas, leases, the expiry index, permanent rows
and the mutation chain are exact.
-/

namespace Iroha.Isi.SorafsMarket.Token.Gateway

open Authority (Exec Ctx)

/-- `StreamTokenGatewayAdmissionQualificationV1`. -/
structure Qual where
  gateway : Nat
  revision : Nat
  digest : Nat
  maxPending : Nat
  maxTokens : Nat
  ttl : Nat
  deriving DecidableEq, Repr

/-- `StreamTokenGatewayPolicyV1`. -/
structure Policy where
  network : Nat
  compliance : Nat
  qual : Qual
  /-- Each operator with its carried controller (an identity of the controller value), in account
  order (`specs/account_id_commitment.md` section 6.2). -/
  operators : List (AccountId × Nat)
  /-- Each observer with its carried controller, as `operators`. -/
  observers : List (AccountId × Nat)
  enabled : Bool
  start : Nat
  stop : Nat
  maxAge : Nat
  deriving DecidableEq, Repr

structure PolicyRec where
  policy : Policy
  pred : Nat
  instr : Nat
  exec : Exec
  deriving DecidableEq, Repr

inductive Violation where
  | expired | concurrency | requests | bytes | identity | other (n : Nat)
  deriving DecidableEq, Repr

/-- `StreamTokenValidationStatusV1`. -/
inductive Status where
  | accepted | violation (v : Violation) | excluded (n : Nat)
  deriving DecidableEq, Repr

def Status.counts : Status → Bool
  | .excluded _ => false
  | _ => true

/-- Signed quota inputs. -/
structure QuotaReq where
  token : Nat
  streams : Nat
  rpm : Nat
  rate : Nat
  requested : Nat
  observed : Nat
  expires : Nat
  deriving DecidableEq, Repr

structure Request where
  attempt : Nat
  provider : Nat
  context : Nat
  body : Option Nat
  key : Option Nat
  validated : Nat
  status : Status
  quota : Option QuotaReq
  deriving DecidableEq, Repr

/-- `StreamTokenGatewayAdmissionRecordV1`. -/
structure Record where
  attempt : Nat
  admitted : Qual
  provider : Nat
  seq : Nat
  context : Nat
  body : Option Nat
  key : Option Nat
  validated : Nat
  status : Status
  retry : Option Nat
  lease : Option Nat
  leaseExp : Option Nat
  tokenExp : Option Nat
  deriving DecidableEq, Repr

structure Adm where
  request : Request
  record : Record
  exec : Exec
  deriving DecidableEq, Repr

structure Identity where
  provider : Nat
  token : Nat
  body : Nat
  key : Nat
  streams : Nat
  rpm : Nat
  rate : Nat
  expires : Nat
  deriving DecidableEq, Repr

structure Quota where
  gen : Nat
  reqStart : Nat
  requests : Nat
  byteStart : Nat
  bytes : Nat
  active : Nat
  retire : Nat
  deriving DecidableEq, Repr

structure Lease where
  seq : Nat
  scope : Nat
  gen : Nat
  expires : Nat
  deriving DecidableEq, Repr

structure Term where
  rev : Nat
  grant : Lease
  expired : Bool
  exec : Exec
  deriving DecidableEq, Repr

/-- Disposition of one native reputation delivery. -/
inductive Disp where
  | pending
  | excluded
  | delivered (seq event : Nat) (e : Exec)
  | expired (e : Exec)
  | cancelled (policy : Nat) (qual : Qual) (reason : Nat) (e : Exec)
  deriving DecidableEq, Repr

structure DState where
  source : Nat
  disp : Disp
  deriving DecidableEq, Repr

structure Ack where
  record : Record
  rev : Nat
  exec : Exec
  delivery : DState
  deriving DecidableEq, Repr

/-- Expiry targets; leases sort before quotas at equal deadlines. -/
inductive Target where
  | lease (id : Nat)
  | quota (scope : Nat)
  deriving DecidableEq, Repr

structure Due where
  at_ : Nat
  target : Target
  deriving DecidableEq, Repr

/-- `GatewayHeadV1`. -/
structure Head where
  revision : Nat := 0
  last : Nat := 0
  high : Nat := 0
  acked : Nat := 0
  live : Nat := 0
  deriving DecidableEq, Repr

/-- `GatewayMutationRecordV1`. -/
structure Mut where
  pred : Nat
  rev : Nat
  polDig : Nat
  recDig : Nat
  instr : Nat
  exec : Exec
  before : Head
  after : Head
  deriving DecidableEq, Repr

structure Opaque where
  /-- `derive_stream_token_gateway_id_v1`. -/
  gatewayId : Nat → Nat → Nat
  policyDigest : Policy → Nat
  /-- `AccountId::is_bound_to` of an account and a carried controller. -/
  binds : AccountId → Nat → Bool
  /-- Public keys of a carried controller: its single key or its multisig members. -/
  keys : Nat → List Nat
  policyRec : PolicyRec → Nat
  mutRec : Mut → Nat
  /-- Request grammar and size. -/
  request : Request → Bool
  requestDigest : Request → Nat
  /-- Field-by-field agreement of a record with its request, and the record's own shape. -/
  shape : Record → Request → Bool
  scope : Nat → Nat → Nat
  leaseId : Nat → Nat → Nat → Nat

/-- One gateway namespace. -/
structure Gw where
  policies : Table Nat PolicyRec
  /-- Policy head: revision, policy digest, record digest. -/
  prev : Nat
  pdig : Nat
  precDig : Nat
  head : Head
  mdig : Nat
  mutations : Table Nat Mut
  contexts : Table Nat (Nat × Nat)
  admissions : Table Nat Adm
  identities : Table Nat Identity
  /-- Generation and whether a quota row is live. -/
  lifecycles : Table Nat (Nat × Bool)
  quotas : Table Nat Quota
  leases : Table Nat Lease
  terminals : Table Nat Term
  acks : Table Nat Ack
  due : List Due

def Qual.valid (q : Qual) : Bool :=
  q.gateway != 0 && q.revision != 0 && q.digest != 0 && q.maxPending != 0 &&
  decide (q.maxPending ≤ 1000000) && q.maxTokens != 0 && decide (q.maxTokens ≤ 1000000) && q.ttl != 0 &&
  decide (q.ttl ≤ 300000)

/-- `StreamTokenGatewayPolicyV1::validate`. -/
def Policy.valid (o : Opaque) (p : Policy) : Bool :=
  p.qual.valid && o.gatewayId p.network p.compliance == p.qual.gateway && !p.operators.isEmpty &&
  decide (p.operators.length ≤ 16) && !p.observers.isEmpty && decide (p.observers.length ≤ 16) &&
  p.start != 0 && decide (p.start < p.stop) &&
  decide (p.stop < u64Max) && p.maxAge != 0 && decide (p.maxAge ≤ 300000) &&
  o.policyDigest p == p.qual.digest &&
  (p.operators ++ p.observers).all (fun (a,c) => o.binds a c) &&
  p.operators.all (fun x => !(p.observers.map Prod.fst).contains x.1) &&
  (p.operators.flatMap (o.keys ·.2)).all (fun key => !(p.observers.flatMap (o.keys ·.2)).contains key)

/-- `validate_replacement`. -/
def Policy.replaces (o : Opaque) (p q : Policy) : Bool :=
  q.valid o && p.valid o && p.network == q.network && p.compliance == q.compliance &&
  p.qual.gateway == q.qual.gateway && q.qual.revision + 1 == p.qual.revision

/-- `allows_admission_at`. -/
def Policy.allows (p : Policy) (now : Nat) : Bool :=
  p.enabled && decide (p.start ≤ now) && decide (now < p.stop)

def Exec.ok (e : Exec) : Bool := e.height != 0 && e.tx != 0 && e.at_ != 0 && decide (e.at_ < u64Max)

/-- `after_execution`: strictly later position, no earlier time, one time per block. -/
def Exec.follows (x y : Exec) : Bool :=
  Exec.ok x && Exec.ok y && x.after y && decide (y.at_ ≤ x.at_) && (x.height != y.height || x.at_ == y.at_)

/-- `GatewayReadCut::Execution::contains`. -/
def Exec.sees (e x : Exec) : Bool :=
  x.height != 0 && x.tx != 0 && x.at_ != 0 && decide (x.at_ ≤ e.at_) && !x.after e

def Head.valid (h : Head) : Bool :=
  decide (h.acked ≤ h.high) && decide (h.high ≤ h.revision) && decide (h.live ≤ h.high) &&
  (h.revision != 0 || h == {}) && (h.revision == 0 || h.last != 0 && decide (h.last < u64Max))

/-- The newest stored key of a sequence-indexed table is the head's. -/
def topIs {α : Type} (t : Table Nat α) (n : Nat) : Bool :=
  t.all (fun e => decide (e.1 ≤ n)) && (n == 0 && t.isEmpty || n != 0 && (t.get n).isSome)

def PolicyRec.linked (o : Opaque) (r x : PolicyRec) : Bool :=
  o.policyRec x == r.pred && r.policy.replaces o x.policy && Exec.follows r.exec x.exec

/-- `read_policy_record`. -/
def Gw.policyRec (o : Opaque) (g : Gw) (rev : Nat) : Option PolicyRec := do
  let r ← g.policies.get rev
  chk (r.policy.valid o && r.policy.qual.revision == rev)
  chk (decide (rev ≤ 1) || (g.policies.get (rev - 1)).any (fun x => r.linked o x))
  some r

def Gw.empty (g : Gw) : Bool :=
  g.mutations.isEmpty && g.contexts.isEmpty && g.admissions.isEmpty && g.identities.isEmpty &&
  g.lifecycles.isEmpty && g.quotas.isEmpty && g.leases.isEmpty && g.terminals.isEmpty &&
  g.acks.isEmpty && g.due.isEmpty

/-- The head's mutation record, under the policy of its time. -/
def Gw.chained (o : Opaque) (g : Gw) (r : PolicyRec) : Bool :=
  if g.head.revision = 0 then g.mdig == 0 && g.empty
  else topIs g.mutations g.head.revision &&
    (g.mutations.get g.head.revision).any (fun m => m.after == g.head && o.mutRec m == g.mdig &&
      decide (m.rev ≤ g.prev) &&
      (if m.rev = g.prev then m.recDig == g.precDig else Exec.follows r.exec m.exec) &&
      (decide (g.head.revision ≤ 1) || (g.mutations.get (g.head.revision - 1)).any (fun x =>
        o.mutRec x == m.pred && x.after == m.before && Exec.follows m.exec x.exec)))

/-- `read_current`. -/
def Gw.current (o : Opaque) (g : Gw) : Option PolicyRec := do
  let r ← g.policyRec o g.prev
  chk (g.pdig == r.policy.qual.digest && g.precDig == o.policyRec r && topIs g.policies g.prev)
  chk (g.head.valid && topIs g.admissions g.head.high && topIs g.acks g.head.acked)
  chk (g.chained o r)
  some r

/-- `after_current`. -/
def Gw.precedes (g : Gw) (r : PolicyRec) (e : Exec) : Bool :=
  Exec.follows e r.exec && (g.head.revision == 0 ||
    (g.mutations.get g.head.revision).any (fun m => Exec.follows e m.exec))

/-- A retained record under a later or equal qualification. -/
def Qual.admits (q : Qual) (r : Record) : Bool :=
  q.valid && r.admitted.gateway == q.gateway && decide (r.admitted.revision ≤ q.revision) &&
  (r.admitted.revision != q.revision || r.admitted == q)

/-- `read::admission`. -/
def Gw.admission (o : Opaque) (g : Gw) (p : Policy) (e : Exec) (seq : Nat) : Option Adm := do
  let a ← g.admissions.get seq
  chk (seq != 0 && decide (seq ≤ g.head.high) && a.record.seq == seq && Exec.sees e a.exec &&
    decide (a.request.validated ≤ a.exec.at_) && decide (a.exec.at_ ≤ g.head.last))
  chk (o.request a.request && o.shape a.record a.request && p.qual.admits a.record)
  chk (g.contexts.get a.request.context == some (seq, o.requestDigest a.request))
  some a

def Quota.valid (q : Quota) (gen now : Nat) : Bool :=
  q.gen == gen && q.gen != 0 && q.reqStart != 0 && q.byteStart != 0 && decide (q.reqStart ≤ now) &&
  decide (q.byteStart ≤ now) && decide (q.reqStart < q.retire) && decide (q.byteStart < q.retire) &&
  decide (q.active ≤ 1024) && decide (q.requests ≤ 10000) && decide (q.bytes ≤ 1073741824)

/-- `read::quota`: `some none` for a retired or never active scope. -/
def Gw.quota (g : Gw) (scope now : Nat) : Option (Option Quota) :=
  match g.lifecycles.get scope, g.quotas.get scope with
  | some (gen, true), some q =>
    if gen != 0 && q.valid gen now && g.due.contains ⟨q.retire, .quota scope⟩ then some (some q)
    else none
  | some (_, false), none => some none
  | _, _ => none

/-- `token_identity`. -/
def Request.identity (r : Request) : Option Identity := do
  let q ← r.quota
  chk (decide (q.streams ≤ 1024) && decide (q.rpm ≤ 10000) && decide (q.rate ≤ 1073741824) &&
    decide (q.expires ≤ q.observed + 3660) && decide (q.observed + 3660 ≤ u64Max))
  let b ← r.body
  let k ← r.key
  chk (decide (q.expires * 1000 ≤ u64Max))
  some ⟨r.provider, q.token, b, k, q.streams, q.rpm, q.rate, q.expires * 1000⟩

def Identity.scope (i : Identity) (o : Opaque) : Nat := o.scope i.provider i.token

end Iroha.Isi.SorafsMarket.Token.Gateway
