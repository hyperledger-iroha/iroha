import Iroha.Isi.Privacy.WorldKeyTypes

/-! Standalone ZK elections. The production native registry has no ballot or tally relation.
Creation can stage a referendum on its overlay, but key role validation rejects it. A ballot or
tally cannot reach proof verification, a corpus append or a tally write. -/
namespace Iroha.Isi.Privacy.WorldElections
open WorldChecks WorldKeys

structure Election where
  options : UInt32
  eligibleRoot : Digest
  startMs : UInt64
  endMs : UInt64
  finalized : Bool
  tally : List Nat
  accepted : List (Digest × Digest)
  ballotKey : Option KeyId
  ballotCommitment : Option Digest
  tallyKey : Option KeyId
  tallyCommitment : Option Digest
  domainTag : String
  deriving Inhabited

inductive ReferendumStatus | proposed | open | closed deriving Inhabited
structure Referendum where
  zk : Bool
  startHeight : Nat
  endHeight : Nat
  status : ReferendumStatus
  deriving Inhabited

structure Proposal where
  fingerprint : Digest
  operator : Option AccountId
  proposer : AccountId

structure State where
  height : UInt64
  timeMs : UInt64
  minDelay : UInt64
  span : UInt64
  ballotHistoryCap : Nat
  requiredBond : Nat
  citizenBonds : AccountId → Option Nat
  elections : String → Option Election
  referenda : String → Option Referendum
  proposals : Digest → Option Proposal
  sorafsProposals : Digest → Bool
  selectedProfile : Digest
  /-- Lookup in compiled catalog, projected to the SoraFS service closure in the services descriptor.
  The outer none means absent/wrong descriptor type. -/
  serviceClosure : Digest → Option (Option Digest)
  expectedClosure : Digest
  registry : Registry

def selector (id : String) :=
  let base := fun (c : Char) => c.isAlphanum || ['-', '_', '~'].contains c
  decide (id.utf8ByteSize ≤ 128) && id.toList.head?.any base &&
    id.toList.all (fun c => base c || c == '.')

def proposalAlias (id : String) : Option Digest := do
  let t := if id.startsWith "0x" || id.startsWith "0X" then (id.drop 2).toString else id
  guard (t.utf8ByteSize == 64)
  let n ← t.toList.foldlM (fun n c => do
    let digit ← if c.isDigit then some (c.toNat - 48)
      else if 'a' ≤ c.toLower && c.toLower ≤ 'f' then some (c.toLower.toNat - 87) else none
    pure (16*n + digit)) 0
  if h : n < 2^256 then some ⟨n,h⟩ else none

def standalone (s : State) (id : String) : Checks :=
  match proposalAlias id with
  | none => []
  | some pid =>
    let srv := s.serviceClosure s.selectedProfile
    [(srv.isSome, .policy), (srv.join.all (· == s.expectedClosure), .policy),
     (!(srv.join.isSome && s.sorafsProposals pid), .policy)] ++
    match s.proposals pid with
    | none => []
    | some p => [(p.fingerprint == pid, .policy), (p.operator.all (· == p.proposer), .policy),
                 (false, .policy)]

structure CreateArgs where
  id : String
  options : UInt32
  startMs : UInt64
  endMs : UInt64
  ballotKey : KeyId
  tallyKey : KeyId
  eligibleRoot : Digest
  domainTag : String

def createChecks (a : AccountId) (x : CreateArgs) (w : World State) : Checks :=
  [(w.authz.holds a ⟨"CanManageParliament", []⟩, .unauthorized), (selector x.id, .malformed)] ++
  standalone w.fam x.id ++ [(decide (2 ≤ x.options ∧ x.options ≤ 64), .malformed),
    ((w.fam.elections x.id).isNone, .alreadyExists), (decide (x.startMs ≤ x.endMs), .policy),
    ((w.fam.referenda x.id).all Referendum.zk, .policy)]

def seed (x : CreateArgs) (s : State) : State :=
  let start := min (2^64-1) (s.height.toNat + s.minDelay.toNat)
  let finish := min (2^64-1) (start + (max 1 s.span.toNat - 1))
  {s with referenda := overwrite s.referenda x.id (some ⟨true, start, finish, .proposed⟩)}

/-- The native pair lookup tests membership in the five compiled relations.
Both reserved election labels are absent for *every* backend. -/
theorem no_voting_relation (backend : String) :
    nativePair backend "vote-ballot" = false ∧ nativePair backend "vote-tally" = false := by
  simp [nativePair, nativeCircuits, full, change]

def missingRole (s : State) (id : KeyId) : Err :=
  if (s.registry.keys id).isNone then .notFound else .closed

def create (a : AccountId) (x : CreateArgs) : Prog State Unit := do
  let w ← view
  check (createChecks a x w)
  if (w.fam.referenda x.id).isNone then setFam (seed x w.fam)
  let key ← expect (w.fam.registry.keys x.ballotKey) .notFound
  require (key.circuit == "vote-ballot" && nativePair x.ballotKey.backend "vote-ballot") .closed

theorem create_refusal (a x) (w : World State) :
    (create a x).run w = .error (firstError (createChecks a x w) (missingRole w.fam x.ballotKey)) := by
  unfold create
  rw [run_bind, run_view]
  apply run_then_error
  have h := (no_voting_relation x.ballotKey.backend).1
  cases hh : (w.fam.referenda x.id).isNone <;>
    cases hk : w.fam.registry.keys x.ballotKey <;> simp [hk, h, missingRole]

theorem create_effects (a x) : (create a x).Within Effects.tables := by
  unfold create; effects [check_within]

structure ProofRef where
  backend : String
  proofBackend : String
  keyId : KeyId
  commitment : Option Digest

def keyChecks (crypto : Crypto) (s : State) (bound : Option KeyId) (pinned : Option Digest)
    (att : ProofRef) : Checks :=
  let id := bound.getD default
  let r := s.registry.keys id
  let row := r.getD default
  let vk := row.key.getD default
  [(bound.isSome, .policy), (att.keyId == id, .policy), (r.isSome, .notFound),
   (row.activeAt s.height, .policy), (pinned.all (· == row.commitment), .policy),
   (att.commitment.all (· == row.commitment), .policy), (row.key.isSome, .notFound),
   (crypto.hashKey vk == row.commitment, .verification),
   (id.backend == att.backend && vk.backend == id.backend, .policy)]
  -- The next check is ensure_voting_circuit_role; no_voting_relation reduces its result to false.

def ballotChecks (crypto : Crypto) (a : AccountId) (id : String) (att : ProofRef) (w : World State) : Checks :=
  let s := w.fam
  let e := (s.elections id).getD default
  [(selector id, .malformed),
   (w.authz.holds a ⟨"CanSubmitGovernanceBallot", id.toList.map Char.toNat⟩, .unauthorized)] ++
  standalone s id ++ [(decide (s.requiredBond = 0) || (s.citizenBonds a).any (s.requiredBond ≤ ·), .policy),
    ((s.elections id).isSome, .notFound), (!e.finalized, .policy),
    (decide (e.accepted.length < min 1000 (max 1 s.ballotHistoryCap)), .policy),
    (decide (e.startMs ≤ s.timeMs ∧ s.timeMs ≤ e.endMs), .policy),
    (att.backend == att.proofBackend, .policy)] ++ keyChecks crypto s e.ballotKey e.ballotCommitment att

def finalizeChecks (crypto : Crypto) (a : AccountId) (id : String) (tally : List Nat)
    (att : ProofRef) (w : World State) : Checks :=
  let s := w.fam
  let e := (s.elections id).getD default
  [(w.authz.holds a ⟨"CanEnactGovernance", []⟩, .unauthorized), (selector id, .malformed)] ++
  standalone s id ++ [((s.elections id).isSome, .notFound), (!e.finalized, .policy),
    (decide (e.endMs ≤ s.timeMs), .policy),
    (decide (2 ≤ e.options ∧ e.options ≤ 64 ∧ e.tally.length = e.options.toNat), .policy),
    (decide (tally.length = e.options.toNat), .policy), (att.backend == att.proofBackend, .policy)] ++
    keyChecks crypto s e.tallyKey e.tallyCommitment att

def ballot (crypto : Crypto) (a : AccountId) (id : String) (att : ProofRef) : Prog State Unit := do
  let w ← view
  check (ballotChecks crypto a id att w)
  fail .closed

def finalize (crypto : Crypto) (a : AccountId) (id : String) (tally : List Nat) (att : ProofRef) :
    Prog State Unit := do
  let w ← view
  check (finalizeChecks crypto a id tally att w)
  fail .closed

theorem ballot_refusal (crypto a id att) (w : World State) : (ballot crypto a id att).run w =
    .error (firstError (ballotChecks crypto a id att w) .closed) := closed _ _ _
theorem finalize_refusal (crypto a id tally att) (w : World State) :
    (finalize crypto a id tally att).run w =
      .error (firstError (finalizeChecks crypto a id tally att w) .closed) := closed _ _ _
theorem ballot_effects (c a id att) : (ballot c a id att).Within Effects.none := by
  unfold ballot; effects [check_within]
theorem finalize_effects (c a id tally att) : (finalize c a id tally att).Within Effects.none := by
  unfold finalize; effects [check_within]

/-- Reachability under transactions consisting of singleton election instructions, including
their rejection. In particular no duplicate vote or new tally can be committed. -/
inductive Reachable (w : World State) : World State → Prop
  | initial : Reachable w w
  | createNext {s} (h : Reachable w s) (a x) : Reachable w (Tx.apply [create a x] s)
  | ballotNext {s} (h : Reachable w s) (c a id att) : Reachable w (Tx.apply [ballot c a id att] s)
  | tallyNext {s} (h : Reachable w s) (c a id tally att) : Reachable w (Tx.apply [finalize c a id tally att] s)

private theorem refused_singleton {p : Prog State Unit} {s : World State} {e}
    (h : p.run s = .error e) : Tx.apply [p] s = s := by
  exact Tx.fail_anywhere (pre := []) (post := []) (p := p) (m := s) rfl h

theorem reachable_eq {w s} (h : Reachable w s) : s = w := by
  induction h with
  | initial => rfl
  | createNext h a x ih => exact (refused_singleton (create_refusal _ _ _)).trans ih
  | ballotNext h c a id att ih => exact (refused_singleton (ballot_refusal _ _ _ _ _)).trans ih
  | tallyNext h c a id tally att ih => exact (refused_singleton (finalize_refusal _ _ _ _ _ _)).trans ih

isi "iroha.instruction.v1::zk::CreateElection" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for zk::CreateElection {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_valid_governance_selector_v1(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn typed_proposal_for_standalone_referendum(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_voting_circuit_role(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn voting_circuit_matches(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn circuit_id_matches(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission(",
    "crates/iroha_core_zk/src/native_pipa_r.rs::pub fn relation("]
  model := create
  refusal := [create_refusal]
  effects := [create_effects]

isi "iroha.instruction.v1::zk::SubmitBallot" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for zk::SubmitBallot {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_valid_governance_selector_v1(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn typed_proposal_for_standalone_referendum(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_voting_circuit_role(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn voting_circuit_matches(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn circuit_id_matches(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_exact_governance_ballot_permission(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_citizen_for_ballot(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn resolve_ballot_vk(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_qualified_standalone_zk_relation_v1(",
    "crates/iroha_core_zk/src/native_pipa_r.rs::pub fn relation("]
  model := ballot
  refusal := [ballot_refusal]
  effects := [ballot_effects]

isi "iroha.instruction.v1::zk::FinalizeElection" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for zk::FinalizeElection {",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_valid_governance_selector_v1(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn typed_proposal_for_standalone_referendum(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_voting_circuit_role(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn voting_circuit_matches(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn circuit_id_matches(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn has_exact_permission(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn resolve_tally_vk(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn ensure_qualified_standalone_zk_relation_v1(",
    "crates/iroha_core_zk/src/native_pipa_r.rs::pub fn relation("]
  model := finalize
  refusal := [finalize_refusal]
  effects := [finalize_effects]

end Iroha.Isi.Privacy.WorldElections
