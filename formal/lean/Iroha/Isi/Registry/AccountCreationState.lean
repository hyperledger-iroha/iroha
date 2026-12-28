import Iroha.Isi.Registry.AccountCreationAlias
import Iroha.Isi.Asset.Admission
import Iroha.Isi.Account.RekeyAdmission

/-! Account identity, primary label, UAID and opaque-ID writes. The directory views read the
same account, UAID and continuity rows that registration updates. Payload metadata and opaque
IDs follow their native iteration order. The account ID carries no controller: the registration
admits the ID by its class (`AccountId::class`) and the controller it reveals, and writes that
controller to the record (`specs/account_id_commitment.md` sections 7.1 and 7.3). -/
namespace Iroha.Isi.Registry.AccountCreation
open Iroha.Isi.Account
open Iroha.Isi.Account.Alias
open LifecycleAccount (Corridor GenesisCrypto)

structure Payload extends LifecycleAccount.Identity where
  label : Option Label
  /-- The controller the registration reveals (`NewAccount::controller`). -/
  controller : Option Rekey.Admission.Controller

/-- The canonical controller has distinct members. Their weights do not change the count. -/
def Payload.multisigSize (i : Payload) : Option Nat :=
  match i.controller with
  | some (.multisig _ ms) => some ms.length
  | _ => none

structure State where
  ctx : Metadata.Context
  header : Nat
  genesisSource : Option GenesisCrypto
  beforePolicy : Option (List Nat)
  currentPolicy : Option (List Nat)
  currentParam : Option String
  /-- `AccountId::class`. -/
  accountClass : AccountId → Iroha.Isi.Asset.Admission.AccountClass
  /-- Binding (`AccountId::is_bound_to` is `account c = a`) and key decoding of a controller. -/
  controllers : Rekey.Admission.Codec
  /-- `MultisigPolicy::from_serialized` accepts the threshold and members. -/
  validPolicy : UInt16 → List (Nat × UInt16) → Bool
  /-- `policy_within_record_bound`: the canonical encoding of the policy fits a record. -/
  recordBound : UInt16 → List (Nat × UInt16) → Bool
  /-- `is_initial_genesis_context`. -/
  initialGenesis : Bool
  /-- The account admission chain parameter: absence selects the Rust default, a failed decode
  is an error. -/
  admission : Except Err (Option Iroha.Isi.Asset.Admission.Policy)
  /-- `execution_root_scope` is a data space root. Missing authority fails the read. -/
  privateRoot : Check Bool
  /-- `implicit_account_creations_in_tx`. -/
  createdTx : Nat
  /-- The controller records (`World::account_controllers`). -/
  records : AccountId → Option Rekey.Admission.Controller
  retiredRetail : AccountId → Bool
  fx : Option (String × Option (List Corridor))
  network : Nat
  fxEscrow : Nat → Corridor → AssetDefId → AccountId
  sccpEscrows : List AccountId
  details : AccountId → Option LifecycleAccount.Identity
  opaqueUaid : Nat → Option Nat
  dir : Rekey.Directory.State
  codec : LabelCodec
  maintenance : Iroha.Isi.Asset.Maintenance.State
  reopen : Reopen.PolicySource

def State.crypto (s : State) : Option (List Nat) := do
  let some g := s.genesisSource | s.beforePolicy
  if g.header == s.header && s.currentPolicy == some g.policy &&
     s.currentParam == some g.parameter then s.currentPolicy else none

def bindingWorld (w : World State) : World Bindings := ⟨w.ledger,w.authz,w.fam.dir.bindings⟩

/-- `ensure_revealed_controller_admitted`: `MultisigPolicy::validate_canonical` checks the retained
members in place, then every compact key tag is checked before every algorithm is admitted by
the committed `policy`. The check that this build
implements each algorithm, whose absence defers the transaction and never rejects it, is not
modelled. -/
def revealedAdmitted (s : State) (policy : List Nat) (c : Rekey.Admission.Controller) :
    Check Unit := do
  if let .multisig q ms := c then check (s.validPolicy q ms) .malformed
  let algorithms ← c.keys.mapM fun k => need (s.controllers.algorithm k) .malformed
  check (algorithms.all policy.contains)

/-- `ensure_registration_controller` after its policy read, reading no record: a protocol ID is
registered only by the initial genesis and binds no controller; a single-key ID without a
controller passes the clear-curve check (`ensure_clear_curve_admitted`); a multisig ID requires
its controller; a revealed controller must bind to the ID, then is admitted. -/
def controllerChecks (s : State) (policy : List Nat) (a : AccountId) :
    Option Rekey.Admission.Controller → Check Unit
  | none => match s.accountClass a with
    | .protocol => check s.initialGenesis
    | .singleKey alg => do check (policy.contains (← need alg .malformed))
    | .multisig => throw .policy
  | some c => do
    check (s.accountClass a != .protocol || s.initialGenesis)
    check (s.accountClass a != .protocol) .unauthorized
    check (s.controllers.account c == a) .unauthorized
    revealedAdmitted s policy c

/-- `ensure_account_id_is_not_retired_rekey_predecessor`. -/
def kaigiCheck (s : State) (a : AccountId) : Check Unit := do
  let g ← RelayHome.graph s.dir.bindings a
  check ((g.lookup a).isNone)

def fxCheck (s : State) (a : AccountId) : Check Unit :=
  match s.fx with
  | none => .ok ()
  | some (id,bytes) => do
    check (id == "iroha:fx_corridor_policies") .malformed
    let rows ← need bytes .malformed
    check (!rows.any (fun r => s.fxEscrow s.network r r.dstDef == a))

def uaidCheck (s : State) (i : Payload) : Check Unit :=
  match i.uaid with
  | some u => check ((s.dir.uaidAccounts u).isNone) .alreadyExists
  | none => check i.opaqueIds.isEmpty

/-- The checks of `precheck_register_account` that follow the controller checks. -/
def identityRest (s : State) (i : Payload) : Check Unit := do
  check (!s.retiredRetail i.account)
  kaigiCheck s i.account
  fxCheck s i.account
  check (!s.sccpEscrows.contains i.account)
  uaidCheck s i

/-- `precheck_register_account` up to and including its controller checks. The first check is the
Initial executor's, the second the handler's. A registered ID keeps the duplicate refusal,
whatever controller is supplied. -/
def controllerPrecheck (w : World State) (i : Payload) : Check Unit := do
  let s := w.fam
  check (!LifecycleAccount.reserved i.metadata) .unauthorized
  check (!LifecycleAccount.reserved i.metadata) .policy
  check (!w.ledger.account i.account) .alreadyExists
  let policy ← need s.crypto .policy
  controllerChecks s policy i.account i.controller

/-- `precheck_register_account`. -/
def identityChecks (w : World State) (i : Payload) : Check Unit := do
  controllerPrecheck w i
  identityRest w.fam i

/-- `enforce_metadata_value_sizes`, after the multisig limits. -/
def sizeChecks (s : State) (i : Payload) : Check Unit :=
  check (i.metadata.all fun kv => s.ctx.fits kv.2)

/-- Duplicates inside the request are refused before a collision with a stored binding. -/
def opaqueFresh (s : State) : List Nat → List Nat → Check Unit
  | _, [] => .ok ()
  | seen, k :: rest => do
    check (!seen.contains k)
    check ((s.opaqueUaid k).isNone) .alreadyExists
    opaqueFresh s (k :: seen) rest

def opaqueChecks (s : State) (i : Payload) : Check Unit :=
  if i.uaid.isSome then opaqueFresh s [] i.opaqueIds else .ok ()

def accountsAfter (l : Ledger) (a : AccountId) : Ledger := {l with account := put l.account a true}

/-- `record_account_controller` for a revealed controller: a policy must fit a record, and an
existing record must be the same controller. Its binding check repeats the one of
`controllerChecks` and cannot fail here. -/
def recordChecks (s : State) (i : Payload) : Check Unit :=
  match i.controller with
  | none => .ok ()
  | some c => do
    if let .multisig q ms := c then check (s.recordBound q ms) .malformed
    if let some old := s.records i.account then check (old == c)

/-- Only a missing record is written; an existing one is the same controller. -/
def recorded (s : State) (i : Payload) : State :=
  match i.controller with
  | none => s
  | some c => {s with records := put s.records i.account (some c)}

/-- WorldTransaction scope refresh, followed by the transaction-level AXT refresh when called
before the event. Active manifest hashes exclude the special encoded all-zero sentinel. -/
def rebuildMemberships (s : Rekey.Directory.State) (u : Nat) : Rekey.Directory.State := Id.run do
  let owner := s.uaidAccounts u
  let rows := s.manifests.lookup u
  let bindings := if let some a := owner then (rows.getD []).filterMap fun (d,m) =>
      if m.active && m.hash != 1 then some (d,[a]) else none else []
  let b := {s.bindings with uaidSpaces := put s.bindings.uaidSpaces u bindings}
  let b := match owner,rows with
    | some a, some _ => refresh b a (s.accounts a)
    | _,_ => b
  let keys := if bindings.isEmpty then s.boundKeys.erase u else ListSet.insert s.boundKeys u
  return {s with bindings := b, boundKeys := keys}

/-- The native handler checks collisions again at insertion. The prior purge and absence
checks leave each insertion key absent on this single transaction overlay. -/
def inserted (s : State) (l : Ledger) (i : Payload) (purged : Bindings) : State := Id.run do
  let a := i.account
  let live := accountsAfter l a
  let b := {purged with primaryLabel := put purged.primaryLabel a i.label, uaid := put purged.uaid a i.uaid}
  let mut d := {s.dir with bindings := b, accounts := live.account}
  if let some u := i.uaid then
    d := {d with uaidAccounts := put d.uaidAccounts u (some a)}
    d := Rekey.Directory.axt (rebuildMemberships d u)
  if let some k := i.label then
    d := {d with bindings := bindLabel live d.bindings k a}
  let linked :=  if let some u := i.uaid then
    fun k => if i.opaqueIds.contains k then some u else s.opaqueUaid k else s.opaqueUaid
  if let some k := i.label then
    let h : History := ⟨k,a,[],[]⟩
    d := {d with bindings := replaceHistory d.bindings h}
  return {s with dir := d, details := put s.details a (some i.toIdentity), opaqueUaid := linked}

/-- The AccountCreated notification first rebuilds UAID membership, refreshes the account
scope indexes, then refreshes cached AXT policy. Both event buffers are omitted. The preceding
transaction-level rebuild already installed this slot and lane map. -/
def created (s : State) (i : Payload) : State := Id.run do
  let d := i.uaid.elim s.dir (rebuildMemberships s.dir)
  let d := {d with bindings := refresh d.bindings i.account true}
  if i.uaid.isNone then return {s with dir := d}
  return {s with dir := Rekey.Directory.axt d}

def maintenanceLens : Lens State Iroha.Isi.Asset.Maintenance.State where
  get := State.maintenance
  put s m := {s with maintenance := m}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def source (s : State) : Reopen.PolicySource :=
  {s.reopen with height := s.ctx.height, now := s.dir.time}

end Iroha.Isi.Registry.AccountCreation
