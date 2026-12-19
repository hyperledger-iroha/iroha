import Iroha.Isi.Finance.OracleTypes

/-! Governance certificate evidence read by the validation fee registry. -/
namespace Iroha.Isi.Finance.Oracle.Fee

inductive Body where
  | rules | agenda | interest | review | coordination | mpc | fma | oversight | policy | confirmation
  deriving DecidableEq
def Body.rank : Body → Nat
  | .rules => 0 | .agenda => 1 | .interest => 2 | .review => 3 | .coordination => 4
  | .mpc => 5 | .fma => 6 | .oversight => 7 | .policy => 8 | .confirmation => 9
inductive Tier where
  | routine | standard | constitutional | emergency
  deriving DecidableEq
structure Request where
  id : Digest
  attempt : Digest
  election : Digest
  role : Body
  candidates : Digest
  count : UInt32
  seats : UInt32
  height : UInt64
  pulse : UInt64
  beacon : Digest
  deriving DecidableEq
structure Finding where
  root : Digest
  quorum : UInt32
  count : UInt32
  endorsements : List Digest
  deriving DecidableEq
structure Tally where
  seats : UInt32
  accepted : UInt32
  aye : UInt32
  nay : UInt32
  abstain : UInt32
  deriving DecidableEq
inductive Outcome where
  | approved | rejected | noQuorum | noResult
  deriving DecidableEq
structure Ballot where
  id : Digest
  seq : UInt32
  tle : Digest
  tleKey : Digest
  registration : Digest
  dropout : Digest
  survivors : Digest
  corpus : Digest
  noRecovery : Digest
  commitments : Digest
  beacon : Digest
  registeredAt : UInt64
  registrationClose : UInt64
  freeze : UInt64
  commitmentClose : UInt64
  closedAt : UInt64
  frozenAt : UInt64
  commitmentsClosed : UInt64
  retries : UInt32
  entries : UInt32
  release : UInt64
  deadline : UInt64
  pulse : Digest
  openingAt : UInt64
  opening : Digest
  tally : Tally
  outcome : Outcome
  deriving DecidableEq
structure BodyBinding where
  id : Digest
  election : Digest
  seq : UInt32
  requestId : Digest
  request : Request
  role : Body
  seats : UInt32
  beacon : Digest
  pulse : Digest
  roster : Digest
  assignments : Digest
  result : Digest
  height : UInt64
  finding : Option Finding
  ballot : Option Ballot
  deriving DecidableEq
structure Cert where
  proposal : Digest
  effect : Digest
  subject : Digest
  /-- Present head retains revision and immutable head root. -/
  head : Option (UInt64 × Digest)
  attempt : Digest
  seq : UInt32
  risk : Tier
  version : UInt64
  certifiedAt : UInt64
  height : UInt64
  bodies : List BodyBinding
  deriving DecidableEq
structure CertificateHashes where
  attemptId : Digest → UInt32 → Digest
  requestId : Request → Digest
  electionId : Digest → Body → UInt32 → Digest
  bodyId : Digest → Digest → Digest
  ballotId : Digest → UInt32 → Digest
  tleId : Digest → Digest → Digest → UInt64 → Digest
  endorsementRoot : Digest → Digest → Digest → List Digest → Digest
  resultRoot : Digest → Digest → Digest → Digest → Tally → Outcome → UInt64 → Digest

end Iroha.Isi.Finance.Oracle.Fee
