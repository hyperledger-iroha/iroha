import Iroha.Isi.Runtime.Common

/-! Upgrade: replace the runtime executor. Bytecode loading, the migration entry point and the
admission of the resulting parameter graph are parameters; permission and parameter reconciliation,
the obligation barrier and authority are modelled. -/

namespace Iroha.Isi.Runtime.Upgrade

/-- The data model a migration supplies. -/
structure Model where
  /-- Every parameter is keyed by its own identity. -/
  keyed : Bool
  params : List (String × Nat)
  perms : List String
  schema : Nat

structure State where
  initialGenesis : Bool
  /-- `is_execution_deferred`: a local refusal already latched. -/
  deferred : Bool
  nowMs : Nat
  /-- Live native custody: escrow, AMX, game or SoraFS authority obligations. -/
  custody : Bool
  /-- Registered obligations: expiry and whether an effect is still to perform. -/
  registered : List (Nat × Bool)
  executor : Option Nat
  defaults : List (String × Nat)
  declared : List String
  schema : Nat
  custom : String → Option Nat
  /-- Child administration is founded. -/
  founded : Bool
  /-- Parameters protected by the selected runtime and its founding history. Include
  `runtime_private_swap_foundation_v1`, `runtime_sccp_foundation_v1`,
  `runtime_sorafs_reliability_foundation_v1`, `runtime_citizen_referenda_foundation_v1`,
  `runtime_sccp_citizen_referenda_foundation_v1`, `runtime_npos_election_foundation_v1`,
  `runtime_sccp_testnets_foundation_v1`, `runtime_sccp_testnets_citizen_referenda_foundation_v1`,
  `runtime_commission_only_foundation_v1`,
  `runtime_axt_source_receipts_foundation_v1` or any other
  name that `names_global_foundation` accepts exactly when Rust's `owns_global_foundation` holds
  for that name. `Foundation.owns_signed_only`: that is the name that genesis signed, and no other.
  Both declaration filtering and default reconciliation use this same set. -/
  recognized : List String
  /-- `sorafs_authority_enabled`; none is a catalog error. -/
  sorafs : Option Bool
  fuel : Nat
  memory : Nat

structure Env where
  loads : Nat → Bool
  /-- `run_executor_migration`: none rejects, `some none` keeps the data model. -/
  migrate : Nat → AccountId → Nat → Nat → Option (Option Model)
  /-- Admission of the complete successor parameter graph. -/
  admits : (String → Option Nat) → Bool

def canUpgrade : Perm := ⟨"CanUpgradeExecutor", []⟩
def foundation : String := "runtime_child_foundation_v1"

/-- The fixed names of `is_consensus_owned_custom_parameter`. -/
def fixedNames : List String :=
  ["sumeragi_npos_parameters", "zk_validity_policy_v1", "pipeline_validity_policy_v1",
   "fraud_admission_policy_v1", "crypto_admission_policy_v1", "sumeragi_lane_policy",
   "iroha:da_ingest_admission_policy_v1", "nexus_runtime_catalog_v1", "nexus_catalog_transition_v1",
   "nexus_dataspace_retirement_v1", "nexus_dataspace_retirements_v1", "nexus_lane_lifecycle_v1",
   "validator_committee_operation_v1", "iroha:hijiri_parameters_v1", "private_dataspace_admission_v1",
   "iroha:fx_corridor_policies", "iroha:validation_fee_policy_registry_v1",
   "iroha:default_account_admission_policy", "root_fees_v1", "public_lane_staking_v1",
   "sccp_test_network_operator", "sccp_outbound_transfer_limits",
   "trigger_registration_policy_v1", "parliament_candidate_testing_v1", "parliament_ballot_v1",
   "parliament_lifecycle_v1", "private_settlement_policy_v1",
   "sorafs_reputation_finalized_archive_retention_request_v1", "ivm_gas_tech_account_id",
   "ivm_gas_accepted_assets", "ivm_gas_units_per_gas"]

/-- Consensus-owned: an executor data model neither declares, replaces nor retires these. The two
prefix families (alias bootstrap grants, Hijiri account risks) are the second argument. -/
def owned (prefixes : String → Bool) (s : State) (id : String) : Bool :=
  fixedNames.contains id || prefixes id || (s.founded && id == foundation) || s.recognized.contains id

def live (s : State) : Bool := s.custody || s.registered.any (fun r => r.2 && decide (s.nowMs < r.1))

def lookup (l : List (String × Nat)) (id : String) : Option Nat := (l.find? (fun e => e.1 == id)).map Prod.snd

/-- Declarations left after `try_retain_authoring`. -/
def kept (pre : String → Bool) (s : State) (m : Model) : List (String × Nat) :=
  m.params.filter (fun e => !owned pre s e.1)

/-- `prepare_parameters_from_executor`. -/
def reconcile (pre : String → Bool) (s : State) (m : Model) : String → Option Nat := fun id =>
  match lookup (kept pre s m) id with
  | some next =>
    match lookup s.defaults id with
    | none => some next
    | some prev => if prev ≠ next ∧ (s.custom id = none ∨ s.custom id = some prev) then some next else s.custom id
  | none => if (lookup s.defaults id).isSome ∧ owned pre s id = false then none else s.custom id

/-- Permission tables keep only declared names. -/
def prune (names : List String) (z : Authz) : Authz :=
  { z with direct := fun a => (z.direct a).filter (fun p => names.contains p.name)
           rolePerms := fun r => (z.rolePerms r).map (·.filter (fun p => names.contains p.name)) }

def sorafsNames : List String :=
  ["CanCompleteSorafsReplicationOrder", "CanSetSorafsReservePolicy", "CanUpsertSorafsProviderCredit"]

def permitted (a : AccountId) (w : World State) : Bool := w.fam.initialGenesis || w.authz.holds a canUpgrade

def modelGuards (e : Env) (pre : String → Bool) (s : State) (m : Model) : Guards :=
  [(m.keyed, .malformed), (e.admits (reconcile pre s m), .policy), (s.sorafs.isSome, .policy),
   (s.sorafs != some true || sorafsNames.all m.perms.contains, .policy)]

def guards (e : Env) (pre : String → Bool) (a : AccountId) (raw : Nat) (w : World State) : Guards :=
  let s := w.fam
  [(permitted a w, .unauthorized), (!s.deferred, .policy), (permitted a w, .unauthorized), (!live s, .policy),
   (e.loads raw, .malformed), ((e.migrate raw a s.fuel s.memory).isSome, .policy)] ++
  match e.migrate raw a s.fuel s.memory with
  | some (some m) => modelGuards e pre s m
  | _ => []

def after (pre : String → Bool) (raw : Nat) (m : Option Model) (s : State) : State :=
  match m with
  | none => { s with executor := some raw }
  | some m => { s with executor := some raw, defaults := kept pre s m, declared := m.perms, schema := m.schema,
                       custom := reconcile pre s m }

/-- The migrated data model, when every check passed. -/
def supplied (e : Env) (a : AccountId) (raw : Nat) (s : State) : Option Model := (e.migrate raw a s.fuel s.memory).join

def upgrade (e : Env) (pre : String → Bool) (a : AccountId) (raw : Nat) : Prog State Unit := do
  let w ← view
  enforce (guards e pre a raw w)
  setAuthz (match supplied e a raw w.fam with | some m => prune m.perms w.authz | none => w.authz)
  setFam (after pre raw (supplied e a raw w.fam) w.fam)

structure UpgradeOk (e : Env) (pre : String → Bool) (a : AccountId) (raw : Nat) (m : Option Model) (w : World State) :
    Prop where
  permitted : permitted a w = true
  ready : w.fam.deferred = false
  idle : live w.fam = false
  loads : e.loads raw = true
  migrated : e.migrate raw a w.fam.fuel w.fam.memory = some m
  model : ∀ x, m = some x → ∀ g ∈ modelGuards e pre w.fam x, g.1 = true

theorem upgrade_ok (e pre a raw) (w w' : World State) :
    (upgrade e pre a raw).run w = .ok ((), w') ↔
      ∃ m, UpgradeOk e pre a raw m w ∧
        w' = { w with authz := (match m with | some x => prune x.perms w.authz | none => w.authz)
                      fam := after pre raw m w.fam } := by
  isi_ok [upgrade, enforce_ok, guards, List.forall_mem_append, List.forall_mem_cons, List.not_mem_nil,
    false_implies, implies_true, List.cons_append, List.nil_append]
  cases hm : e.migrate raw a w.fam.fuel w.fam.memory with
  | none =>
    simp only [Option.isSome_none, Bool.false_eq_true, false_and, and_false, false_iff, not_exists]
    rintro m ⟨ok, _⟩; have := ok.migrated; rw [hm] at this; cases this
  | some m =>
    have hs : supplied e a raw w.fam = m := by simp [supplied, hm]
    simp only [hs, Option.isSome_some, true_and]
    constructor
    · rintro ⟨h1, h2, _, h3, h4, h5, rfl⟩
      refine ⟨m, ⟨h1, h2, h3, h4, hm, ?_⟩, rfl⟩
      rintro x rfl; exact h5
    · rintro ⟨m', ok, rfl⟩
      have q : m' = m := by have := ok.migrated; rw [hm] at this; cases this; rfl
      subst q
      refine ⟨ok.permitted, ok.ready, ok.permitted, ok.idle, ok.loads, ?_, rfl⟩
      cases m' with
      | none => intro g hg; cases hg
      | some x => exact ok.model x rfl

theorem upgrade_within (e pre a raw) :
    (upgrade e pre a raw).Within { fam := true, authz := true } :=
  Prog.Within.bind Prog.Within.view fun _ => Prog.Within.bind (enforce_within _) fun _ =>
    Prog.Within.bind (Prog.Within.setAuthz rfl _) fun _ => Prog.Within.setFam rfl _

theorem upgrade_authority {e pre a raw} {w w' : World State} (h : (upgrade e pre a raw).run w = .ok ((), w')) :
    w.fam.initialGenesis = true ∨ w.authz.holds a canUpgrade = true := by
  obtain ⟨m, ok, _⟩ := (upgrade_ok ..).1 h
  simpa [permitted] using ok.permitted

end Iroha.Isi.Runtime.Upgrade
