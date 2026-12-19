import Iroha.Isi.Registry.PermissionMutations
import Iroha.Isi.Registry.MultisigIdentity

/-! Native role configuration shared by custom registration and controller replacement.
Each action reads the overlay left by the previous action. The executor's external
reserved-role admission check does not run on these internal native calls. -/
namespace Iroha.Isi.Registry.MultisigRoleConfig
open Metadata
open Permissions (Cmd State member)

/-- The actor's canonical account must resolve before its roles are inspected. -/
def holds (w : World State) (r : RoleId) (a : AccountId) := w.ledger.account a && member w.authz r a

inductive Act where
  | ensure (owner : AccountId) (r : RoleId) (delegates : List AccountId)
  | give (owner target : AccountId) (r : RoleId)
  | take (authority target : AccountId) (r : RoleId)

/-- The same native guard list and successor as the permission instruction, including its
per-role service guards, epoch updates, and authorization-summary invalidation. -/
def native (w : World State) (actor : AccountId) (cmd : Cmd) : Guards × World State :=
  (cmd.native w actor, cmd.after w)

def step (w : World State) : Act → Guards × World State
  | .ensure owner r ds =>
    if (w.authz.rolePerms r).isNone then native w owner (.register r owner [])
    else if holds w r owner then ([],w)
    else match ds.find? (fun d => d != owner && holds w r d) with
      | none => ([(false,.unauthorized)],w)
      | some d =>
        let (gs,v) := native w d (.membership true owner r)
        (gs ++ [(holds v r owner,.unauthorized)],v)
  | .give owner a r => if holds w r a then ([],w) else native w owner (.membership true a r)
  | .take actor a r => if holds w r a then native w actor (.membership false a r) else ([],w)

def sequence (w : World State) : List Act → Guards × World State
  | [] => ([],w)
  | x :: xs =>
    let (gs,v) := step w x
    let (rest,u) := sequence v xs
    (gs ++ rest,u)

def members (r : MultisigIdentity.Row) := (r.spec.members.map Prod.fst).eraseDups

def configure (c : MultisigIdentity.Codecs) (n : MultisigIdentity.Names) (r : MultisigIdentity.Row)
    (owner : AccountId) : List Act :=
  let role := MultisigIdentity.role c n r.home
  let ms := role r.account
  let ds := members r
  [.ensure owner ms ds,.give owner r.account ms] ++ ds.flatMap (fun a =>
    let sr := role a
    [.ensure owner sr [a,r.account],.give owner a sr,.give owner r.account sr,.give owner a ms])

def resolve (w : World State) (r : MultisigIdentity.Row) : Guards :=
  (members r).map (fun a => (w.ledger.account a,Err.notFound))

def perform (actions : List Act) : Prog State Unit := do
  let w ← view
  let (gs,v) := sequence w actions
  checks gs
  setAuthz v.authz
  setFam v.fam

theorem step_ledger (w : World State) (x : Act) : (step w x).2.ledger = w.ledger := by
  cases x <;> simp only [step] <;> repeat' split
  all_goals first | rfl | apply Permissions.after_ledger

theorem sequence_ledger (w : World State) (xs : List Act) : (sequence w xs).2.ledger = w.ledger := by
  induction xs generalizing w with
  | nil => rfl
  | cons x xs ih => exact (ih (step w x).2).trans (step_ledger w x)

theorem perform_ok (xs) (w v : World State) {u : Unit} : (perform xs).run w = .ok (u,v) ↔
    (∀ g ∈ (sequence w xs).1, g.1 = true) ∧ v = (sequence w xs).2 := by
  have same : {w with fam := (sequence w xs).2.fam, authz := (sequence w xs).2.authz} =
      (sequence w xs).2 := by rw [← sequence_ledger w xs]
  cases u; isi_ok [perform, checks_ok,same]

theorem perform_within (xs) : (perform xs).Within Permissions.bounds := by
  unfold perform; effects [checks_within]

theorem absent_role_owner (w : World State) (a : AccountId) (r : RoleId) (ds)
    (hr : w.authz.rolePerms r = none) :
    ((step w (.ensure a r ds)).2.authz.rolePerms r = some []) ∧
      member (step w (.ensure a r ds)).2.authz r a = true := by
  simp [step,native,hr,Cmd.after,Permissions.setContents,Permissions.setMember,member]

end Iroha.Isi.Registry.MultisigRoleConfig
