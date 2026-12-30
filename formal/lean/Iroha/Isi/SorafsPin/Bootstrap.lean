import Iroha.Isi.SorafsPin.Common

/-!
# SoraFS bootstrap repair

`ApplySorafsRepairV1`. The certificate's committee signatures were verified when the transaction was
admitted (`sorafs_repair_entrypoint`); plan and payload digests, council and envelope validation are
opaque. The once-only boundary, every emptiness check, every owner, admission row, grant and role is
concrete. `grantees` and `roleIds` index the permission tables the handler scans.
-/

namespace Iroha.Isi.SorafsPin.Bootstrap

structure Provider where
  /-- The envelope's provider identity. -/
  provider : Option Nat
  owner : AccountId
  /-- The envelope decodes, names revision one and satisfies the council's claim now. -/
  envelopeOk : Bool
  /-- Encoded history row length. -/
  bytes : Nat

structure Grant where
  account : AccountId
  perm : Perm
  /-- Provider scope of a scoped permission. -/
  provider : Option Nat
  /-- Allowlisted name with its exact canonical payload. -/
  canonical : Bool

structure Payload where
  digest : Nat
  council : Nat
  /-- The council policy validates for this network at revision one. -/
  councilOk : Bool
  councilBytes : Nat
  providers : List Provider
  grants : List Grant
  operators : List AccountId

structure Plan where
  id : Nat
  successor : Nat
  height : Nat
  payload : Payload
  roster : Nat

structure Record where
  height : Nat
  recordedMs : Nat
  session : Nat
  digest : Nat
  roster : Nat

structure Admission where
  council : Option Nat := none
  heads : List (Nat × AccountId) := []
  count : Nat := 0
  bytes : Nat := 0

structure State where
  /-- The exceptional signed boundary of the executing entry. -/
  entrypoint : Option Nat
  selection : Nat
  height : Nat
  nowMs : Nat
  record : Option Record
  certificate : Option Nat
  admission : Admission
  owners : Nat → Option AccountId
  /-- The provider has Musubi locations. -/
  located : Nat → Bool
  /-- The Parliament authority services own the protected permissions. -/
  protectedOwner : Bool
  grantees : List AccountId
  roleIds : List RoleId
  compliance : RoleId

def maxProviders : Nat := 4096
def historyMaxBytes : Nat := 134217728
def protectedNames : List String :=
  ["CanCompleteSorafsReplicationOrder", "CanSetSorafsReservePolicy", "CanUpsertSorafsProviderCredit"]

def Admission.isEmpty (x : Admission) : Bool :=
  x.council.isNone && x.heads.isEmpty && x.count == 0 && x.bytes == 0

/-- Retained admission history budget: two rows and fixed overhead. -/
def Admission.charge (x : Admission) (n : Nat) : Option Admission :=
  if x.bytes + (2 * n + 64) ≤ historyMaxBytes then some { x with bytes := x.bytes + (2 * n + 64) } else none

def timeOk (s : State) : Bool := decide (s.nowMs ≠ 0) && decide (s.nowMs ≠ u64Max)

/-- `Admission(ConfigureCouncil)` on the empty journal. -/
def configure (x : Admission) (p : Payload) : Option Admission :=
  if p.councilOk then (x.charge p.councilBytes).map (fun y => { y with council := some p.council }) else none

/-- Bind the owner of a new provider and admit its envelope. -/
def admit (x : Admission) (owners : Nat → Option AccountId) (e : Provider) :
    Option (Admission × (Nat → Option AccountId)) :=
  match e.provider with
  | none => none
  | some p =>
    let owners' : Nat → Option AccountId :=
      if owners p = none then fun q => if q = p then some e.owner else owners q else owners
    if x.heads.any (fun h => h.1 == p) = false ∧ e.envelopeOk = true ∧ x.count + 1 ≤ maxProviders then
      ((x.charge e.bytes).bind (fun y => (owners' p).map (fun o =>
        ({ y with heads := y.heads ++ [(p, o)], count := y.count + 1 }, owners'))))
    else none

def admitAll : List Provider → Admission → (Nat → Option AccountId) →
    Option (Admission × (Nat → Option AccountId))
  | [], x, o => some (x, o)
  | e :: es, x, o => (admit x o e).bind (fun y => admitAll es y.1 y.2)

/-- Strictly increasing provider identities; the last one seen is threaded through. -/
def ordered : Option Nat → List Provider → Bool
  | _, [] => true
  | last, e :: es =>
    match e.provider with
    | none => false
    | some p => last.all (fun l => decide (l < p)) && ordered (some p) es

/-- Every provider entry fills an empty root. -/
def providersOk (l : Ledger) (s : State) (es : List Provider) : Bool :=
  ordered none es && es.all (fun e => l.account e.owner && e.provider.any (fun p =>
    (s.owners p).all (· == e.owner) && ((s.owners p).isSome || !s.located p)))

/-- The provider scope of a grant lies inside this bootstrap. -/
def grantOk (l : Ledger) (es : List Provider) (g : Grant) : Bool :=
  l.account g.account && g.canonical && g.provider.all (fun p => es.any (fun e => e.provider == some p))

def named (gs : List Grant) (p : Perm) : Bool := gs.any (fun g => g.perm.name == p.name)

/-- No granted permission name has a direct or role holder. -/
def unheld (z : Authz) (s : State) (gs : List Grant) : Bool :=
  s.grantees.all (fun a => !(z.direct a).any (named gs)) &&
  s.roleIds.all (fun r => !((z.rolePerms r).getD []).any (named gs))

def operatorsOk (l : Ledger) (z : Authz) (s : State) (p : Payload) : Bool :=
  p.operators.isEmpty || ((z.rolePerms s.compliance).isNone && p.operators.all l.account)

/-- `check_uninitialized`. -/
def uninitialized (w : World State) (p : Payload) : Bool :=
  w.fam.certificate.isNone && w.fam.admission.isEmpty && providersOk w.ledger w.fam p.providers &&
  p.grants.all (grantOk w.ledger p.providers) && unheld w.authz w.fam p.grants &&
  operatorsOk w.ledger w.authz w.fam p

def addPerm (z : Authz) (a : AccountId) (p : Perm) : Authz :=
  { z with direct := fun b => if b = a then p :: z.direct a else z.direct b }

def addRole (z : Authz) (a : AccountId) (r : RoleId) : Authz :=
  { z with roles := fun b => if b = a then r :: z.roles a else z.roles b }

/-- `Grant::account_permission` for an allowlisted permission. -/
def grant (l : Ledger) (owned : Bool) (z : Authz) (g : Grant) : Option Authz :=
  if (owned && protectedNames.contains g.perm.name) = false ∧ l.account g.account = true ∧
      (z.direct g.account).contains g.perm = false then some (addPerm z g.account g.perm)
  else none

def grantAll (l : Ledger) (owned : Bool) : List Grant → Authz → Option Authz
  | [], z => some z
  | g :: gs, z => (grant l owned z g).bind (grantAll l owned gs)

def roleAll (l : Ledger) (r : RoleId) : List AccountId → Authz → Option Authz
  | [], z => some z
  | a :: as, z =>
    if l.account a = true ∧ (z.roles a).contains r = false then roleAll l r as (addRole z a r) else none

/-- Register the permissionless compliance role and grant it to every operator. -/
def operators (l : Ledger) (s : State) (ops : List AccountId) (z : Authz) : Option Authz :=
  if ops.isEmpty then some z else
  if s.protectedOwner = true ∨ z.rolePerms s.compliance ≠ none then none else
  roleAll l s.compliance ops
    { z with rolePerms := fun r => if r = s.compliance then some [] else z.rolePerms r }

/-- The exact unconsumed signed boundary. -/
def boundary (s : State) (p : Plan) : Bool :=
  s.entrypoint == some p.id && s.selection == p.successor && s.height == p.height && s.record.isNone

/-- Admissions and permissions after the whole payload. -/
def effect (w : World State) (p : Payload) :
    Option ((Admission × (Nat → Option AccountId)) × Authz) :=
  (configure w.fam.admission p).bind (fun x =>
    (admitAll p.providers x w.fam.owners).bind (fun y =>
      (grantAll w.ledger w.fam.protectedOwner p.grants w.authz).bind (fun z =>
        (operators w.ledger w.fam p.operators z).map (fun z' => (y, z')))))

def applied (s : State) (p : Plan) (y : Admission × (Nat → Option AccountId)) : State :=
  { s with
    admission := y.1
    owners := y.2
    record := some ⟨s.height, s.nowMs, p.id, p.payload.digest, p.roster⟩
    certificate := some p.id }

/-- `ApplySorafsRepairV1`; the submitting account plays no role. -/
def Apply.exec (p : Plan) (_a : AccountId) : Prog State Unit := do
  let w ← view
  require (boundary w.fam p) .unauthorized
  require (uninitialized w p.payload) .policy
  require (timeOk w.fam) .policy
  let x ← expect (effect w p.payload) .policy
  setAuthz x.2
  setFam (applied w.fam p x.1)

structure Apply.Guards (w : World State) (p : Plan)
    (x : (Admission × (Nat → Option AccountId)) × Authz) : Prop where
  boundary : boundary w.fam p = true
  empty : uninitialized w p.payload = true
  time : timeOk w.fam = true
  effect : effect w p.payload = some x

theorem Apply.exec_ok_iff (p : Plan) (a : AccountId) (w w' : World State) :
    (Apply.exec p a).run w = .ok ((), w') ↔ ∃ x, Apply.Guards w p x ∧
      w' = { w with authz := x.2, fam := applied w.fam p x.1 } := by
  isi_ok [Apply.exec]
  constructor
  · rintro ⟨h1, h2, h3, x, h4, h5⟩; exact ⟨x, ⟨h1, h2, h3, h4⟩, h5⟩
  · rintro ⟨x, ⟨h1, h2, h3, h4⟩, h5⟩; exact ⟨h1, h2, h3, x, h4, h5⟩

theorem Apply.exec_within (p : Plan) (a : AccountId) :
    (Apply.exec p a).Within { fam := true, authz := true } := by
  unfold Apply.exec; effects

end Iroha.Isi.SorafsPin.Bootstrap
