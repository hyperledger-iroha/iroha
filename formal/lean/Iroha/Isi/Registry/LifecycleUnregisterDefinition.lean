import Iroha.Isi.Registry.LifecycleRetirement

/-! Consensus-world projection of asset-definition retirement when the local execution attempt
completes. The Initial rule and all retained-object guards precede permission and quantity
mutations. The separately owned FastPQ allocation, journal and candidate archive observe the
operation and are outside the state of this projection. `LifecycleDefinitionCatalog` registers it. -/
namespace Iroha.Isi.Registry.LifecycleUnregisterDefinition
open Metadata (Guards checks checks_ok checks_within)
open LifecycleRetirement (State suffix after accepted budget suffix_ok suffix_within)

def authorityWorld (w : World State) : World LifecycleRetention.First :=
  let owner := fun d => (w.fam.rows d).map LifecycleDefinition.Details.owner
  ⟨w.ledger,w.authz,⟨w.fam.first,owner⟩⟩

def guards (w : World State) (a : AccountId) (d : AssetDefId) : Guards :=
  LifecycleRetention.firstGuards d a (authorityWorld w) ++
    LifecycleModeration.guard w.fam.moderation w.ledger d ++
    LifecycleRetention.feesAndFx w.fam.fees d ++
    LifecycleReserveRetention.guards w.fam.reserves d ++
    LifecycleRetention.lastGuards w.fam.last d

def completed (a : AccountId) (d : AssetDefId) : Prog State Unit := do
  let w ← view
  checks (guards w a d)
  suffix d

theorem completed_ok (a d) (w v : World State) : (completed a d).run w = .ok ((),v) ↔
    (∀ g ∈ guards w a d, g.1 = true) ∧ accepted w d ∧ v = after w d := by
  isi_ok [completed,checks_ok,suffix_ok]

theorem completed_within (a d) : (completed a d).Within budget := by
  unfold completed
  refine Prog.Within.bind Prog.Within.view (fun w => ?_)
  exact Prog.Within.bind (checks_within (guards w a d)) (fun _ => suffix_within d)

theorem authorized {a d w v} (h : (completed a d).run w = .ok ((),v)) :
    w.fam.first.context.genesis = true ∨ (w.fam.rows d).map LifecycleDefinition.Details.owner = some a ∨
    w.ledger.account a = true ∧ w.authz.holds a (LifecycleRetention.token d) = true := by
  apply LifecycleRetention.first_authority (w := authorityWorld w) (v := authorityWorld w)
  apply (LifecycleRetention.first_ok ..).2
  exact ⟨fun g hg => ((completed_ok ..).1 h).1 g (by simp [guards,hg]),rfl⟩

theorem suffix_of_completed {a d w v} (h : (completed a d).run w = .ok ((),v)) :
    (suffix d).run w = .ok ((),v) :=
  (suffix_ok ..).2 ((completed_ok ..).1 h).2

theorem permissions_exact {a d w v} (h : (completed a d).run w = .ok ((),v)) (b : AccountId) (p : Perm) :
    v.authz.holds b p = true ↔ w.authz.holds b p = true ∧
      LifecycleRetirement.associated w.fam.decodeScope d p = false :=
  LifecycleRetirement.suffix_permissions (suffix_of_completed h) b p

theorem conservation {a d w v} (h : (completed a d).run w = .ok ((),v)) :
    (v.ledger.supply d = 0 ∧ ∀ k, k.definition = d → v.ledger.bal k = none) ∧
    ∀ k, k.definition ≠ d →
      v.ledger.bal k = w.ledger.bal k ∧ v.ledger.supply k.definition = w.ledger.supply k.definition :=
  ⟨LifecycleRetirement.erased_supply (suffix_of_completed h),
    fun k ne => LifecycleRetirement.other_balances (suffix_of_completed h) k ne⟩

inductive Step : World State → World State → Prop
  | retire (a d) (h : (completed a d).run w = .ok ((),v)) : Step w v

/-- A finite succession of retirements cannot create an effective permission. -/
theorem reachable_no_new_permissions {w v} (h : Metadata.Reach Step w v) (a : AccountId) (p : Perm) :
    v.authz.holds a p = true → w.authz.holds a p = true := by
  induction h with
  | refl => exact id
  | next _ step ih =>
    cases step with
    | retire _ _ ok => exact fun hp => ih ((permissions_exact ok a p).1 hp).1

end Iroha.Isi.Registry.LifecycleUnregisterDefinition
