import Iroha.Core.Catalog

/-!
# Permission and role tables

The lists in `Authz` represent the extensional Rust sets. A separate presence bit records whether
the direct permission table has ever been materialized for the account. Revoking its last token
leaves an existing empty row. The epoch map belongs to the role, and its entries may be absent.
The transaction-local permission cache is modeled as well. Role, membership and permission events
are consensus-visible outputs omitted from these state projections.
-/

namespace Iroha.Isi.Registry.Permissions

structure Summary where
  hydrated : Bool
  registerAuthorities : List AccountId
  executeTriggers : List Nat

def Summary.cleared : Summary := ⟨false, [], []⟩

structure Tables where
  directRow : AccountId → Bool
  epoch : RoleId → Perm → Option Nat
  cache : AccountId → Option Summary

/-- Absent cache entries stay absent, while an existing entry loses both indexes. -/
def Tables.dirty (t : Tables) (affected : AccountId → Bool) : Tables :=
  { t with cache := fun a => if affected a then (t.cache a).map (fun _ => Summary.cleared)
                               else t.cache a }

def member (z : Authz) (r : RoleId) (a : AccountId) : Bool := (z.roles a).contains r

def setDirect (z : Authz) (a : AccountId) (p : Perm) (give : Bool) : Authz :=
  { z with direct := fun b => if b = a then
      (if give then p :: z.direct b else (z.direct b).filter (· != p))
    else z.direct b }

def setMember (z : Authz) (a : AccountId) (r : RoleId) (give : Bool) : Authz :=
  { z with roles := fun b => if b = a then
      (if give then r :: z.roles b else (z.roles b).filter (· != r))
    else z.roles b }

def setContents (z : Authz) (r : RoleId) (ps : List Perm) : Authz :=
  { z with rolePerms := fun u => if u = r then some ps else z.rolePerms u }

/-- Extensional result of revoking each membership before deleting the role row. -/
def deleteRole (z : Authz) (r : RoleId) : Authz :=
  { z with roles := fun a => (z.roles a).filter (· != r)
           rolePerms := fun u => if u = r then none else z.rolePerms u }

def Tables.directChanged (t : Tables) (a : AccountId) (give : Bool) : Tables :=
  { t.dirty (· == a) with directRow := fun b => (give && b == a) || t.directRow b }

def Tables.setEpoch (t : Tables) (r : RoleId) (row : Perm → Option Nat) : Tables :=
  { t with epoch := fun u => if u = r then row else t.epoch u }

/-- Rebuilding a role omits both orphan epochs and zero epochs. -/
def rebuiltEpoch (t : Tables) (r : RoleId) (ps : List Perm) (p : Perm)
    (give : Bool) (height : Nat) (q : Perm) : Option Nat :=
  let value := if p = q then (if give then height else 0)
               else if ps.contains q then (t.epoch r q).getD 0 else 0
  if value = 0 then none else some value

/-- Exact change to one direct permission. The read is independent of other accounts,
role membership and role contents. -/
theorem setDirect_membership (z : Authz) (a b : AccountId) (p q : Perm) (give : Bool) :
    q ∈ (setDirect z a p give).direct b ↔
      (b = a ∧ q = p ∧ give = true) ∨
      (q ∈ z.direct b ∧ (b ≠ a ∨ q ≠ p ∨ give = true)) := by
  by_cases ha : b = a <;> by_cases hp : q = p <;> cases give <;>
    simp [setDirect, ha, hp]

theorem setMember_membership (z : Authz) (a b : AccountId) (r u : RoleId) (give : Bool) :
    u ∈ (setMember z a r give).roles b ↔
      (b = a ∧ u = r ∧ give = true) ∨
      (u ∈ z.roles b ∧ (b ≠ a ∨ u ≠ r ∨ give = true)) := by
  by_cases ha : b = a <;> by_cases hr : u = r <;> cases give <;>
    simp [setMember, ha, hr]

theorem deleted_membership (z : Authz) (r u : RoleId) (a : AccountId) :
    u ∈ (deleteRole z r).roles a ↔ u ∈ z.roles a ∧ u ≠ r := by
  simp [deleteRole]

theorem deleted_holds_subset (z : Authz) (r : RoleId) (a : AccountId) (p : Perm)
    (h : (deleteRole z r).holds a p) : z.holds a p := by
  simp only [Authz.holds, Bool.or_eq_true, List.any_eq_true] at h ⊢
  rcases h with direct | ⟨u, hu, hp⟩
  · exact Or.inl direct
  · obtain ⟨old, ne⟩ := (deleted_membership ..).1 hu
    exact Or.inr ⟨u, old, by simpa [deleteRole, ne] using hp⟩

/-- The target account can only acquire the exact direct token passed to the instruction. -/
theorem direct_other_holds (z : Authz) (a b : AccountId) (p q : Perm) (give : Bool)
    (other : b ≠ a ∨ q ≠ p) :
    (setDirect z a p give).holds b q = z.holds b q := by
  have h : q ∈ (setDirect z a p give).direct b ↔ q ∈ z.direct b := by
    rw [setDirect_membership]
    rcases other with h | h <;> simp [h]
  have e : ((setDirect z a p give).direct b).contains q = (z.direct b).contains q :=
    Bool.eq_iff_iff.mpr (by simpa using h)
  unfold Authz.holds
  rw [e]
  rfl

/-- Return bit of `WorldTransaction::add_account_permission`. The enum-like option distinguishes
a missing BTreeMap row from an existing BTreeSet, including its empty instance. -/
def addAccountPermission (old : Option (List Perm)) (p : Perm) : Bool × List Perm :=
  match old with
  | none => (true, [p])
  | some ps => if ps.contains p then (true, ps) else (false, p :: ps)

/-- Two empty representations receive the same first token, but only the absent-row case
reports that the account already held it. The direct grant instruction ignores this bit. -/
theorem first_grant_return_counterexample (p : Perm) :
    p ∉ (none : Option (List Perm)).getD [] ∧
    addAccountPermission none p = (true, [p]) ∧
    addAccountPermission (some []) p = (false, [p]) := by
  simp [addAccountPermission]

end Iroha.Isi.Registry.Permissions
