import Iroha.Isi.Registry.DomainBalanceIndex
import Iroha.Isi.Registry.LifecycleRetirement

/-! End of the domain's indexed numeric removal, world.rs. The Rust definition erasure
removes the definition, while its preceding balance erasure visits only selected keys.
This comparison states precisely when the physical balance projection agrees with Core.retire.
It applies independently of an index's reachability from restored consensus state. -/
namespace Iroha.Isi.Registry.LifecycleDomainLedger
open LifecycleRetirement (retiredLedger)

/-- Physical balance map after the indexed calls to remove_asset and remove_asset_definition_entry. -/
def physical (l : Ledger) (keys : List AssetKey) : AssetKey → Option Nat :=
  (Teardown.afterKeys keys l).bal

theorem alignment (l : Ledger) (keys : List AssetKey) (d : AssetDefId) :
    physical l keys = (retiredLedger (Teardown.afterKeys keys l) d).bal ↔
    ∀ k, k.definition = d → (l.bal k).isSome = true → k ∈ keys := by
  constructor
  · intro he k hd existsRow
    have hp := congrFun he k
    by_cases by_contra_mem : k ∈ keys
    · exact by_contra_mem
    · have noneRow : l.bal k = none := by
        simpa [physical,retiredLedger,hd,Teardown.exact_bal,by_contra_mem] using hp
      simp [noneRow] at existsRow
  · intro cover
    funext k
    by_cases hd : k.definition = d
    · cases hr : l.bal k with
      | none => simp [physical,retiredLedger,Teardown.exact_bal,hd,hr]
      | some q => simp [physical,retiredLedger,Teardown.exact_bal,hd,cover k hd (by simp [hr])]
    · simp [physical,retiredLedger,hd]

/-- No permissions, ownerships or source account memberships are needed for this condition:
a stale index can agree with other stale indexes without accounting for every physical row. -/
theorem agrees_on_complete_index {keys : List AssetKey} {l : Ledger} {d : AssetDefId}
    (complete : ∀ k, k.definition = d → (l.bal k).isSome = true → k ∈ keys) :
    physical l keys = (retiredLedger (Teardown.afterKeys keys l) d).bal :=
  (alignment l keys d).2 complete

theorem preserves_outside {l : Ledger} {keys : List AssetKey} (k : AssetKey) (h : k ∉ keys) :
    physical l keys k = l.bal k := by simp [physical,Teardown.exact_bal,h]

theorem supply_loss {l keys d} (nd : List.Nodup keys) (ok : Teardown.CanRemove keys l) :
    (Teardown.afterKeys keys l).supply d + l.total d keys = l.supply d :=
  Teardown.exact_supply keys l d nd ok

end Iroha.Isi.Registry.LifecycleDomainLedger
