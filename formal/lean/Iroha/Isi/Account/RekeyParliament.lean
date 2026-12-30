import Iroha.Isi.Account.EconomicRetention

/-! Parliament's account-reference and retry-history checks in multisig/parliament_rekey.rs.
This projection supplies necessary checks for a rekey. The Rust consumer also runs the
complete Parliament reducer validator on every retained attempt before accepting it.
The reducer's ballot, election, certification, and lifecycle checks are outside this projection. -/
namespace Iroha.Isi.Account.Rekey.Parliament

inductive Kind where
  | unbound
  | deploy (operator : AccountId)
  | runtime (operator : AccountId)
  | fees (operator treasury reward : AccountId)
  | payout (operator treasury vault reward : AccountId) (providers : List AccountId)
  | economic (operator : AccountId) (disclosures : List AccountId)
  | contract (operator : AccountId) (ownershipOfferee : Option AccountId)

def Kind.operator : Kind → Option AccountId
  | .unbound => none
  | .deploy a | .runtime a | .fees a .. | .payout a .. | .contract a _ | .economic a _ => some a

def Kind.references (k : Kind) (a : AccountId) : Bool :=
  k.operator == some a || match k with
  | .fees _ t r => a == t || a == r
  | .payout _ t v r ps => a == t || a == v || a == r || ps.contains a
  | .economic _ disclosures => disclosures.contains a
  | .contract _ offeree => offeree == some a
  | _ => false

inductive Status where
  | rejected | superseded | executionFailed | other
  deriving DecidableEq

def Status.terminal (t : Status) : Bool := t != .other

inductive Body where
  | rules | agenda | interest | review | coordination | mpc | fma | oversight | policy | confirmation
  deriving DecidableEq

abbrev Requirement := Body × Bool -- true denotes a hidden binding ballot

def Kind.baseRisk : Kind → Nat
  | .deploy _ | .contract .. => 1
  | _ => 2

def Kind.requirements (k : Kind) : List Requirement :=
  let shared : List Body := [.rules,.agenda,.interest,.review]
  let middle : List Body := match k with
    | .deploy _ | .contract .. => []
    | .fees .. | .payout .. | .economic .. => [.coordination,.mpc,.fma]
    | _ => [.coordination]
  (shared ++ middle ++ [Body.oversight,Body.policy]).map fun b => (b,b == Body.policy)

structure Proposal where
  kind : Kind
  proposer : AccountId
  status : Status
  /-- Fingerprint and hashes of full typed proposal preimages. -/
  fingerprint : Nat
  effect : Nat
  subject : Option Nat

structure Attempt where
  id : Nat
  seq : UInt32
  content : Nat
  effect : Nat
  subject : Nat
  policyVersion : UInt64
  /-- Ordinal of the four closed RiskTierV1 constructors. -/
  risk : Fin 4
  required : List Requirement
  status : Status
  before : UInt32
  electionSlots : List (Nat × UInt64)
  capacitySlots : List (Nat × UInt64)
  ballotSequences : List UInt32

def Attempt.used (t : Attempt) : Option Nat := do
  let simultaneous := (t.electionSlots ++ t.capacitySlots).eraseDups.length
  let baseline := if t.seq == 0 && simultaneous > 0 then 1 else 0
  let ballots := (t.ballotSequences.filter (· > 0)).length
  let cumulative := t.before.toNat + (simultaneous - baseline) + ballots
  if simultaneous ≥ 2^32 || ballots ≥ 2^32 || cumulative > 16 then none else some cumulative

def Attempt.binds (t : Attempt) (p : Proposal) : Bool :=
  let base := if t.required.getLast?.any (·.1 == .confirmation) then t.required.dropLast else t.required
  t.content == p.fingerprint && t.policyVersion == 1 && t.effect == p.effect &&
    p.subject == some t.subject && p.kind.baseRisk ≤ t.risk.val && base == p.kind.requirements

def lineage (id : Option Nat) (seq previous : Nat) : List Attempt → Bool
  | [] => true
  | t :: ts =>
    (id.getD t.content == t.content && t.before.toNat == previous && t.seq.toNat == seq &&
      (t.seq == 0 || previous < 16)) &&
      t.used.any (fun used => lineage (some t.content) (seq+1) used ts)

structure State where
  /-- bond_retaining_attempt_count in ParliamentMemberReferenceCountsV1. -/
  memberCounts : AccountId → Option UInt64
  /-- `parliament_anonymous_tables::retains_citizenship_bond` on the same transaction.
  This projection assumes the bounded due-index lookup and each attempt's check of live
  candidate snapshots, singleton capacity evidence and sealed assignments. -/
  anonymousRetained : AccountId → Bool
  economic : EconomicRetention.State
  proposals : List (Nat × Proposal)
  attempts : Nat → Option Attempt
  /-- GovernanceAttemptId hash of (ProposalContentId, sequence). -/
  derive : Nat → Nat → Nat

def attemptKeys (s : State) (key : Nat) : List (Nat × Attempt) :=
  (List.range 17).filterMap fun seq =>
    let id := s.derive key seq
    (s.attempts id).map (fun t => (id,t))

def retries (s : State) (key : Nat) (p : Proposal) : Bool := Id.run do
  unless p.fingerprint == key && p.kind.operator == some p.proposer do return false
  let attempts := attemptKeys s key
  let some (_,last) := attempts.getLast? | return false
  unless last.used == some 16 && last.status == p.status && p.status.terminal do return false
  let ordered := (attempts.map Prod.snd).mergeSort (fun a b => a.seq ≤ b.seq)
  unless lineage none 0 0 ordered do return false
  return attempts.zipIdx.all fun ((id,t),idx) =>
    id == t.id && t.seq.toNat == idx && t.binds p &&
      (idx+1 == attempts.length || t.status.terminal)

def clear (s : State) (old : AccountId) : Bool :=
  (s.memberCounts old).getD 0 == 0 && !s.anonymousRetained old &&
  !(EconomicRetention.retained s.economic old) && s.proposals.all fun (id,p) =>
    p.kind.operator.isNone || (p.proposer != old && !p.kind.references old) ||
      (p.status.terminal && retries s id p)

theorem retained_member_blocks (s : State) (old : AccountId) (n : UInt64)
    (h : s.memberCounts old = some n) (hn : n ≠ 0) : clear s old = false := by
  simp [clear,h,hn]

/-- An anonymous bond obligation alone prevents rekey, independently of the proposal history. -/
theorem anonymous_retained_member_blocks (s : State) (old : AccountId)
    (h : s.anonymousRetained old = true) : clear s old = false := by
  simp [clear,h]

theorem economic_obligation_blocks (s : State) (old : AccountId)
    (h : EconomicRetention.retained s.economic old = true) : clear s old = false := by
  simp [clear,h]

theorem live_bound_proposal_blocks {s : State} {old : AccountId} {k : Nat} {p : Proposal}
    (mem : (k,p) ∈ s.proposals) (bound : p.kind.operator.isNone = false)
    (involves : p.proposer = old ∨ p.kind.references old = true) (live : p.status = .other) :
    clear s old = false := by
  simp only [clear,Bool.and_eq_false_imp]
  intro _
  apply List.all_eq_false.mpr
  refine ⟨(k,p),mem,?_⟩
  rcases involves with h | h <;> simp [bound,h,live,Status.terminal]

theorem next_attempt_requires_unused_budget (t : Attempt) (ts : List Attempt)
    (q : Option Nat) (n : Nat) (hne : t.seq ≠ 0) :
    lineage q n 16 (t::ts) = false := by
  simp [lineage,hne]

end Iroha.Isi.Account.Rekey.Parliament
