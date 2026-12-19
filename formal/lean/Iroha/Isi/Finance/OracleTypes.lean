import Iroha.Core.Catalog

/-! State shared by the oracle feed, governance, price attestation and social-binding models.
Identifiers of fixed-length hashes denote their little-endian byte strings. The public-key,
signature, hash and JSON decoding operations are parameters of the corresponding programs. -/

namespace Iroha.Isi.Finance.Oracle

abbrev Digest := Fin (2^256)
abbrev Pos64 := { n : UInt64 // 0 < n }
abbrev Table (α β : Type) := α → Option β

def put [DecidableEq α] (t : Table α β) (k : α) (v : Option β) : Table α β :=
  fun j => if j = k then v else t j

@[simp] theorem put_self [DecidableEq α] (t : Table α β) (k : α) (v : Option β) :
    put t k v k = v := by simp [put]

inductive Rule where
  | medianMad (k : UInt16)
  | percentile (p : UInt16)
  deriving DecidableEq
inductive Outliers where
  | mad (k : UInt16)
  | absolute (delta : Int)
  deriving DecidableEq
inductive Risk where
  | low | medium | high
  deriving DecidableEq

structure Feed where
  id : String
  version : UInt32
  providers : List AccountId
  connector : String
  connectorVersion : UInt32
  cadence : Pos64
  rule : Rule
  outliers : Outliers
  minSigners : UInt16
  committee : UInt16
  risk : Risk
  maxObservers : UInt16
  maxValueLen : UInt16
  maxErrorRateBps : UInt16
  disputeWindow : Pos64
  replayWindow : Pos64
  deriving DecidableEq

inductive Stage where
  | intake | rules | cop | technical | jury | enact
  deriving DecidableEq, Repr

def Stage.next : Stage → Option Stage
  | .intake => some .rules | .rules => some .cop | .cop => some .technical
  | .technical => some .jury | .jury => some .enact | .enact => none

def Stage.number : Stage → Nat
  | .intake => 0 | .rules => 1 | .cop => 2 | .technical => 3 | .jury => 4 | .enact => 5

inductive StageFailure where
  | deadline | rejected | evidence | rollback (reason : String)
  deriving DecidableEq
inductive ChangeStatus where
  | pending | enacted (atHeight : UInt64) | failed (stage : Stage) (why : StageFailure) (atHeight : UInt64)
  deriving DecidableEq

structure StageRecord where
  stage : Stage
  approvals : List AccountId := []
  rejections : List AccountId := []
  evidence : List Digest := []
  started : Option UInt64 := none
  deadline : Option UInt64 := none
  completed : Option UInt64 := none
  failure : Option StageFailure := none
  deriving DecidableEq

structure Proposal where
  id : Digest
  feed : Feed
  risk : Risk
  payloadHash : Digest
  proposer : AccountId
  created : UInt64
  evidence : List (Stage × Digest × Option String) := []
  stages : List StageRecord
  status : ChangeStatus := .pending
  deriving DecidableEq

structure Value where
  mantissa : Int
  scale : UInt32
  deriving DecidableEq, Inhabited
structure Entry where
  provider : AccountId
  observationHash : Digest
  value : Value
  outlier : Bool
  deriving DecidableEq
inductive ErrorCode where
  | unavailable | auth | timeout | missing | other (code : UInt16)
  deriving DecidableEq
inductive Outcome where
  | success (value : Value) (entries : List Entry)
  | error (code : ErrorCode)
  deriving DecidableEq
structure History where
  feed : String
  version : UInt32
  slot : UInt64
  request : Digest
  outcome : Outcome
  recorded : UInt64
  evidence : List Digest
  deriving DecidableEq

inductive BindingStatus where
  | following | missing | denied
  deriving DecidableEq
structure Binding where
  pepper : String
  digest : Digest
  uaid : Digest
  status : BindingStatus
  tweet : Option String
  challenge : Option Digest
  expires : UInt64
  observed : UInt64
  request : Digest
  slot : UInt64
  version : UInt32
  deriving DecidableEq
structure BindingRecord where
  feed : String
  provider : AccountId
  binding : Binding
  recorded : UInt64
  deriving DecidableEq
structure Source where
  feed : String
  slot : UInt64
  request : Digest
  field : String
  deriving DecidableEq
structure Attestation where
  domain : UInt32
  subject : UInt64
  slot : UInt64
  flags : UInt32
  hash : UInt64
  sources : List Source
  provider : AccountId
  scheme : UInt32
  publicKey : List UInt8
  payload : List UInt8
  signature : List UInt8
  deriving DecidableEq
structure Governance where
  sla : Stage → UInt64
  intake : Pos64
  rules : Pos64
  technical : Pos64
  cop : Risk → Pos64
  jury : Risk → Pos64
structure BindingConfig where
  feed : String
  pepper : String
  minTTL : UInt64
  maxTTL : UInt64
  spacing : UInt64

structure State where
  feeds : Table String Feed
  history : Table String (List History)
  depth : Pos64
  now : UInt64
  height : UInt64
  governance : Governance
  changes : Table Digest Proposal
  bindingConfig : BindingConfig
  bindings : Table Digest BindingRecord
  byUaid : Table Digest (List Digest)
  attestations : Table (UInt32 × UInt64) (List Attestation)

/-- Append to a vector only when the value is absent, preserving insertion order. -/
def appendUnique [DecidableEq α] (xs : List α) (x : α) : List α :=
  if x ∈ xs then xs else xs ++ [x]

theorem appendUnique_nodup [DecidableEq α] {xs : List α} (x : α) (h : xs.Nodup) :
    (appendUnique xs x).Nodup := by
  unfold appendUnique
  split
  · exact h
  · simp [List.nodup_append, h]
    exact fun a ha e => ‹x ∉ xs› (e ▸ ha)

/-- The registration checks short-circuit in handler order. -/
def validFeed (s : State) (f : Feed) : Bool :=
  decide f.providers.Nodup && !f.providers.isEmpty && (f.minSigners != 0) && (f.committee != 0) &&
  (f.providers.length ≤ f.maxObservers.toNat) && (f.committee ≤ f.maxObservers) &&
  (f.committee.toNat ≤ f.providers.length) && (f.minSigners ≤ f.committee) &&
  (f.maxErrorRateBps ≤ 10000) && (f.replayWindow.val ≤ s.depth.val) &&
  (s.feeds f.id).all (fun old => old.version < f.version)

def storeFeed (s : State) (f : Feed) : State := { s with feeds := put s.feeds f.id (some f) }

def Register.exec (a : AccountId) (f : Feed) : Prog State Unit := do
  requirePerm a ⟨"CanRegisterOracleFeed", []⟩
  let w ← view
  require (validFeed w.fam f) .policy
  setFam (storeFeed w.fam f)

theorem Register.ok_iff (a : AccountId) (f : Feed) (w w' : World State) :
    (Register.exec a f).run w = .ok ((), w') ↔ w.authz.holds a ⟨"CanRegisterOracleFeed", []⟩ ∧
    validFeed w.fam f ∧ w' = {w with fam := storeFeed w.fam f} := by isi_ok [Register.exec]
theorem Register.authority {a f w w'} (h : (Register.exec a f).run w = .ok ((), w')) :
    w.authz.holds a ⟨"CanRegisterOracleFeed", []⟩ := ((ok_iff ..).1 h).1
theorem Register.within (a f) : (Register.exec a f).Within Effects.tables := by unfold Register.exec; effects
theorem Register.version {a f w w'} (h : (Register.exec a f).run w = .ok ((), w')) {prev}
    (old : w.fam.feeds f.id = some prev) :
    prev.version < f.version ∧ w'.fam.feeds f.id = some f := by
  obtain ⟨_, hv, rfl⟩ := (ok_iff ..).1 h
  simp only [validFeed, Bool.and_eq_true, old, Option.all_some, decide_eq_true_eq] at hv
  exact ⟨hv.2, by simp [storeFeed]⟩

isi "iroha.instruction.v1::oracle::RegisterOracleFeed" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/oracle.rs::impl Execute for RegisterOracleFeed",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn validate_feed_registration(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn require_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission(",
           "crates/iroha_core/src/smartcontracts/isi/oracle.rs::fn has_permission_in_set("]
  model := Register.exec
  characterization := [Register.ok_iff]
  effects := [Register.within]
  authority := [Register.authority]
  invariant := [Register.version]

end Iroha.Isi.Finance.Oracle
