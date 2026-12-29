import Iroha.Core.Catalog

/-! Peer membership and the consensus-key lifecycle. Peer IDs denote canonical public keys.
Key IDs are indexed by their rank in Rust's total order. Hash derivation and BLS verification are
parameters. Peer events and rejection telemetry carry no table effect. -/

namespace Iroha.Isi.Registry.Peer

abbrev PeerId := Nat
abbrev KeyId := Nat
abbrev Pop := List UInt8

inductive Status where
  | pending | active | disabled
  deriving DecidableEq

structure Key where
  id : KeyId
  peer : PeerId
  pop : Option Pop
  activation : UInt64
  expiry : Option UInt64
  replaces : Option KeyId
  status : Status
  deriving DecidableEq

structure ValidatorRow where
  keyLane : Nat
  keyAccount : AccountId
  lane : Nat
  account : AccountId
  peer : PeerId
  activation : UInt64
  deactivation : Option UInt64

structure State where
  height : UInt64
  committedHashes : List Nat
  roster : List PeerId
  validators : List ValidatorRow
  batchCap : Nat
  lead : UInt64
  allowedAlgorithms : List Nat
  peers : List PeerId
  keys : KeyId → Option Key
  byPk : PeerId → Option (List KeyId)

structure Crypto where
  algorithm : PeerId → Option Nat
  blsNormal : Nat
  mlDsa : Nat
  verify : PeerId → Pop → Bool
  validatorKey : PeerId → KeyId

/-- A PQ validator needs no pairing pipeline. The PoP oracle dispatches by key suite. -/
def Crypto.batchOk (c : Crypto) (p : PeerId) (cap : Nat) : Bool :=
  c.algorithm p != some c.blsNormal || decide (0 < cap)

def Crypto.validatorSuite (c : Crypto) (p : PeerId) : Bool :=
  c.algorithm p == some c.blsNormal || c.algorithm p == some c.mlDsa

def Crypto.allowed (c : Crypto) (p : PeerId) (s : State) : Bool :=
  (c.algorithm p).any s.allowedAlgorithms.contains

structure Registration where
  peer : PeerId
  pop : Pop
  activation : Option UInt64
  expiry : Option UInt64

def manage : Perm := ⟨"CanManagePeers", []⟩

def genesis (s : State) : Bool := s.height == 1 && s.committedHashes.isEmpty

def Admitted (a : AccountId) (w : World State) : Prop :=
  genesis w.fam = true ∨ (w.ledger.account a = true ∧ w.authz.holds a manage = true)

def admit (a : AccountId) : Prog State Unit := do
  let w ← view
  if genesis w.fam then pure () else
    require (w.ledger.account a) .notFound
    requirePerm a manage

theorem admit_ok (a : AccountId) (w w' : World State) {u : Unit} :
    (admit a).run w = .ok (u, w') ↔ Admitted a w ∧ w' = w := by
  cases u
  cases h : genesis w.fam <;> isi_ok [admit, h, Admitted, Bool.false_eq_true, ite_false, ite_true,
    false_or, true_or]

theorem admit_within (a : AccountId) : (admit a).Within Effects.tables := by
  unfold admit
  effects

/-- Saturating u64 addition in both lead-time checks. -/
def earliest (s : State) : UInt64 :=
  UInt64.ofNat (min (2^64 - 1) (s.height.toNat + s.lead.toNat))

def expected (s : State) : UInt64 := if s.height = 1 then s.height else earliest s

def record (c : Crypto) (r : Registration) (s : State) : Key :=
  let h := r.activation.getD (expected s)
  ⟨c.validatorKey r.peer, r.peer, some r.pop, h, r.expiry, none,
    if s.height < h then .pending else .active⟩

def exactDuplicate (k : Key) (s : State) : Bool :=
  (s.keys k.id).any fun old =>
    old.peer == k.peer && old.pop == k.pop && old.activation == k.activation &&
    old.expiry == k.expiry && old.status == k.status

def ids (s : State) (p : PeerId) : List KeyId := (s.byPk p).getD []

def freshKeyChecks (c : Crypto) (k : Key) (s : State) : Prog State Unit := do
  require ((ids s k.peer).all (· == k.id)) .policy
  require ((s.keys k.id).all (·.peer == k.peer)) .policy
  require (s.height ≤ k.activation) .policy
  require (earliest s ≤ k.activation || (s.height == 1 && k.activation == s.height)) .policy
  require (k.expiry.all (k.activation < ·)) .policy
  -- This helper is called with a fresh validator record, hence replaces = none,
  -- an already decoded validator algorithm, a present PoP, and active/pending status.
  require (c.allowed k.peer s) .policy
  require (k.pop.any (c.verify k.peer)) .verification

def Fresh (c : Crypto) (k : Key) (s : State) : Prop :=
  (ids s k.peer).all (· == k.id) = true ∧ (s.keys k.id).all (·.peer == k.peer) = true ∧
  s.height ≤ k.activation ∧ (earliest s ≤ k.activation ∨ (s.height = 1 ∧ k.activation = s.height)) ∧
  k.expiry.all (k.activation < ·) = true ∧ c.allowed k.peer s = true ∧
  k.pop.any (c.verify k.peer) = true

theorem fresh_ok (c : Crypto) (k : Key) (s : State) (w w' : World State) {u : Unit} :
    (freshKeyChecks c k s).run w = .ok (u, w') ↔ Fresh c k s ∧ w' = w := by
  isi_ok [freshKeyChecks, Fresh, List.contains_iff_mem]

def upsert (s : State) (k : Key) : State :=
  { s with peers := s.peers ++ [k.peer]
           keys := fun j => if j = k.id then some k else s.keys j
           byPk := fun p => if p = k.peer && !(ids s p).contains k.id
                             then some (ids s p ++ [k.id]) else s.byPk p }

def register (c : Crypto) (a : AccountId) (r : Registration) : Prog State Unit := do
  admit a
  let w ← view
  let s := w.fam
  require (c.batchOk r.peer s.batchCap) .policy
  require (c.validatorSuite r.peer) .policy
  require (c.verify r.peer r.pop) .verification
  let k := record c r s
  require (s.height ≤ k.activation) .policy
  require (k.activation == expected s || (s.height == 1 && k.activation == s.height)) .policy
  if s.peers.contains r.peer then
    require (s.height == 1) .alreadyExists
    require (exactDuplicate k s) .policy
  else
    freshKeyChecks c k s
    setFam (upsert s k)

def RegisterGuards (c : Crypto) (a : AccountId) (r : Registration) (w : World State) : Prop :=
  let s := w.fam
  let k := record c r s
  Admitted a w ∧ c.batchOk r.peer s.batchCap = true ∧ c.validatorSuite r.peer = true ∧
  c.verify r.peer r.pop = true ∧ s.height ≤ k.activation ∧
  (k.activation = expected s ∨ (s.height = 1 ∧ k.activation = s.height)) ∧
  (if r.peer ∈ s.peers then s.height = 1 ∧ exactDuplicate k s = true else Fresh c k s)

def registerAfter (c : Crypto) (r : Registration) (w : World State) : World State :=
  if r.peer ∈ w.fam.peers then w else {w with fam := upsert w.fam (record c r w.fam)}

theorem register_ok (c : Crypto) (a : AccountId) (r : Registration) (w w' : World State) :
    (register c a r).run w = .ok ((), w') ↔ RegisterGuards c a r w ∧ w' = registerAfter c r w := by
  by_cases h : r.peer ∈ w.fam.peers <;>
    isi_ok [register, RegisterGuards, registerAfter, admit_ok, fresh_ok, List.contains_iff_mem, h, ite_true, ite_false]

theorem register_within (c : Crypto) (a : AccountId) (r : Registration) :
    (register c a r).Within Effects.tables := by
  unfold register freshKeyChecks
  effects [admit_within]

theorem register_authority {c a r w w'} (h : (register c a r).run w = .ok ((), w')) :
    Admitted a w := ((register_ok ..).1 h).1.1

/-- A validator row only binds its peer if both fields of its storage key match. -/
def bound (p : PeerId) (height : UInt64) (row : ValidatorRow) : Bool :=
  row.keyLane == row.lane && row.keyAccount == row.account && row.peer == p &&
    row.deactivation.all (fun d => d < row.activation || height < d)

def disable (height : UInt64) (k : Key) : Key :=
  if k.status = .disabled then k else {k with status := .disabled, expiry := k.expiry.or (some height)}

def removeAfter (p : PeerId) (s : State) : State :=
  let sorted := (ids s p).mergeSort.eraseDups
  {s with peers := s.peers.erase p
          byPk := fun q => if q = p then some sorted else s.byPk q
          keys := fun j => if j ∈ sorted then (s.keys j).map (disable s.height) else s.keys j }

def unregister (a : AccountId) (p : PeerId) : Prog State Unit := do
  admit a
  let w ← view
  require (!w.fam.roster.contains p) .policy
  require (w.fam.peers.contains p) .notFound
  require (!w.fam.validators.any (bound p w.fam.height)) .policy
  -- An invariant refusal: `reachable_indexed` shows that no registered peer meets it.
  require (!(ids w.fam p).isEmpty) .policy
  setFam (removeAfter p w.fam)

theorem unregister_ok (a : AccountId) (p : PeerId) (w w' : World State) :
    (unregister a p).run w = .ok ((), w') ↔ Admitted a w ∧ p ∉ w.fam.roster ∧
      p ∈ w.fam.peers ∧ w.fam.validators.any (bound p w.fam.height) = false ∧
      ids w.fam p ≠ [] ∧ w' = { w with fam := removeAfter p w.fam } := by
  isi_ok [unregister, admit_ok, List.contains_iff_mem]
  all_goals simp

theorem unregister_within (a : AccountId) (p : PeerId) :
    (unregister a p).Within Effects.tables := by unfold unregister; effects [admit_within]

theorem unregister_authority {a p w w'} (h : (unregister a p).run w = .ok ((), w')) :
    Admitted a w := ((unregister_ok ..).1 h).1

/-- Peer registration and removal at fixed block context. -/
inductive Step : World State → World State → Prop where
  | add {c a r w w'} : (register c a r).run w = .ok ((), w') → Step w w'
  | remove {a p w w'} : (unregister a p).run w = .ok ((), w') → Step w w'

inductive Reachable (start : World State) : World State → Prop where
  | refl : Reachable start start
  | next {w w'} : Reachable start w → Step w w' → Reachable start w'

/-- Authenticated roster members that are registered stay registered throughout the block. -/
theorem step_preserves_roster {w w' : World State} (h : Step w w') (p : PeerId)
    (hr : p ∈ w.fam.roster) (hp : p ∈ w.fam.peers) :
    p ∈ w'.fam.roster ∧ p ∈ w'.fam.peers := by
  cases h with
  | add h =>
    obtain ⟨_, rfl⟩ := (register_ok ..).1 h
    unfold registerAfter
    split
    · exact ⟨hr, hp⟩
    · exact ⟨hr, List.mem_append_left _ hp⟩
  | remove h =>
    obtain ⟨_, hn, _, _, _, rfl⟩ := (unregister_ok ..).1 h
    refine ⟨hr, List.mem_erase_of_ne ?_ |>.2 hp⟩
    intro e
    exact hn (e ▸ hr)

theorem reachable_roster {start w : World State} (h : Reachable start w) (p : PeerId)
    (hr : p ∈ start.fam.roster) (hp : p ∈ start.fam.peers) :
    p ∈ w.fam.roster ∧ p ∈ w.fam.peers := by
  induction h with
  | refl => exact ⟨hr, hp⟩
  | next _ step ih => exact step_preserves_roster step p ih.1 ih.2

theorem register_roster {c a r w w'} (h : (register c a r).run w = .ok ((),w'))
    (p : PeerId) (hr : p ∈ w.fam.roster) (hp : p ∈ w.fam.peers) : p ∈ w'.fam.peers :=
  (step_preserves_roster (.add h) p hr hp).2

theorem unregister_roster {a removed w w'} (h : (unregister a removed).run w = .ok ((),w'))
    (p : PeerId) (hr : p ∈ w.fam.roster) (hp : p ∈ w.fam.peers) : p ∈ w'.fam.peers :=
  (step_preserves_roster (.remove h) p hr hp).2

/-- Every registered peer has an indexed key record. -/
def Indexed (s : State) : Prop := ∀ p ∈ s.peers, ids s p ≠ []

/-- Registration indexes the key with the peer and removal keeps the index row. -/
theorem step_preserves_indexed {w w' : World State} (h : Step w w') (hi : Indexed w.fam) :
    Indexed w'.fam := by
  intro p hp
  cases h with
  | @add c _ r _ _ h =>
    obtain ⟨_, rfl⟩ := (register_ok ..).1 h
    unfold registerAfter at hp ⊢
    split at hp
    · next hr => simpa [hr] using hi p hp
    · next hr =>
      simp only [hr, if_false, upsert, ids] at hp ⊢
      split
      · simp
      · next hc =>
        rcases List.mem_append.1 hp with hp | hp
        · exact hi p hp
        · intro e
          exact hc (by simp_all)
  | @remove _ removed _ _ h =>
    obtain ⟨_, _, _, _, hn, rfl⟩ := (unregister_ok ..).1 h
    by_cases e : p = removed
    · subst e
      obtain ⟨k, hk⟩ := List.exists_mem_of_ne_nil _ hn
      have : k ∈ (ids w.fam p).mergeSort.eraseDups :=
        List.mem_eraseDups.2 (List.mem_mergeSort.2 hk)
      simpa [removeAfter, ids] using List.ne_nil_of_mem this
    · have := hi p (List.mem_of_mem_erase hp)
      simpa [removeAfter, ids, e] using this

theorem reachable_indexed {start w : World State} (h : Reachable start w)
    (hi : Indexed start.fam) : Indexed w.fam := by
  induction h with
  | refl => exact hi
  | next _ step ih => exact step_preserves_indexed step ih

theorem unregister_indexed {a p w w'} (h : (unregister a p).run w = .ok ((),w'))
    (hi : Indexed w.fam) : Indexed w'.fam := step_preserves_indexed (.remove h) hi

isi "iroha.register" / "Peer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::impl Execute for RegisterBox",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for iroha_data_model::isi::register::RegisterPeerWithPop",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn register_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn prepare_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn prepare_peer_identity(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn consensus_key_ids_for_public_key(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn validate_consensus_key_record(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::pub(crate) fn commit_peer_identity_with_pop(",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn upsert_consensus_key(",
    "crates/iroha_core/src/crypto_util.rs::pub fn is_bls_normal_public_key(",
    "crates/iroha_core/src/state.rs::pub(crate) fn derive_validator_key_id(",
    "crates/iroha_core/src/state.rs::fn derive_peer_consensus_key_id(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_authority_has_exact_permission(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority("]
  model := register
  characterization := [register_ok]
  effects := [register_within]
  authority := [register_authority]
  invariant := [register_roster]

isi "iroha.unregister" / "Peer" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::impl Execute for UnregisterBox",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::impl Execute for Unregister<Peer>",
    "crates/iroha_core/src/smartcontracts/isi/world.rs::fn consensus_key_ids_for_public_key(",
    "crates/iroha_core/src/state.rs::pub(crate) fn public_lane_validator_record_matches_key(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_authority_has_exact_permission(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority("]
  model := unregister
  characterization := [unregister_ok]
  effects := [unregister_within]
  authority := [unregister_authority]
  invariant := [unregister_roster, unregister_indexed]

end Iroha.Isi.Registry.Peer
