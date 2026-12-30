import Iroha.Isi.Governance.Common

/-!
# Typed governance proposals

Every `Propose*` instruction ends in the same step: derive the proposal identifier from the exact
typed content, accept an identical retained proposal without a write, otherwise store a new
`Proposed` record (`put_governance_proposal` with the fee-proposal index). Fingerprints and the
exact-JSON traversal of nested payloads are pure and abstract (`Codec`).
-/

namespace Iroha.Isi.Governance.Proposal

inductive Owner where
  | account (a : AccountId)
  | parliament
  deriving DecidableEq

/-- `ContractEmergencyHoldV1`. -/
structure Hold where
  proposal : Nat
  attempt : Nat
  incident : Nat
  expires : Nat
  deriving DecidableEq

/-- A contract subject binding and its `ContractLifecycleControlV1`. -/
structure Contract where
  /-- `validate_for(address)`, a pure check of the stored row. -/
  valid : Bool
  subject : AccountId
  owner : Owner
  pending : Option Owner
  delegated : Bool
  active : Option Nat
  revision : Nat
  hold : Option Hold
  deriving DecidableEq

/-- `ContractLifecycleGovernanceActionV1`; `rest` is content that only the fingerprint binds. -/
inductive Lifecycle where
  | activate (abiVersion abiHash rest : Nat)
  | deactivate (code rest : Nat)
  | offer (newOwner : AccountId)
  | cancelOffer
  | accept
  | retrospective (proposal attempt incident finding : Nat)
  deriving DecidableEq

/-- Kinds admitted by `GovernanceProposalRecord::storage_invariant_error`.
`other` abstracts additional ordinary table entries. Economic mandates are held
only by qualified anonymous attempts and cannot inhabit this table. -/
inductive Kind where
  | deploy (operator : AccountId) (address code abi version provenance : Nat)
  | lifecycle (operator : AccountId) (address revision : Nat) (action : Lifecycle)
  | emergencyHold (address revision code incident duration reason : Nat)
  | dataTrigger (account : AccountId) (grant : Bool)
  | runtime (operator : AccountId) (action notice proposedMs : Nat)
  | sccp (content : Nat)
  | feePolicy (operator : AccountId) (content : Nat)
  | feePayout (operator : AccountId) (content : Nat)
  | other (content : Nat)
  deriving DecidableEq

/-- `proposal_operator_v1`. -/
def Kind.operator : Kind → Option AccountId
  | .deploy a .. | .lifecycle a .. | .runtime a .. | .feePolicy a _ | .feePayout a _ => some a
  | _ => none

/-- Kinds of the validation-fee proposal index. -/
def Kind.indexed : Kind → Bool
  | .feePolicy .. | .feePayout .. => true
  | _ => false

inductive PStatus where | proposed | approved | rejected | enacted | superseded | failed
  deriving DecidableEq

/-- `GovernanceProposalRecord`. -/
structure Row where
  kind : Kind
  proposer : AccountId
  created : Nat
  status : PStatus
  deriving DecidableEq

structure Codec where
  fingerprint : Kind → Nat
  /-- `ProposalKind::first_release_exact_json_u64_invariant_error().is_none()`. -/
  jsonSafe : Kind → Bool

/-- Asset definition facts the fee proposals read. -/
structure Asset where
  global : Bool
  scale : Option Nat

/-- Heads of the validation-fee registry. -/
structure FeeRegistry where
  /-- Protected custody of the enacted conversion policy. -/
  payout : Option Nat
  /-- Version, hash and activation instant of the pricing head. -/
  pricing : Option (Nat × Nat × Nat)

/-- The SCCP projection used by direct route governance. The action kernels interpret
`tables` as the route, light-client, control and movement-policy tables. -/
structure SccpGovernanceState where
  initialized : Bool := false
  /-- Absent parameter, malformed stored parameter, or the account fixed in Global genesis. -/
  operator : Option (Option AccountId) := none
  revision : Nat → Nat := fun _ => 0
  wordUsed : Nat → Bool := fun _ => false
  tables : Nat := 0

structure State (R : Type) where
  height : Nat
  bondAmount : Nat
  citizens : AccountId → Option Nat
  proposals : Nat → Option Row
  /-- `validation_fee_proposal_index`. -/
  feeIndex : Nat × Nat → Bool
  /-- `standalone_governance_state_contains_proposal_id_v1`. -/
  standalone : Nat → Bool
  contracts : Nat → Option Contract
  instances : Nat → Option Nat
  /-- `known_selected_abi`. -/
  abiKnown : Nat → Bool
  network : Nat
  votingAsset : AssetDefId
  assets : AssetDefId → Option Asset
  /-- `validate_network_xor_asset`. -/
  xorAsset : AssetDefId → Bool
  /-- `staking_authority_lane(lane).is_some()` at the executing height: a stake-elected committee
  owns staking for the lane's data space. -/
  stakingLane : Nat → Bool
  /-- `none` when the stored registry is malformed or invalid. -/
  fees : Option (Option FeeRegistry)
  /-- Runtime lifecycle tables. -/
  runtime : R
  sccp : SccpGovernanceState := {}

variable {R : Type}

/-- `is_bonded_citizen`. -/
def bondedCitizen (s : State R) (a : AccountId) : Bool :=
  (s.citizens a).any fun q => decide (s.bondAmount ≤ q)

/-- `ensure_certificate_only_proposal_v1`. -/
def certificateOnly (c : Codec) (s : State R) (id : Nat) (r : Row) : Bool :=
  decide (c.fingerprint r.kind = id) && r.status == .proposed && decide (r.created ≤ jsonMax) &&
  c.jsonSafe r.kind && r.kind.operator.all (· == r.proposer) && !s.standalone id

def newRow (s : State R) (a : AccountId) (k : Kind) : Row := ⟨k, a, s.height, .proposed⟩

/-- The submission step. `same` is the handler's comparison with a retained proposal. -/
def submitChecks (c : Codec) (a : AccountId) (k : Kind) (same : Row → Bool) (s : State R) :
    List (Bool × Err) :=
  let id := c.fingerprint k
  match s.proposals id with
  | some r => [(same r, .alreadyExists), (certificateOnly c s id r, .policy)]
  | none => [(certificateOnly c s id (newRow s a k), .policy)]

def stored (c : Codec) (a : AccountId) (k : Kind) (s : State R) : State R :=
  { s with
    proposals := put s.proposals (c.fingerprint k) (some (newRow s a k))
    feeIndex := if k.indexed then put s.feeIndex (s.height, c.fingerprint k) true else s.feeIndex }

def submitted (c : Codec) (a : AccountId) (k : Kind) (s : State R) : State R :=
  if (s.proposals (c.fingerprint k)).isSome then s else stored c a k s

/-- A proposal handler: its own checks, a preparatory write, then the submission step. -/
def propose (c : Codec) (checks : World (State R) → List (Bool × Err)) (a : AccountId) (k : State R → Kind)
    (same : State R → Row → Bool) (pre : State R → State R) : Prog (State R) Unit :=
  writes (fun w => checks w ++ submitChecks c a (k w.fam) (same w.fam) (pre w.fam))
    (fun w => submitted c a (k w.fam) (pre w.fam))

theorem propose_ok (c : Codec) (checks : World (State R) → List (Bool × Err)) (a : AccountId)
    (k : State R → Kind) (same : State R → Row → Bool) (pre : State R → State R)
    (w w' : World (State R)) :
    (propose c checks a k same pre).run w = .ok ((), w') ↔
      ((∀ g ∈ checks w, g.1 = true) ∧
        ∀ g ∈ submitChecks c a (k w.fam) (same w.fam) (pre w.fam), g.1 = true) ∧
      w' = { w with fam := submitted c a (k w.fam) (pre w.fam) } := by
  unfold propose
  rw [writes_ok, List.forall_mem_append]

theorem propose_within (c : Codec) (checks : World (State R) → List (Bool × Err)) (a : AccountId)
    (k : State R → Kind) (same : State R → Row → Bool) (pre : State R → State R) :
    (propose c checks a k same pre).Within Effects.tables := writes_within _ _

/-! ## The register of proposals -/

/-- Every record sits under its own fingerprint, bound to its operator, and the index lists exactly
the records of the indexed kinds. -/
structure Canonical (c : Codec) (s : State R) : Prop where
  bound : ∀ id r, s.proposals id = some r → c.fingerprint r.kind = id ∧
    (∀ a, r.kind.operator = some a → a = r.proposer) ∧ r.created ≤ s.height
  index : ∀ h id, s.feeIndex (h, id) = true ↔
    ∃ r, s.proposals id = some r ∧ r.kind.indexed = true ∧ r.created = h

/-- Records are written once: nothing that a later proposal does changes an earlier record. -/
def Extends (s s' : State R) : Prop :=
  s'.height = s.height ∧ ∀ id r, s.proposals id = some r → s'.proposals id = some r

theorem submitted_extends (c : Codec) (a : AccountId) (k : Kind) (s : State R) :
    Extends s (submitted c a k s) := by
  cases h : s.proposals (c.fingerprint k) with
  | some r => simp only [submitted, h, Option.isSome_some, if_true]; exact ⟨rfl, fun _ _ h => h⟩
  | none =>
    simp only [submitted, h, Option.isSome_none, Bool.false_eq_true, if_false, stored]
    refine ⟨rfl, fun id r hr => ?_⟩
    have : id ≠ c.fingerprint k := by intro e; rw [e, h] at hr; cases hr
    simp only [put_ne _ _ this, hr]

theorem submitted_canonical {c : Codec} {a k same} {s : State R}
    (hc : ∀ g ∈ submitChecks c a k same s, g.1 = true) (hi : Canonical c s) :
    Canonical c (submitted c a k s) := by
  cases h : s.proposals (c.fingerprint k) with
  | some r => simp only [submitted, h, Option.isSome_some, if_true]; exact hi
  | none =>
    simp only [submitted, h, Option.isSome_none, Bool.false_eq_true, if_false, stored]
    simp only [submitChecks, h] at hc
    have hb := hc _ (List.mem_singleton.2 rfl)
    simp only [certificateOnly, newRow, Bool.and_eq_true, Option.all_eq_true, beq_iff_eq] at hb
    obtain ⟨⟨_, hop⟩, _⟩ := hb
    refine ⟨fun id r hr => ?_, fun h' id => ?_⟩
    · by_cases e : id = c.fingerprint k
      · subst e
        simp only [put_same, Option.some.injEq] at hr
        subst hr
        exact ⟨rfl, hop, Nat.le_refl _⟩
      · simp only [put_ne _ _ e] at hr
        exact hi.bound id r hr
    · have hx := hi.index h' id
      by_cases e : id = c.fingerprint k
      · subst e
        have hno : s.feeIndex (h', c.fingerprint k) = false := by
          cases hf : s.feeIndex (h', c.fingerprint k) with
          | false => rfl
          | true => obtain ⟨r, hr, _⟩ := hx.1 hf; rw [h] at hr; cases hr
        cases hk : k.indexed with
        | true =>
          by_cases hh : h' = s.height
          · subst hh
            simp [newRow, hk]
          · have : (h', c.fingerprint k) ≠ (s.height, c.fingerprint k) := by simp [hh]
            simp only [if_true, put_ne _ _ this, hno, put_same, Option.some.injEq,
              exists_eq_left', newRow, hk, true_and]
            simp [eq_comm, hh]
        | false =>
          simp [hno, newRow, hk]
      · have : (h', id) ≠ (s.height, c.fingerprint k) := by simp [e]
        simp only [put_ne _ _ e]
        split <;> simp only [put_ne _ _ this, hx]

end Iroha.Isi.Governance.Proposal
