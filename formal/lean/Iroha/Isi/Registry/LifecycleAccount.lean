import Iroha.Isi.Registry.LifecycleAccountHistory
import Iroha.Isi.Asset.Admission

/-! Account registration's identity precheck and its bare-account path (no primary alias,
UAID, opaque identifiers or retained retail wallet). This is a submodel, so it does not
register the whole Account variant in the catalog. It includes the AccountCreated event's
visibility projection; the external event buffer itself is omitted. Previous directory
entries and additional bindings are read even if the account row is absent. A public bare registration
reveals no controller, so its ID is admitted by its class alone: a single-key ID by the
clear-curve check, a protocol ID only in the initial genesis, and never a multisig ID; it pays no
implicit-creation fee and writes no controller record. -/

namespace Iroha.Isi.Registry.LifecycleAccount
open Iroha.Isi.Registry.Metadata (Guards Context checks checks_ok checks_within put Reach)
open Iroha.Isi.Registry.LifecycleAccountHistory (History precheck)

abbrev Fields := List (String × String)
abbrev ScopeKey := Nat × String

structure Identity where
  account : AccountId
  metadata : Fields
  uaid : Option Nat
  opaqueIds : List Nat

structure Corridor where
  policy : String
  srcSpace : Nat
  srcDef : AssetDefId
  dstSpace : Nat
  dstDef : AssetDefId

structure GenesisCrypto where
  header : Nat
  policy : List Nat
  parameter : String
  deriving DecidableEq

structure DirectoryEntry where
  spaces : List Nat
  keys : List ScopeKey
  deriving Inhabited

structure State where
  context : Context
  header : Nat
  source : Option GenesisCrypto
  beforePolicy : Option (List Nat)
  currentPolicy : Option (List Nat)
  currentParam : Option String
  /-- `AccountId::class`. -/
  accountClass : AccountId → Iroha.Isi.Asset.Admission.AccountClass
  /-- `is_initial_genesis_context`. -/
  initialGenesis : Bool
  history : History
  retiredRetail : AccountId → Bool
  /-- Absence, or the decoded custom parameter with its actual parameter identity. -/
  fx : Option (String × Option (List Corridor))
  network : Nat
  fxEscrow : Nat → Corridor → AssetDefId → AccountId
  sccpEscrows : List AccountId
  uaidAccounts : Nat → Option AccountId
  details : AccountId → Option Identity
  /-- Alias projection pairs taken from World::bound_account_aliases. -/
  additional : AccountId → List (Nat × Option String)
  directory : AccountId → Option DirectoryEntry
  scopeAccounts : ScopeKey → AccountId → Bool
  scopeCounts : ScopeKey → Option Nat

def reserved (fields : Fields) : Bool :=
  ["asset_transfer_controls", "retail_fee_enrollment", "contract_deploy_nonce"].any fun key =>
    fields.any (fun (k, _) => k == key)

def crypto (s : State) : Option (List Nat) := do
  let some g := s.source | s.beforePolicy
  if g.header == s.header && s.currentPolicy == some g.policy &&
     s.currentParam == some g.parameter then s.currentPolicy else none

/-- `ensure_registration_controller` without a controller. -/
def classGuards (s : State) (policy : List Nat) (a : AccountId) : Guards :=
  match s.accountClass a with
  | .protocol => [(s.initialGenesis, .policy)]
  | .singleKey alg => [(alg.isSome, .malformed), (alg.any policy.contains, .policy)]
  | .multisig => [(false, .policy)]

/-- `precheck_account_bindings` is also required for a derived contract subject. -/
def bindingGuards (s : State) (i : Identity) : Guards :=
  let graphResult := precheck s.history i.account
  let graphGuards : Guards := match graphResult with | .ok _ => [] | .error e => [(false,e)]
  let fxGuards : Guards := match s.fx with
    | none => []
    | some (id, rows) =>
      [(id == "iroha:fx_corridor_policies", .malformed), (rows.isSome, .malformed),
       (!(rows.getD []).any (fun r => s.fxEscrow s.network r r.dstDef == i.account), .policy)]
  [(!s.retiredRetail i.account, .policy)] ++
    graphGuards ++ fxGuards ++ [(!s.sccpEscrows.contains i.account, .policy)] ++
    match i.uaid with
    | none => [(i.opaqueIds.isEmpty, .policy)]
    | some id => [((s.uaidAccounts id).isNone, .alreadyExists)]

/-- `precheck_register_account`: the duplicate check precedes the policy read. -/
def identityGuards (w : World State) (i : Identity) : Guards :=
  let s := w.fam
  let policy := crypto s
  [(!reserved i.metadata, .policy), (!w.ledger.account i.account, .alreadyExists),
    (policy.isSome, .policy)] ++ classGuards s (policy.getD []) i.account ++
    bindingGuards s i

def bare (a : AccountId) (m : Fields) : Identity := ⟨a, m, none, []⟩

def image (s : State) (a : AccountId) : DirectoryEntry :=
  let aliases := s.additional a
  ⟨(0 :: aliases.map Prod.fst).eraseDups,
   (aliases.filterMap fun (ds, d) => d.map (ds, ·)).eraseDups⟩

def insertRow (s : State) (a : AccountId) (m : Fields) : State :=
  {s with details := put s.details a (some (bare a m))}

/-- The visibility projection of the AccountCreated event for a bare account. -/
def notifyCreated (s : State) (a : AccountId) : State :=
  let next := image s a
  let oldKeys := ((s.directory a).getD default).keys
  let dropped := fun k => oldKeys.contains k && !next.keys.contains k
  let added := fun k => !oldKeys.contains k && next.keys.contains k
  {s with directory := put s.directory a (some next),
          scopeAccounts := fun k => if dropped k then put (s.scopeAccounts k) a false
            else if added k then put (s.scopeAccounts k) a true else s.scopeAccounts k,
          scopeCounts := fun k =>
            if dropped k && s.scopeAccounts k a then
              let n := (s.scopeCounts k).getD 0
              if n == 1 then none else some (n-1)
            else if added k && !s.scopeAccounts k a then some ((s.scopeCounts k).getD 0 + 1)
            else s.scopeCounts k}

def insertBare (s : State) (a : AccountId) (m : Fields) : State :=
  notifyCreated (insertRow s a m) a

/-- This specialization fixes the three optional account extensions and a fresh retail key.
The Initial and native handlers test the reserved keys independently. -/
def execBare (_authority a : AccountId) (m : Fields) : Prog State Unit := do
  let w ← view
  require (!reserved m) .unauthorized
  checks (identityGuards w (bare a m))
  checks (m.map fun (_,v) => (w.fam.context.fits v, .policy))
  ledger (.account a true)
  setFam (insertBare w.fam a m)

def afterBare (w : World State) (a : AccountId) (m : Fields) : World State :=
  {w with ledger := {w.ledger with account := put w.ledger.account a true},
          fam := insertBare w.fam a m}

def admitted (w : World State) (a : AccountId) (m : Fields) : Prop :=
  reserved m = false ∧ (∀ g ∈ identityGuards w (bare a m), g.1 = true) ∧
    ∀ kv ∈ m, w.fam.context.fits kv.2 = true

theorem bare_ok (who a : AccountId) (m : Fields) (w w' : World State) :
    (execBare who a m).run w = .ok ((),w') ↔ admitted w a m ∧ w' = afterBare w a m := by
  isi_ok [execBare, admitted, afterBare, checks_ok, LedgerEvent.apply, Except.ok.injEq, List.forall_mem_map]
  rfl

theorem bare_within (who a : AccountId) (m : Fields) :
    (execBare who a m).Within {fam := true, registers := true} := by
  unfold execBare
  effects [checks_within]

theorem bare_permissionless (who a : AccountId) (w : World State) (m : Fields)
    (h : admitted w a m) : ∃ v, (execBare who a m).run w = .ok ((),v) :=
  ⟨_, (bare_ok ..).2 ⟨h,rfl⟩⟩

/-- Only initial genesis may publicly register a controllerless protocol ID. -/
theorem bare_protocol_requires_genesis {who a m} {u v : World State}
    (hp : u.fam.accountClass a = .protocol)
    (h : (execBare who a m).run u = .ok ((),v)) : u.fam.initialGenesis = true := by
  have guards := ((bare_ok ..).1 h).1.2.1
  exact guards (u.fam.initialGenesis, .policy) (by simp [identityGuards,bare,classGuards,hp])

theorem bare_no_replay {who a m} {u v : World State} (h : (execBare who a m).run u = .ok ((),v))
    (other : AccountId) (m' : Fields) :
    ∀ x, (execBare other a m').run v ≠ .ok ((),x) := by
  obtain ⟨_,rfl⟩ := (bare_ok ..).1 h
  intro x h'
  have guards := ((bare_ok ..).1 h').1.2.1
  have absurd := guards (false, .alreadyExists) (by simp [identityGuards, afterBare, bare, put])
  cases absurd

end Iroha.Isi.Registry.LifecycleAccount
