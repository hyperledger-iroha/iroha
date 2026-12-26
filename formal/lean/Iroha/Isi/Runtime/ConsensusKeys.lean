import Iroha.Isi.Runtime.Common

/-! Tables and checks of the consensus-key lifecycle and of the peer registrations that write it.
Public keys are canonical naturals; algorithm parsing, proof-of-possession verification and the
hash-derived committee identifier are parameters. Peer events and telemetry have no table effect. -/

namespace Iroha.Isi.Runtime.ConsensusKeys

inductive Role | validator | committee | endorsement deriving DecidableEq
inductive Status | pending | active | retiring | disabled deriving DecidableEq
inductive Algorithm | blsNormal | mlDsa | blsSmall | other (tag : Nat) deriving DecidableEq

structure KeyId where
  role : Role
  name : Nat
  deriving DecidableEq

abbrev Pop := List UInt8

structure Key where
  id : KeyId
  pub : Nat
  pop : Option Pop
  activation : Nat
  expiry : Option Nat
  replaces : Option KeyId
  status : Status
  deriving DecidableEq

/-- One `public_lane_validators` record. -/
structure Validator where
  peer : Nat
  activation : Nat
  deactivation : Option Nat

structure State where
  height : Nat
  /-- `block_hashes.is_empty()`. -/
  noHistory : Bool
  lead : Nat
  overlap : Nat
  allowed : List Algorithm
  batchCap : Nat
  validators : List Validator
  peers : List Nat
  keys : KeyId → Option Key
  byPk : Nat → Option (List KeyId)

structure Crypto where
  algorithm : Nat → Option Algorithm
  popConsensus : Nat → Pop → Bool
  popSmall : Nat → Pop → Bool
  committeeId : Nat → KeyId
  validatorId : Nat → KeyId

def manage : Perm := ⟨"CanManageConsensusKeys", []⟩

def ids (s : State) (p : Nat) : List KeyId := (s.byPk p).getD []

/-- Proof-of-possession rule of one algorithm. -/
def popOk (c : Crypto) (k : Key) : Bool :=
  match c.algorithm k.pub with
  | some .blsNormal | some .mlDsa => k.pop.any (c.popConsensus k.pub)
  | some .blsSmall => k.pop.any (c.popSmall k.pub)
  | some (.other _) => k.pop.isNone
  | none => false

/-- `validate_consensus_key_record`. -/
def validity (c : Crypto) (s : State) (k : Key) (expected : Option KeyId) (fast : Bool) : Guards :=
  [(decide (s.height ≤ k.activation), .policy),
   (decide (satAdd s.height s.lead ≤ k.activation) || (fast && k.activation == s.height), .policy),
   (k.expiry.all (fun e => decide (k.activation < e)), .policy),
   (k.replaces == expected, .policy),
   ((c.algorithm k.pub).isSome, .malformed),
   ((c.algorithm k.pub).any s.allowed.contains, .policy),
   (popOk c k, .verification),
   (k.status != .disabled, .policy)]

/-- Status the handlers assign from the activation height. -/
def scheduled (s : State) (k : Key) : Key :=
  { k with status := if s.height < k.activation then .pending else .active }

/-- `upsert_consensus_key`. -/
def upsert (s : State) (k : Key) : State :=
  { s with
    keys := put s.keys k.id (some k)
    byPk := if (ids s k.pub).contains k.id then s.byPk
            else put s.byPk k.pub (some (ids s k.pub ++ [k.id])) }

/-- `ensure_consensus_key_not_bound_to_retained_validator` finds a retained validator. -/
def bound (s : State) (pub : Nat) : Bool :=
  s.validators.any fun v =>
    v.peer == pub && v.deactivation.all (fun d => decide (d < v.activation) || decide (s.height < d))

/-- `ConsensusKeyRecord::is_live_at` with `grace = max overlap expiry_grace`. -/
def live (k : Key) (height grace : Nat) : Bool :=
  k.status != .disabled && decide (k.activation ≤ height) &&
    k.expiry.all (fun e => decide (height < satAdd e grace))

/-- A live record of some identifier for this public key: what peer admission and block
verification ask for. -/
def PubLive (s : State) (pub height grace : Nat) : Prop :=
  ∃ id k, s.keys id = some k ∧ id ∈ ids s pub ∧ k.pub = pub ∧ live k height grace = true

/-! ## Facts about the index and the validity checks -/

theorem mem_ids_upsert_self (s : State) (k : Key) : k.id ∈ ids (upsert s k) k.pub := by
  unfold ids upsert
  by_cases h : k.id ∈ (s.byPk k.pub).getD []
  · simp [ids, h]
  · simp [ids, h]

theorem mem_ids_upsert {s : State} {k : Key} {i : KeyId} {p : Nat} (h : i ∈ ids s p) :
    i ∈ ids (upsert s k) p := by
  unfold ids upsert at *
  by_cases c : k.id ∈ (s.byPk k.pub).getD []
  · simpa [ids, c] using h
  · by_cases e : p = k.pub
    · subst e; simp [ids, c]; exact Or.inl h
    · simpa [ids, List.contains_iff_mem, c, put, e] using h

theorem upsert_keys_self (s : State) (k : Key) : (upsert s k).keys k.id = some k := by simp [upsert]

theorem upsert_keys_ne {s : State} {k : Key} {i : KeyId} (h : i ≠ k.id) :
    (upsert s k).keys i = s.keys i := by simp [upsert, put, h]

/-- The checked window: activation is not in the past and respects the lead, except that the
genesis block may activate a key at its own height. -/
theorem validity_window {c s k e fast} (h : ∀ g ∈ validity c s k e fast, g.1 = true) :
    s.height ≤ k.activation ∧
      (satAdd s.height s.lead ≤ k.activation ∨ (fast = true ∧ k.activation = s.height)) ∧
      (∀ x, k.expiry = some x → k.activation < x) ∧ popOk c k = true := by
  simp only [validity, List.mem_cons, List.not_mem_nil, or_false, forall_eq_or_imp, forall_eq,
    decide_eq_true_eq, Bool.or_eq_true, Bool.and_eq_true, beq_iff_eq] at h
  refine ⟨h.1, h.2.1, ?_, h.2.2.2.2.2.2.1⟩
  intro x hx
  simpa [hx] using h.2.2.1

theorem popOk_scheduled (c : Crypto) (s : State) (k : Key) : popOk c (scheduled s k) = popOk c k := rfl

end Iroha.Isi.Runtime.ConsensusKeys
