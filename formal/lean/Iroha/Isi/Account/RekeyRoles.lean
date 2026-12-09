import Iroha.Isi.Registry.PermissionMutations
import Iroha.Isi.Account.AliasDirectory

/-! Role-table framing for native multisig changes. Multisig registration, signatory changes
and controller replacement write no role: membership and authority come from the specification
alone (`specs/multisig_proposal_occurrences.md`, Authority). Only the existence of the signatories
is checked here; `commit` frames any role-table plan against the ledger. -/
namespace Iroha.Isi.Account.Rekey.Roles
open Iroha.Isi.Registry.Permissions (State Cmd member bounds)
open Iroha.Isi.Registry.Metadata (checks checks_ok checks_within)
open Iroha.Isi.Account.Alias (Check check need)

abbrev W := World State
abbrev RoleName := Option Nat → AccountId → RoleId

def resolve (w : W) (members : List AccountId) : Check (List AccountId) := do
  let ms := members.eraseDups
  for a in ms do check (w.ledger.account a) .notFound
  return ms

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

end Iroha.Isi.Account.Rekey.Roles
