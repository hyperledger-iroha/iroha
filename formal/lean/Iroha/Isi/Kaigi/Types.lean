import Iroha.Isi.Game.Basic

/-! Kaigi records. Scalars, HPKE descriptors and byte lengths are naturals; the roster root and the
JSON size are fixed functions of the record. Account order is the order of identifiers. -/

namespace Iroha.Isi.Kaigi
export Iroha.Isi.Game (u64Max u32Max put put_at put_other Guards checkAll Passed passed_cons
  passed_nil passed_append checkAll_ok checkAll_within)

def maxParticipants : Nat := 4096
def maxNullifiers : Nat := 8194
def maxUsage : Nat := 4096
def maxRecordJson : Nat := 1048576
def maxRelays : Nat := 500
def maxAllowed : Nat := 500
def reservedBytes : Nat := 256

structure CallId where
  domain : Nat
  name : Nat
  deriving DecidableEq, Repr

structure Hop where
  relay : AccountId
  key : Nat
  weight : Nat
  deriving DecidableEq, Repr

structure Manifest where
  hops : List Hop
  expiry : Nat
  deriving DecidableEq, Repr

/-- `KaigiPrivateParticipationV1`. -/
structure Seat where
  account : AccountId
  sequence : Nat
  active : Option Nat
  deriving DecidableEq, Repr

structure Record where
  id : CallId
  host : AccountId
  billing : Option AccountId
  limit : Option Nat
  isPrivate : Bool
  manifest : Option Manifest
  hostCommitment : Option Nat
  root : Nat
  roster : List Nat
  seats : List Seat
  nullifiers : List Nat
  usage : List Nat
  ended : Bool
  createdAt : Nat
  endedAt : Option Nat
  duration : Nat
  gas : Nat
  segments : Nat
  participants : List AccountId
  /-- Accounts with participant metadata apart from admission decisions. -/
  noted : List AccountId
  /-- Title, description, metadata and schedule. -/
  rest : Nat
  authenticated : Bool
  /-- One-use pending invitations for authenticated rooms, bans for public ones. -/
  admission : List AccountId
  /-- Other entries sharing the host's bounded admission map. -/
  hostOtherEntries : Nat
  rate : Nat
  deriving DecidableEq, Repr

/-- An active call can be closed without a host after 24 hours of ledger time. -/
def callExpiry (r : Record) : Nat := min u64Max (r.createdAt + 86400000)

def relayLeaseMs : Nat := 3600000

/-- The descriptor and its protected operator lease in the same domain. -/
structure Relay where
  key : Nat
  bandwidth : Nat
  leaseExpiry : Nat
  deriving DecidableEq, Repr

structure Feedback where
  call : CallId
  reporter : AccountId
  status : Nat
  at_ : Nat
  notes : Nat
  deriving DecidableEq, Repr

/-- One entry of the account-dependency index. -/
inductive Dep where
  | registration (domain : Nat) (relay : AccountId)
  | feedback (domain : Nat) (relay : AccountId)
  | call (id : CallId)
  /-- `KAIGI_DEPENDENCY_TYPED_CALL`: a call in the typed tables of `iroha.kaigi.sessions.v1`. -/
  | typed (id : CallId)
  deriving DecidableEq, Repr

/-- What the relay guard reads of a typed call. -/
structure TypedUse where
  /-- `session::rows::depends_on`. -/
  needs : AccountId → Bool
  /-- Expiry of the stored route and the relays on it. -/
  route : Option (Nat × List AccountId)

/-- Canonical public context of one private authorization. -/
inductive Action where
  | create | join | leave | finish
  deriving DecidableEq, Repr

structure AuthContext where
  network : Nat
  call : CallId
  host : AccountId
  subject : AccountId
  sequence : Nat
  action : Action
  root : Nat
  deriving DecidableEq, Repr

structure ProofBytes where
  id : Nat
  length : Nat
  deriving DecidableEq, Repr

/-- The four optional privacy artifacts of an instruction. -/
structure Artifacts where
  commitment : Option Nat
  nullifier : Option Nat
  root : Option Nat
  proof : Option ProofBytes
  deriving DecidableEq, Repr

def Artifacts.empty (a : Artifacts) : Bool :=
  a.commitment.isNone && a.nullifier.isNone && a.root.isNone && a.proof.isNone

structure Pure where
  /-- `compute_roster_root`. -/
  rosterRoot : List Nat → Nat
  /-- Canonical JSON length of a stored record, registration and feedback. -/
  size : Record → Nat
  /-- Byte length of a quoted account literal in the canonical JSON. -/
  literalBytes : AccountId → Nat
  relaySize : AccountId → Relay → Nat
  feedbackSize : AccountId → Feedback → Nat
  /-- The HPKE descriptor has a known suite and its exact length. -/
  keyOk : Nat → Bool
  /-- The subject-local precondition digest, absent for join and live for leave. -/
  participantRoot : Nat → CallId → AccountId → AccountId → Nat → Option Nat → Nat
  /-- Full verification of an authorization or usage proof against its ledger context. -/
  verifyAuth : ProofBytes → AuthContext → Nat → Nat → Bool
  verifyUsage : ProofBytes → CallId → AccountId → Nat → Nat → Nat → Nat → Nat → Nat → Bool

def Manifest.valid (p : Pure) (m : Manifest) : Bool :=
  decide (3 ≤ m.hops.length ∧ m.hops.length ≤ 8) &&
  m.hops.all (fun h => p.keyOk h.key && h.weight != 0) && decide (m.hops.map (·.relay)).Nodup

def Record.capacity (r : Record) : Nat := r.limit.getD maxParticipants

def Record.hostEntries (r : Record) : Nat := r.hostOtherEntries + r.admission.length

def Record.liveSeats (r : Record) : Nat := r.participants.length + r.roster.length

/-- In active public rooms every live seat needs space for a future ban. -/
def Record.evictionSlots (r : Record) : Nat :=
  if r.ended || r.authenticated then 0 else r.liveSeats

def Record.admissionOk (r : Record) : Bool :=
  decide (r.hostEntries + r.evictionSlots ≤ maxParticipants)

/-- Replacing any number of public seats with bans preserves the slot bound. -/
theorem Record.roomForBans (r : Record) (ok : r.admissionOk = true)
    (active : r.ended = false) (pub : r.authenticated = false) (k : Nat) (hk : k ≤ r.liveSeats) :
    r.hostEntries + k + (r.liveSeats - k) ≤ maxParticipants := by
  simp [admissionOk, evictionSlots, active, pub] at ok
  omega

/-- Sort key of accounts. -/
def ordered (xs : List AccountId) : Bool := decide (xs.Pairwise fun a b => a.id < b.id)

def insertAccount (a : AccountId) : List AccountId → List AccountId
  | [] => [a]
  | x :: xs => if a.id < x.id then a :: x :: xs else if a = x then x :: xs else x :: insertAccount a xs

/-- Live commitments of the private ledger. -/
def liveCommitments (ss : List Seat) : List Nat := ss.filterMap (·.active)

/-- `KaigiPrivateParticipationLedgerV1::validate`. -/
def seatsValid (ss : List Seat) : Bool :=
  decide (ss.length ≤ maxParticipants) &&
  ss.all (fun s => s.sequence != 0 && !(s.sequence == u64Max && s.active.isSome)) &&
  ordered (ss.map (·.account)) && decide (liveCommitments ss).Nodup

/-- `validate_kaigi_record_v1`. -/
def Record.valid (p : Pure) (r : Record) : Bool :=
  r.admissionOk && decide r.admission.Nodup &&
  r.limit.all (fun n => n != 0 && decide (n ≤ maxParticipants)) &&
  decide (r.participants.length ≤ r.capacity) && ordered r.participants &&
  !r.participants.contains r.host && r.billing.all (· == r.host) &&
  decide (r.roster.length ≤ r.capacity) && decide r.roster.Nodup &&
  decide (r.nullifiers.length ≤ maxNullifiers) && decide r.nullifiers.Nodup &&
  decide (r.usage.length ≤ maxUsage) && decide r.usage.Nodup &&
  r.root == p.rosterRoot r.roster &&
  r.manifest.all (fun m => decide (r.createdAt < m.expiry ∧ m.expiry ≤ callExpiry r)) &&
  (match r.ended, r.endedAt with
    | false, none => true
    | true, some t => decide (r.createdAt ≤ t ∧ t ≤ callExpiry r ∧ r.duration ≤ t - r.createdAt)
    | _, _ => false) &&
  (if r.isPrivate then
    r.hostCommitment.any (fun c => !r.roster.contains c) && !r.nullifiers.isEmpty &&
    !r.seats.any (fun s => s.account == r.host) && seatsValid r.seats &&
    (r.roster.all (liveCommitments r.seats).contains &&
      r.roster.length == (liveCommitments r.seats).length) &&
    (r.ended || decide (r.nullifiers.length + r.roster.length + 1 ≤ maxNullifiers)) &&
    r.participants.isEmpty
  else r.hostCommitment.isNone && r.roster.isEmpty && r.nullifiers.isEmpty && r.usage.isEmpty &&
    r.seats.isEmpty) &&
  decide (r.noted.length ≤ r.capacity + 1) &&
  r.noted.all (fun a => a == r.host || r.participants.contains a) &&
  (!r.isPrivate || r.segments == r.usage.length) &&
  decide (r.duration ≤ 86400000 ∧ r.gas = (r.duration * r.rate + 59999) / 60000 ∧
    r.segments ≤ r.duration ∧ (r.segments = 0 → r.duration = 0))

/-- `active_call_dependency_accounts`. -/
def Record.dependents (r : Record) : List AccountId :=
  if r.ended then [] else
    [r.host] ++ r.participants ++ r.seats.map (·.account) ++
      (r.manifest.elim [] fun m => m.hops.map (·.relay))

end Iroha.Isi.Kaigi
