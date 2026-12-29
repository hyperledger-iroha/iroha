import FastpqTransferDispatch

/-! The Initial executor tests the submitted source before balance routing.
Without a contract context the runtime subject test returns true. The owner
bypasses account lookup. Other actors need an account even for role grants. -/

-- Rust: crates/iroha_core/src/executor_initial_permission_authority.rs::fn can_transfer_asset(
-- Rust: crates/iroha_core/src/executor_initial_permission_authority.rs::pub(crate) fn valid_contract_runtime_subject_for_admission(
-- Rust: crates/iroha_core/src/executor.rs::fn authority_has_permission(
-- Rust: crates/iroha_core/src/executor.rs::fn authority_has_direct_permission(
namespace Fastpq.Security.InitialPermission
open Iroha Iroha.Isi.Asset Iroha.Isi.Asset.Numeric

def specific (s : AssetKey) : Perm := ⟨"CanTransferAsset", tokenKey s⟩
def byDefinition (s : AssetKey) : Perm := ⟨"CanTransferAssetWithDefinition", [s.definition.id]⟩

/-- Missing role records contribute no permission. -/
def inherited (z : Authz) (rs : List RoleId) (p : Perm) : Bool :=
  rs.any fun r => (z.rolePerms r).any fun ps => ps.contains p

/-- Boolean projection of the ledger grants. The account guard on direct
permissions suffices here. The fallible executor checks existence first. -/
def grant (w : W) (a : AccountId) (p : Perm) : Bool :=
  (w.ledger.account a && (w.authz.direct a).contains p) ||
    inherited w.authz (w.authz.roles a) p

def check (w : W) (a : AccountId) (s : AssetKey) : Bool :=
  s.account == a || grant w a (specific s) || grant w a (byDefinition s)

private theorem splitRoles (z : Authz) (rs : List RoleId) (p q : Perm) :
    (rs.any fun r => (z.rolePerms r).any fun ps => ps.contains p || ps.contains q) =
      (inherited z rs p || inherited z rs q) := by
  unfold inherited
  induction rs with
  | nil => rfl
  | cons r rs ih =>
    rw [List.any_cons, List.any_cons, List.any_cons, ih]
    cases z.rolePerms r <;> simp only [Option.any] <;> grind

/-- Reordering the ledger's direct and role grants into two token lookups
preserves the Boolean answer for every table, including dangling role IDs. -/
theorem agrees (w : W) (a : AccountId) (s : AssetKey) :
    check w a s = sourceAuthority w a s := by
  have symm : (s.account == a) = (a == s.account) := by
    apply Bool.eq_iff_iff.mpr
    rw [beq_iff_eq, beq_iff_eq, eq_comm]
  unfold check sourceAuthority grant specific byDefinition
  dsimp only
  rw [splitRoles, symm]
  grind

/-- MIR bb6–bb7 return immediately for the owner. bb12–bb18 propagate
the first error or grant. Only a negative lookup reaches bb19–bb22. -/
def consult (a : AccountId) (s : AssetKey) (lookup : Perm → Except Err Bool) :
    Except Err Bool :=
  if s.account == a then .ok true
  else
    match lookup (specific s) with
    | .error e => .error e
    | .ok true => .ok true
    | .ok false => lookup (byDefinition s)

theorem owner (s : AssetKey) (lookup) : consult s.account s lookup = .ok true := by
  simp [consult]

theorem first_error {a s lookup e} (other : a ≠ s.account)
    (failed : lookup (specific s) = Except.error e) :
    consult a s lookup = .error e := by
  simp [consult, Ne.symm other, failed]

theorem first_grant {a s lookup} (other : a ≠ s.account)
    (yes : lookup (specific s) = Except.ok true) :
    consult a s lookup = .ok true := by
  simp [consult, Ne.symm other, yes]

theorem fallback {a s lookup} (other : a ≠ s.account)
    (no : lookup (specific s) = Except.ok false) :
    consult a s lookup = lookup (byDefinition s) := by
  simp [consult, Ne.symm other, no]

theorem second_error {a s lookup e} (other : a ≠ s.account)
    (no : lookup (specific s) = Except.ok false)
    (failed : lookup (byDefinition s) = Except.error e) :
    consult a s lookup = .error e :=
  (fallback other no).trans failed

/-- The account read precedes both direct membership and the role loop. -/
def permission (w : W) (a : AccountId) (p : Perm) : Except Err Bool :=
  if w.ledger.account a then
    .ok ((w.authz.direct a).contains p || inherited w.authz (w.authz.roles a) p)
  else .error .notFound

def run (w : W) (a : AccountId) (s : AssetKey) : Except Err Bool :=
  consult a s (permission w a)

theorem outcome (w : W) (a : AccountId) (s : AssetKey) :
    run w a s = if a = s.account ∨ w.ledger.account a = true then
      .ok (check w a s) else .error .notFound := by
  by_cases h : a = s.account
  · subst a
    simp [run, owner, check]
  · cases seen : w.ledger.account a
    · simp [run, consult, permission, h, Ne.symm h, seen]
    · simp only [run, consult, permission, check, grant, seen, h, Ne.symm h,
        beq_iff_eq, Bool.true_and, ↓reduceIte, or_true]
      grind

theorem run_iff {w : W} {a : AccountId} {s : AssetKey} {b : Bool} :
    run w a s = .ok b ↔ (a = s.account ∨ w.ledger.account a = true) ∧ check w a s = b := by
  rw [outcome]
  split <;> simp_all

theorem error_iff {w : W} {a : AccountId} {s : AssetKey} {e : Err} :
    run w a s = .error e ↔ a ≠ s.account ∧ w.ledger.account a = false ∧ e = .notFound := by
  rw [outcome]
  split <;> grind

theorem submitted {w a s key} (h : transferOwner w a s = .ok key) :
    run w a s = .ok true := by
  rw [run_iff, agrees]
  exact ⟨((transferOwner_ok ..).mp h).1, TransferAuthority.submitted h⟩

#print axioms agrees
#print axioms owner
#print axioms first_error
#print axioms first_grant
#print axioms fallback
#print axioms second_error
#print axioms outcome
#print axioms run_iff
#print axioms error_iff
#print axioms submitted

end Fastpq.Security.InitialPermission
