import Iroha.Isi.Nexus.Base

/-!
# Fee sponsor programs: tables, authority and the movement kernel

Tables written or read by the fee-sponsor instructions (`smartcontracts/isi/world.rs`). Names,
wire identifiers, hashes and proof bytes are numbers. `assetTables` stands for the asset family's
own tables (transfer controls, usage counters, retail and UID rows, transcripts): the shared
movement kernel may rewrite them, and nothing else of this family reads or writes them.

Every instruction also needs `sponsor_vault_custody`; a missing committed root fee policy is
`custody = none`. Data events and telemetry are not state.
-/

namespace Iroha.Isi.Nexus.Fee

structure ProgramId where
  sponsor : AccountId
  name : Nat
  deriving DecidableEq, Repr, Inhabited

inductive Lifecycle where | staged | active | paused | closing | closed
  deriving DecidableEq, Repr, Inhabited

/-- `FeeSponsorProgram`; `scheduled` is `(revision, activate_at_height)`. -/
structure Program where
  id : ProgramId
  payout : AccountId
  lifecycle : Lifecycle
  active : Option Nat
  staged : Option Nat
  scheduled : Option (Nat × Nat)
  deriving DecidableEq, Repr

structure Budget where
  asset : AssetDefId
  perTx : Nat
  perBlock : Nat
  perProgram : Nat
  perBeneficiary : Nat
  reserve : Nat
  epoch : Nat
  deriving DecidableEq, Repr

/-- `FeeSponsorRuleSelector`. A string carries whether it is empty and whether it is trimmed. -/
inductive Selector where
  /-- Wire id, blank, trimmed, optional asset. -/
  | native (wire : Nat) (blank trimmed : Bool) (asset : Option AssetDefId)
  | multisig (operations accounts : List Nat)
  /-- Entrypoints as (order key, blank, trimmed). -/
  | contract (enrolled : Bool) (address code : Nat) (entrypoints : List (Nat × Bool × Bool))
  | ivm (proved : Bool) (code : Nat)
  deriving DecidableEq, Repr

structure Rule where
  id : Nat
  allow : Bool
  selectors : List Selector
  deriving DecidableEq, Repr

structure Revision where
  program : ProgramId
  number : Nat
  enrolledOnly : Bool
  rules : List Rule
  budgets : List Budget
  deriving DecidableEq, Repr

/-- `VerifiedFeeSponsorVaultAllocation`. -/
structure Alloc where
  program : ProgramId
  revision : Nat
  asset : AssetDefId
  amount : Nat
  source : DataSpaceId
  sourceHeight : Nat
  sourceRoot : Nat
  expires : Nat
  lease : Nat
  payloadHash : Nat
  verifiedAt : Nat
  manifestRoot : Nat
  binding : Nat
  statement : Nat
  proof : Nat
  deriving DecidableEq, Repr

structure State where
  height : Nat
  /-- `is_initial_genesis_context`. -/
  genesis : Bool
  /-- `current_dataspace_id`. -/
  dataspace : Option DataSpaceId
  /-- `sponsor_vault_custody_account_id` of the effective execution policy. -/
  custody : Option AccountId
  /-- `balance_scope_policy() == Global` of a registered definition. -/
  global : AssetDefId → Bool
  /-- `nexus.dataspace_fee_sponsor_program_ids`. -/
  routeDefaults : List (DataSpaceId × ProgramId)
  /-- Wire ids bound by the root's runtime selection. -/
  wires : List Nat
  /-- `contract_instances`: live code hash of an address. -/
  contracts : Nat → Option Nat
  /-- `axt_execution_policy_snapshot`: (data space, manifest root). -/
  axt : Option (List (DataSpaceId × Nat))
  programs : Table ProgramId Program
  revisions : Table (ProgramId × Nat) Revision
  enrollments : Table (ProgramId × AccountId) Nat
  vaults : Table (ProgramId × AssetDefId) Nat
  /-- Verified allocation rows of `smart_contract_state`, keyed by program, asset and lease. -/
  allocs : Table (ProgramId × AssetDefId × Nat) Alloc
  /-- Executed and merge-settled usage of a lease, as `smart_contract_state` quantities. -/
  executed : Nat → Nat
  settled : Nat → Nat
  /-- `fee_sponsor_budget_counters`; the key is program, asset, window kind, window, beneficiary. -/
  counters : Table (ProgramId × AssetDefId × Nat × Nat × Nat) Nat
  /-- Opaque asset-family tables. -/
  assetTables : Nat

abbrev W := World State

def State.withAssets (s : State) (t : Nat) : State := { s with assetTables := t }

def universal : DataSpaceId := ⟨0⟩

/-- `fee_sponsor_asset_scope`. -/
def State.scope (s : State) (d : AssetDefId) : Scope :=
  if s.global d then .global else .dataspace (s.dataspace.getD universal)

/-! ## Authority -/

def canManage (sponsor : AccountId) : Perm := ⟨"CanManageFeeSponsorProgram", [sponsor.id]⟩
def canEnroll (p : ProgramId) : Perm := ⟨"CanEnrollFeeSponsorProgram", [p.sponsor.id, p.name]⟩

def Scope.key : Scope → List Nat
  | .global => [0]
  | .dataspace d => [1, d.id]

def canTransfer (k : AssetKey) : Perm :=
  ⟨"CanTransferAsset", k.account.id :: k.definition.id :: Scope.key k.scope⟩
def canTransferDefinition (d : AssetDefId) : Perm := ⟨"CanTransferAssetWithDefinition", [d.id]⟩

/-- `ensure_fee_sponsor_program_owner`. -/
def manages (w : W) (a : AccountId) (p : ProgramId) : Bool :=
  w.fam.genesis || a == p.sponsor || w.authz.holds a (canManage p.sponsor)

/-- `ensure_fee_sponsor_enrollment_authority`. -/
def enrolls (w : W) (a : AccountId) (p : ProgramId) : Bool :=
  manages w a p || w.authz.holds a (canEnroll p)

/-- `ensure_user_numeric_asset_source_authority`. -/
def spends (w : W) (a : AccountId) (k : AssetKey) : Bool :=
  k.account == a || w.authz.holds a (canTransfer k) ||
    w.authz.holds a (canTransferDefinition k.definition)

/-! ## The shared checked movement kernel -/

inductive Purpose where
  /-- `Transfer<Asset, Quantity, Account>` by this authority. -/
  | user (authority : AccountId)
  /-- `InitialGenesisFeeSponsorFunding`. -/
  | genesis (authority : AccountId)
  /-- `RetainedNumericAssetMovementPurpose::FeeSponsor` (withdrawal or charge). -/
  | sponsor (authority : AccountId)
  deriving DecidableEq, Repr

/-- The asset family decides admission from the ledger and its own tables. It returns the
maintenance charges it settles before the principal and its tables afterwards. -/
structure Kernel where
  step : Purpose → Ledger → Nat → AssetKey → AssetKey → Nat →
    Option (List (AssetKey × AssetKey × Nat) × Nat)

/-- No maintenance charge debits `k`. -/
def Kernel.Spares (K : Kernel) (k : AssetKey) : Prop :=
  ∀ p l t s d q r, K.step p l t s d q = some r → ∀ c ∈ r.1, c.1 ≠ k

def moves (cs : List (AssetKey × AssetKey × Nat)) : List LedgerEvent :=
  cs.map (fun c => .move c.1 c.2.1 c.2.2)

def emitAll {σ : Type} : List LedgerEvent → Prog σ Unit
  | [] => pure ()
  | e :: es => do ledger e; emitAll es

theorem emitAll_ok {σ : Type} {es : List LedgerEvent} {w w' : World σ} {u : Unit} :
    (emitAll es).run w = .ok (u, w') ↔
      ∃ l, replay es w.ledger = .ok l ∧ w' = { w with ledger := l } := by
  induction es generalizing w with
  | nil => simp [emitAll, replay, eq_comm]
  | cons e es ih =>
    simp only [emitAll, bind_ok_iff, ledger_ok_iff, ih, replay]
    constructor
    · rintro ⟨_, m, ⟨l, he, rfl⟩, l', hr, rfl⟩
      exact ⟨l', by rw [he]; exact hr, rfl⟩
    · rintro ⟨l', hr, rfl⟩
      cases he : e.apply w.ledger with
      | error x => rw [he] at hr; cases hr
      | ok l => rw [he] at hr; exact ⟨(), _, ⟨l, rfl, rfl⟩, l', hr, rfl⟩

theorem emitAll_within {σ : Type} {c : Effects} {es : List LedgerEvent}
    (h : ∀ e ∈ es, c.allows e = true) : (emitAll es : Prog σ Unit).Within c := by
  induction es with
  | nil => exact Prog.Within.pure _
  | cons e es ih =>
    exact Prog.Within.bind (Prog.Within.ledger _ (h e List.mem_cons_self))
      (fun _ => ih (fun x hx => h x (List.mem_cons_of_mem _ hx)))

/-- One checked movement of a nonzero amount. -/
def pay (K : Kernel) (p : Purpose) (s t : AssetKey) (q : Nat) : Prog State Unit := do
  let w ← view
  require (q != 0) .policy
  let r ← expect (K.step p w.ledger w.fam.assetTables s t q) .policy
  emitAll (moves r.1 ++ [.move s t q])
  modifyFam fun f => f.withAssets r.2

/-- The exact effect of one checked movement. -/
def Paid (K : Kernel) (p : Purpose) (s t : AssetKey) (q : Nat) (l : Ledger) (a : Nat)
    (l' : Ledger) (a' : Nat) : Prop :=
  q ≠ 0 ∧ ∃ cs, K.step p l a s t q = some (cs, a') ∧
    replay (moves cs ++ [.move s t q]) l = .ok l'

theorem pay_ok {K : Kernel} {p : Purpose} {s t : AssetKey} {q : Nat} {w w' : W} {u : Unit} :
    (pay K p s t q).run w = .ok (u, w') ↔ ∃ l a, Paid K p s t q w.ledger w.fam.assetTables l a ∧
      w' = { w with ledger := l, fam := w.fam.withAssets a } := by
  simp only [pay, bind_ok_iff, view_ok_iff, require_ok_iff, expect_ok_iff, emitAll_ok,
    modifyFam_ok_iff, Paid, bne_iff_ne]
  constructor
  · rintro ⟨_, _, ⟨rfl, rfl⟩, _, _, ⟨hq, rfl⟩, ⟨cs, a⟩, _, ⟨hs, rfl⟩, _, _, ⟨l, hr, rfl⟩, rfl⟩
    exact ⟨l, a, ⟨hq, cs, hs, hr⟩, rfl⟩
  · rintro ⟨l, a, ⟨hq, cs, hs, hr⟩, rfl⟩
    exact ⟨_, _, ⟨rfl, rfl⟩, (), _, ⟨hq, rfl⟩, (cs, a), _, ⟨hs, rfl⟩, (), _, ⟨l, hr, rfl⟩, rfl⟩

theorem pay_within {c : Effects} (hm : c.moves = true) (hf : c.fam = true) (K : Kernel)
    (p : Purpose) (s t : AssetKey) (q : Nat) : (pay K p s t q).Within c := by
  refine Prog.Within.bind Prog.Within.view (fun w => Prog.Within.bind (Prog.Within.require _ _)
    (fun _ => Prog.Within.bind (Prog.Within.expect _ _) (fun r => Prog.Within.bind
      (emitAll_within (fun e he => ?_)) (fun _ => Prog.Within.modifyFam hf _))))
  simp only [moves, List.mem_append, List.mem_map, List.mem_singleton] at he
  rcases he with ⟨_, _, rfl⟩ | rfl <;> exact hm

end Iroha.Isi.Nexus.Fee
