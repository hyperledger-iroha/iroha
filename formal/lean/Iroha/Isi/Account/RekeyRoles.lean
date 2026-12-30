import Iroha.Isi.Registry.PermissionMutations
import Iroha.Isi.Account.AliasDirectory

/-! Role reconciliation inside native multisig replacement. These nested native calls use the
role handlers directly; the Initial executor's checks apply to the outer transaction. Role cache
invalidations and permission epochs are included by PermissionMutations. -/
namespace Iroha.Isi.Account.Rekey.Roles
open Iroha.Isi.Registry.Permissions (State Cmd member bounds)
open Iroha.Isi.Registry.Metadata (checks checks_ok checks_within)
open Iroha.Isi.Account.Alias (Check check need)

abbrev W := World State
abbrev RoleName := Option Nat → AccountId → RoleId

def roleMember (w : W) (a : AccountId) (r : RoleId) : Bool :=
  w.ledger.account a && member w.authz r a

/-- A nested grant, revoke, or empty role registration applies only the native handler. -/
def applyNative (who : AccountId) (c : Cmd) (w : W) : Check W := do
  for (b,e) in c.native w who do check b e
  return c.after w

def grant (w : W) (who a : AccountId) (role : RoleId) : Check W :=
  if roleMember w a role then .ok w else applyNative who (.membership true a role) w

def revoke (w : W) (who a : AccountId) (role : RoleId) : Check W :=
  if roleMember w a role then applyNative who (.membership false a role) w else .ok w

def ensureRole (w : W) (owner : AccountId) (role : RoleId) (delegates : List AccountId) : Check W := do
  if (w.authz.rolePerms role).isNone then return ← applyNative owner (.register role owner []) w
  if roleMember w owner role then return w
  let mut state := w
  for d in delegates do
    if d != owner && roleMember state d role then
      state ← applyNative d (.membership true owner role) state
      if roleMember state owner role then return state
  throw .unauthorized

def resolve (w : W) (members : List AccountId) : Check (List AccountId) := do
  let ms := members.eraseDups
  for a in ms do check (w.ledger.account a) .notFound
  return ms

def configure (role : RoleName) (w : W) (owner active : AccountId)
    (home : Option Nat) (members : List AccountId) : Check W := do
  let members ← resolve w members
  let multisig := role home active
  let mut state ← ensureRole w owner multisig members
  state ← grant state owner active multisig
  for signer in members do
    let signatory := role home signer
    state ← ensureRole state owner signatory [signer,active]
    state ← grant state owner signer signatory
    state ← grant state owner active signatory
    state ← grant state owner signer multisig
  return state

def removePrior (role : RoleName) (w : W) (who active : AccountId) (home : Option Nat)
    (previous next : List AccountId) (ceases : Bool) : Check W := do
  let multisig := role home active
  let mut state := w
  for old in previous do
    if !next.contains old then
      state ← revoke state who old multisig
      state ← revoke state who active (role home old)
  if ceases then state ← revoke state who active multisig
  return state

/-- All successful role operations have only authz and family effects. The ledger is framed. -/
def commit (plan : W → Check W) : Prog State Unit := do
  let w ← view
  let z ← Alias.readResult (plan w)
  setAuthz z.authz
  setFam z.fam

theorem commit_ok (p : W → Check W) (w z : W) {u : Unit} :
    (commit p).run w = .ok (u,z) ↔ ∃ t, p w = .ok t ∧ z = ⟨w.ledger,t.authz,t.fam⟩ := by
  isi_ok [commit,Alias.readResult_ok]

theorem commit_within (p : W → Check W) : (commit p).Within bounds := by
  unfold commit
  effects [Alias.readResult_within]

theorem grant_present (w : W) (who a : AccountId) (r : RoleId) (present : roleMember w a r = true) :
    grant w who a r = .ok w := by simp [grant,present]

theorem revoke_absent (w : W) (who a : AccountId) (r : RoleId) (absent : roleMember w a r = false) :
    revoke w who a r = .ok w := by simp [revoke,absent]

end Iroha.Isi.Account.Rekey.Roles
