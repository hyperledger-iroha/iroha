import Iroha.Isi.Account.AliasClassify

/-! Resource creation/repair and the three idempotent alias grants. The account registration
is the aliasless, UAID-less, empty-metadata specialization supplied to `Register<Account>`.
Its created event refreshes the scope projection after reopening the retained retail wallet.
The external AccountCreated, DomainCreated and PermissionAdded event payloads are omitted. -/
namespace Iroha.Isi.Account.Alias.Ensure
open Iroha.Isi.Registry

def rentLens : Lens State Rent.State where
  get := State.rent
  put s r := {s with rent := r}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

def maintenanceLens : Lens State Iroha.Isi.Asset.Maintenance.State where
  get s := s.rent.payment.maintenance
  put s m := {s with rent := {s.rent with payment := {s.rent.payment with maintenance := m}}}
  get_put := by intros; rfl
  put_put := by intros; rfl
  put_get := by intros; rfl

/-- `precheck_register_account` without a controller: the duplicate check, then the class of
the ID under the committed policy (`ensure_registration_controller`). -/
def registerChecks (w : World State) (a : AccountId) : Check Unit := do
  let s := w.fam.registration
  check (!w.ledger.account a) .alreadyExists
  let policy ← need (LifecycleAccount.crypto s) .policy
  match s.accountClass a with
  | .protocol => check s.initialGenesis
  | .singleKey alg => check (policy.contains (← need alg .malformed))
  | .multisig => throw .policy
  check (!s.retiredRetail a)
  let edges ← RelayHome.graph w.fam.bindingView a
  check (!(edges.lookup a).isSome)
  if let some (id,bytes) := s.fx then
    check (id == "iroha:fx_corridor_policies") .malformed
    let rows ← need bytes .malformed
    check (!rows.any (fun r => s.fxEscrow s.network r r.dstDef == a))
  check (!s.sccpEscrows.contains a)

def inserted (s : State) (a : AccountId) : State :=
  {s with
    accountKeys := ListSet.insert s.accountKeys a
    registration := {s.registration with details := put s.registration.details a (some (LifecycleAccount.bare a []))}
    bindings := {s.bindings with primaryLabel := put s.bindings.primaryLabel a none, uaid := put s.bindings.uaid a none}}

def refreshed (s : State) (a : AccountId) : State :=
  {s with bindings := refresh s.bindings a true}

def createAccount (a : AccountId) : Prog State Unit := do
  let w ← view
  readResult (registerChecks w a)
  ledger (.account a true)
  modifyFam (inserted · a)
  (Iroha.Isi.Account.Reopen.exec w.fam.reopenSource a).lift maintenanceLens
  modifyFam (refreshed · a)

def trackDomain (s : State) (k : Domain) (owner : AccountId) : State :=
  {s with domainOwners := put s.domainOwners k (ListSet.insert (s.domainOwners k) owner)}

def repairDomain (s : State) (t : Target) (name : String) (owner : AccountId) : Check State := do
  let k := (name,t.space)
  if (s.domains k).isSome then return trackDomain s k owner
  check (s.bindings.validDomain k) .malformed
  check (k != ("genesis","universal"))
  let sel ← s.dir.selector t
  let r ← s.dir.record sel
  let active := r.filter (fun row => row.effective s.dir.now == .active)
  let seed := active.isNone
  match active with
  | some row => check (row.owner == owner)
  | none => check s.blockHashesEmpty
  -- The domain constructor has empty metadata. Required endorsement therefore refuses.
  check (!(s.endorsementPolicy k).getD (s.defaultEndorsementQuorum > 0))
  let mut result := trackDomain {s with domains := put s.domains k (some ⟨owner,[],none⟩)} k owner
  if seed then
    let controller ← need (s.controller owner) .malformed
    let row : Record := ⟨sel,s.dir.hash sel,owner,1,[controller],.active,0,0,
      maxTime,maxTime,maxTime,none,[],none⟩
    result := {result with rent := {result.rent with leases := {result.rent.leases with
      directory := Rent.storeRecord s.dir row}}}
  return result

def pii (s : String) : Bool :=
  let digits := s.toList.countP Char.isDigit
  let chars := if s.startsWith "+" then s.toList.drop 1 else s.toList
  chars.all (fun c => c.isDigit || c == '-' || c == '.') && 8 ≤ digits && digits ≤ 15

def bankHome (s : Bindings) (k : Label) : Option Domain := do
  let dom ← (Primary.domainOf s k).toOption.join
  if dom.2 = "sbp" && ["hbl","ubl"].contains dom.1 then some dom else none

def graceEnded (b : ContractBinding) (now : Nat) : Bool :=
  match b.expiry,b.grace with
  | none,none => false
  | none,some _ => true
  | some e,none => now ≥ e
  | some e,some g => g < e || now > g

def repairAccount (w : World State) (r : Resolved) (owner : AccountId) (primary : Bool) :
    Check State := do
  let k := r.label
  let b := w.fam.bindingView
  check (!pii k.name)
  check (w.ledger.account owner) .notFound
  let current := b.primaryLabel owner
  if primary then check (current.all (· == k)) else check (current != some k)
  check ((b.owner k).all (· == owner))
  check ((b.history k).all (fun h => h.active == owner))
  if let some requested := bankHome b k then
    let aliases := ((b.byOwner owner) ++ current.toList).eraseDups
    for other in aliases do
      let resolved ← RelayHome.activeAlias ⟨w.ledger,w.authz,b⟩ other
      if other != k && resolved == some owner then check ((bankHome b other).all (· == requested))
  let conflict := w.fam.contractBindings.any fun c =>
    !graceEnded c b.directory.now && c.name == k.name && c.domain == k.domain &&
    b.directory.byId k.space == some c.space
  check (!conflict)
  let next := bindLabel w.ledger b k owner
  let h ← reassigned next k owner
  let next := replaceHistory next h
  let finalB := if primary && current.isNone then
    {next with primaryLabel := put next.primaryLabel owner (some k)} else next
  return {w.fam with bindings := finalB}

def grantBundle (i : Intent) : Prog State Unit := do
  let w ← view
  require (w.ledger.account i.owner) .notFound
  let ps := w.authz.direct i.owner
  let missing := (bundle i).filter (fun p => !ps.contains p)
  if !missing.isEmpty then
    setAuthz {w.authz with direct := put w.authz.direct i.owner (ps ++ missing)}
    modifyFam fun s => {s with dirtyPermissions := put s.dirtyPermissions i.owner true}

def repair (i : Intent) : Prog State Unit := do
  match i with
  | .dataspace .. => pure ()
  | .domain name _ _ owner =>
    let w ← view
    setFam (← readResult (repairDomain w.fam i.target name owner))
  | .account r owner _ primary =>
    let w ← view
    if !w.ledger.account owner then createAccount owner
    let m ← view
    setFam (← readResult (repairAccount m r owner primary))
  grantBundle i

theorem reopenWithin (src a) :
    ((Iroha.Isi.Account.Reopen.exec src a).lift maintenanceLens).Within Rent.moveEffects := by
  apply Prog.Within.lift
  apply Prog.Within.mono (c := Effects.transfers) (fun _ => rfl) (by decide)
  · intro e; cases e <;> simp [Effects.allows,Effects.transfers,Rent.moveEffects,Iroha.Isi.Asset.Numeric.transferClass]
  · exact Iroha.Isi.Account.Reopen.exec_within _ _

theorem createWithin (a) : (createAccount a).Within Rent.moveEffects := by
  unfold createAccount; effects [readResult_within,reopenWithin]

theorem repairWithin (i) : (repair i).Within Rent.moveEffects := by
  have grant (j) : (grantBundle j).Within Rent.moveEffects := by
    unfold grantBundle; effects
    dsimp; split <;> effects
  cases i <;> unfold repair <;> effects [readResult_within,createWithin,grant]

end Iroha.Isi.Account.Alias.Ensure
