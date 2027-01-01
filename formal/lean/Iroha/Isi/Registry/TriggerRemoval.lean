import Iroha.Isi.Registry.PermissionTables
import Iroha.Isi.Registry.MetadataCommon

/-!
Removal of a baseline or C10 trigger. The four typed baseline stores and the ID directory are
distinct. An indexed baseline ID can be removed even when the underlying row is absent. C10 takes
precedence on lookup. Capture of the consensus-visible lifecycle delta, bytecode digest work and
the Deleted event are execution-output instrumentation outside this projection of the world tables.
-/

namespace Iroha.Isi.Registry.Trigger
open Metadata (put checks checks_ok checks_within)

inductive Kind where
  | data | pipeline | time | byCall
  deriving DecidableEq

inductive Executable where
  | ivm (blob : Nat)
  | call (address : Nat) (entry : String)
  | instructions (payload : Nat)
  | batch (payload : Nat)
  deriving DecidableEq

/-- Result of the two scalar decoders for the optional enabled metadata value. -/
inductive Enabled where
  | absent | boolean (b : Bool) | number (n : UInt64) | malformed
  deriving DecidableEq

def Enabled.read : Enabled → Bool
  | .absent => true
  | .boolean b => b
  | .number n => n != 0
  | .malformed => false

structure Action where
  owner : AccountId
  executable : Executable
  enabled : Enabled
  kind : Kind
  /-- Canonical remainder of the row, retained for rows outside the removal. -/
  payload : Nat
  deriving DecidableEq

structure Payout where
  address : Nat
  poolAddress : Nat
  treasury : AccountId
  entry : String

structure Proposal where
  enacted : Bool
  payout : Option Payout

structure State where
  height : UInt64
  committedHashes : List Nat
  /-- In storage iteration order. -/
  proposals : List Proposal
  ids : Nat → Option Kind
  rows : Kind → Nat → Option Action
  active : Kind → Nat → Bool
  /-- Each posting contains a set of IDs, stored in key order. -/
  postings : Nat → Option (List Nat)
  /-- Contract bytes, code hash, and nonzero reference count. -/
  contracts : Nat → Option (Nat × Nat × Nat)
  c10 : Nat → Option Action
  candidates : Nat → Option Kind
  generation : Nat → Option UInt64
  eligibility : Nat → Option UInt64
  c10Execution : Bool
  /-- Selected services profile lookup. Each row contains (service name, reference hash). -/
  serviceProfile : Option (List (String × Nat))
  consentClosure : Nat
  consents : Nat → Option Nat
  permissions : Permissions.Tables

def owner (s : State) (id : Nat) : Option AccountId :=
  ((s.c10 id).orElse (fun _ => (s.ids id).bind (fun k => s.rows k id))).map Action.owner

def payoutBinding (s : State) (address : Nat) : Option Payout :=
  s.proposals.findSome? fun p => if p.enacted then
    p.payout.filter (fun b => b.address == address || b.poolAddress == address) else none

def pinned (s : State) (id : Nat) : Bool := Id.run do
  let some row := s.rows .time id | return false
  let .call addr entry := row.executable | return false
  let some binding := payoutBinding s addr | return false
  return row.owner == binding.treasury && entry == binding.entry && row.enabled.read

def initial (s : State) := s.height == 1 && s.committedHashes.isEmpty

def admission (a : AccountId) (id : Nat) (w : World State) : Metadata.Guards :=
  if initial w.fam then [] else
    [((owner w.fam id).isSome, .unauthorized)] ++
    (if owner w.fam id == some a then [] else
      [(w.ledger.account a, .notFound), (w.authz.holds a ⟨"CanUnregisterTrigger", [id]⟩, .unauthorized)])

def guards (a : AccountId) (id : Nat) (w : World State) : Metadata.Guards :=
  admission a id w ++ [(!pinned w.fam id, .policy),
    ((w.fam.c10 id).isSome || (w.fam.ids id).isSome, .notFound)]

/-- Decode only the four named trigger tokens. Each canonical token has exactly one trigger ID. -/
def associated (id : Nat) (p : Perm) : Bool :=
  ["CanUnregisterTrigger", "CanModifyTrigger", "CanExecuteTrigger", "CanModifyTriggerMetadata"].contains p.name &&
  p.scope == [id]

def cleaned (id : Nat) (z : Authz) : Authz :=
  {z with direct := fun a => (z.direct a).filter (!associated id ·)
          rolePerms := fun r => (z.rolePerms r).map (List.filter (!associated id ·))}

def cleanTables (id : Nat) (z : Authz) (t : Permissions.Tables) : Permissions.Tables :=
  let directHit := fun a => (z.direct a).any (associated id)
  let roleHit := fun r => (z.rolePerms r).any (fun ps => ps.any (associated id))
  let rest := cleaned id z
  let dirty := t.dirty fun a => directHit a || (z.roles a).any roleHit
  { dirty with
    directRow := fun a => if directHit a && (rest.direct a).isEmpty then false else t.directRow a
    epoch := fun r p => if roleHit r && !((rest.rolePerms r).getD []).contains p then none else t.epoch r p }

/-- The global capability is discarded at the last reference. No replacement bytecode is written. -/
def dropBlob (s : State) (row : Option Action) : Nat → Option (Nat × Nat × Nat) :=
  match row.map Action.executable with
  | some (.ivm hash) =>
    put s.contracts hash ((s.contracts hash).bind fun (bytes, codeHash, count) =>
      if count ≤ 1 then none else some (bytes, codeHash, count - 1))
  | _ => s.contracts

def removePosting (id : Nat) : Option (List Nat) → Option (List Nat)
  | none => none
  | some ids =>
    let rest := ids.filter (· != id)
    if rest.isEmpty then none else some rest

def removeObject (s : State) (id : Nat) : State :=
  let s := { s with generation := put s.generation id none, eligibility := put s.eligibility id none }
  if (s.c10 id).isSome then
    {s with c10 := put s.c10 id none, candidates := put s.candidates id none, c10Execution := true}
  else match s.ids id with
    | none => s
    | some k =>
      {s with ids := put s.ids id none
              rows := put s.rows k (put (s.rows k) id none)
              active := put s.active k (put (s.active k) id false)
              postings := if k = .data then fun i => removePosting id (s.postings i) else s.postings
              contracts := dropBlob s (s.rows k id)}

def consentEnabled (s : State) : Bool :=
  (s.serviceProfile.bind fun entries => entries.lookup "deferred_consent") == some s.consentClosure

def after (w : World State) (id : Nat) : World State :=
  let s := removeObject w.fam id
  { w with authz := cleaned id w.authz
           fam := {s with permissions := cleanTables id w.authz w.fam.permissions
                          consents := if consentEnabled s then put s.consents id none else s.consents} }

def unregister (a : AccountId) (id : Nat) : Prog State Unit := do
  let w ← view
  checks (guards a id w)
  let result := after w id
  setFam result.fam
  setAuthz result.authz

theorem unregister_ok (a : AccountId) (id : Nat) (w w' : World State) :
    (unregister a id).run w = .ok ((), w') ↔
      (∀ g ∈ guards a id w, g.1 = true) ∧ w' = after w id := by
  isi_ok [unregister, checks_ok]
  rfl

theorem unregister_within (a : AccountId) (id : Nat) :
    (unregister a id).Within {fam := true, authz := true} := by
  unfold unregister
  effects [checks_within]

theorem unregister_authority {a id w w'} (h : (unregister a id).run w = .ok ((), w')) :
    initial w.fam = true ∨ owner w.fam id = some a ∨
      (owner w.fam id).isSome = true ∧ w.ledger.account a = true ∧
      w.authz.holds a ⟨"CanUnregisterTrigger", [id]⟩ = true := by
  have hg := ((unregister_ok ..).1 h).1
  by_cases hi : initial w.fam = true
  · exact Or.inl hi
  by_cases ho : owner w.fam id = some a
  · exact Or.inr (Or.inl ho)
  right; right
  exact ⟨hg ((owner w.fam id).isSome, .unauthorized) (by simp [guards, admission, hi, ho]),
         hg (w.ledger.account a, .notFound) (by simp [guards, admission, hi, ho]),
         hg (w.authz.holds a ⟨"CanUnregisterTrigger", [id]⟩, .unauthorized) (by simp [guards, admission, hi, ho])⟩

theorem cleaned_holds (id : Nat) (z : Authz) (a : AccountId) (p : Perm) :
    (cleaned id z).holds a p = true ↔ z.holds a p = true ∧ associated id p = false := by
  simp only [Authz.holds, cleaned, List.contains_iff_mem, Bool.or_eq_true, List.mem_filter,
    Bool.not_eq_true', List.any_eq_true]
  constructor
  · rintro (⟨hp, hn⟩ | ⟨r, hr, h⟩)
    · exact ⟨Or.inl hp, hn⟩
    · cases e : z.rolePerms r with
      | none => simp [e] at h
      | some ps =>
        simp [e] at h
        exact ⟨Or.inr ⟨r, hr, by simpa [e] using h.1⟩, h.2⟩
  · rintro ⟨(hp | ⟨r, hr, h⟩), hn⟩
    · exact Or.inl ⟨hp, hn⟩
    · right
      refine ⟨r, hr, ?_⟩
      cases e : z.rolePerms r with
      | none => simp [e] at h
      | some ps => simpa [e, hn] using h

/-- Exactly the four capabilities for the deleted ID disappear, also through roles. -/
theorem unregister_rights {a id w w'} (h : (unregister a id).run w = .ok ((), w'))
    (holder : AccountId) (p : Perm) :
    w'.authz.holds holder p = true ↔ w.authz.holds holder p = true ∧ associated id p = false := by
  obtain ⟨_, rfl⟩ := (unregister_ok ..).1 h
  exact cleaned_holds ..

inductive Step : World State → World State → Prop where
  | remove {a id w w'} : (unregister a id).run w = .ok ((), w') → Step w w'

theorem reachable_rights {w w' : World State} (h : Metadata.Reach Step w w')
    (a : AccountId) (p : Perm) : w'.authz.holds a p = true → w.authz.holds a p = true := by
  induction h with
  | refl => exact id
  | next _ step ih =>
    cases step with
    | remove h => exact fun hp => ih ((unregister_rights h a p).1 hp).1

isi "iroha.unregister" / "Trigger" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::impl Execute for Unregister<Trigger>",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn validate_initial_native_instruction_authority(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_unregister_trigger_initial(",
    "crates/iroha_core/src/executor_initial_permission_authority.rs::fn initial_trigger_authority(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn trigger_belongs_to(",
    "crates/iroha_core/src/executor.rs::fn authority_has_permission(",
    "crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(",
    "crates/iroha_core/src/executor.rs::pub(crate) fn is_initial_genesis_context(",
    "crates/iroha_core/src/validation_fee.rs::pub(crate) fn is_enacted_validation_fee_payout_trigger(",
    "crates/iroha_core/src/validation_fee.rs::fn enacted_payout_binding_for_contract",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn trigger_enabled_from_value",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_c10_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::fn is_permission_trigger_associated_with_any(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_trigger_associated_permissions(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/mod.rs::pub(crate) fn remove_trigger_associated_permissions_for_ids(",
    "crates/iroha_core/src/smartcontracts/isi/helpers.rs::pub fn remove_matching_permissions(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for_account(",
    "crates/iroha_core/src/state.rs::pub(crate) fn invalidate_permission_cache_for<'a, I>(",
    "crates/iroha_core/src/state.rs::fn mark_dirty(&mut self, account:",
    "crates/iroha_core/src/state.rs::fn mark_accounts_dirty<'a, I>(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub fn remove(&mut self, id: &TriggerId)",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn remove_from<F:",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn remove_original_trigger(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::fn set_active_id_by_event_type(",
    "crates/iroha_core/src/smartcontracts/isi/triggers/set.rs::pub(crate) fn remove_c10_incarnation(",
    "crates/iroha_core/src/state/c10_trigger_runtime.rs::pub(crate) fn c10_trigger_removed(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn remove(",
    "crates/iroha_core/src/runtime/deferred_consent.rs::pub(crate) fn enabled(",
    "crates/iroha_core/src/runtime/catalog.rs::pub fn service_enabled("]
  model := unregister
  characterization := [unregister_ok]
  effects := [unregister_within]
  authority := [unregister_authority]
  invariant := [unregister_rights]

end Iroha.Isi.Registry.Trigger
