import Iroha.Isi.Registry.TeardownLedger
import Iroha.Isi.Registry.MetadataCommon

/-! Index cross-check in Unregister<Domain> before privacy, governance and custody retention
and before the actual removal loop. The Rust checks both holder indexes and compares the union
of selected partitions with the domain asset index. Completeness against the physical balance
table is a separate storage invariant. -/

namespace Iroha.Isi.Registry.DomainBalanceIndex
open Metadata

structure Index where
  definitions : Nat → List AssetDefId
  authoritativeDomain : AssetDefId → Option Nat
  definitionAssets : AssetDefId → List AssetKey
  domainAssets : Nat → List AssetKey
  holders : AssetDefId → List AccountId
  nonzero : AssetDefId → List AccountId

def sameSet [DecidableEq α] (left right : List α) : Bool :=
  left.all right.contains && right.all left.contains

theorem sameSet_iff [DecidableEq α] (left right : List α) :
    sameSet left right = true ↔ ∀ k, k ∈ left ↔ k ∈ right := by
  simp only [sameSet,Bool.and_eq_true,List.all_eq_true,List.contains_iff_mem]
  grind

def perDefinition (s : Index) (l : Ledger) (domain : Nat) (d : AssetDefId) : Guards :=
  let rows := s.definitionAssets d
  [((l.spec d).isSome,.policy), (s.authoritativeDomain d == some domain,.policy)] ++
  rows.flatMap (fun k => [(k.definition == d,.policy), ((l.bal k).isSome,.policy)]) ++
  [(sameSet (s.holders d) (rows.map AssetKey.account) &&
    sameSet (s.nonzero d) ((rows.filter (fun k => l.amount k != 0)).map AssetKey.account),.policy)]

def conditions (w : World Index) (domain : Nat) : Guards :=
  let s := w.fam
  (s.definitions domain).flatMap (perDefinition s w.ledger domain) ++
    [(sameSet (s.domainAssets domain) ((s.definitions domain).flatMap s.definitionAssets),.policy)]

def preflight (domain : Nat) : Prog Index Unit := do
  let w ← view
  checks (conditions w domain)

theorem preflight_ok (d : Nat) (w w' : World Index) :
    (preflight d).run w = .ok ((),w') ↔ (∀ g ∈ conditions w d, g.1 = true) ∧ w' = w := by
  isi_ok [preflight,checks_ok]

theorem indexed_balance {domain w w'} (h : (preflight domain).run w = .ok ((),w')) {k}
    (listed : k ∈ w.fam.domainAssets domain) :
    k.definition ∈ w.fam.definitions domain ∧ w.fam.authoritativeDomain k.definition = some domain ∧
    (w.ledger.bal k).isSome = true := by
  have gs := ((preflight_ok ..).1 h).1
  have gs' := gs (_, .policy) (List.mem_append_right _ List.mem_cons_self)
  have eqs := (sameSet_iff ..).1 gs'
  obtain ⟨d, hd, hk⟩ := List.mem_flatMap.1 ((eqs k).1 listed)
  have gd : ∀ g ∈ perDefinition w.fam w.ledger domain d, g.1 = true := fun g hg =>
    gs g (List.mem_append_left _ (List.mem_flatMap.mpr ⟨d,hd,hg⟩))
  have entry : ∀ g ∈ [(k.definition == d,Err.policy),((w.ledger.bal k).isSome,.policy)], g.1 = true :=
    fun g hg => gd g (List.mem_append_left _ (List.mem_append_right _ (List.mem_flatMap.mpr ⟨k,hk,hg⟩)))
  have he : k.definition = d := beq_iff_eq.mp (entry _ List.mem_cons_self)
  exact ⟨he ▸ hd, he ▸ beq_iff_eq.mp (gd (w.fam.authoritativeDomain d == some domain,.policy)
    (by simp [perDefinition])), entry ((w.ledger.bal k).isSome,.policy) (by simp)⟩

/-- Clearing the checked domain balance index cannot destroy another domain's balance.
This statement covers the numeric loop after the surrounding retention guards have passed. -/
theorem other_domain_framed {domain w checked out} (h : (preflight domain).run w = .ok ((),checked))
    (success : (Teardown.removeKeys (w.fam.domainAssets domain)).run w = .ok ((),out))
    (k : AssetKey) (other : w.fam.authoritativeDomain k.definition ≠ some domain) :
    out.ledger.bal k = w.ledger.bal k := by
  obtain ⟨_,rfl⟩ := (Teardown.removeKeys_ok ..).1 success
  exact (Teardown.exact_bal ..).trans (if_neg fun hm => other (indexed_balance h hm).2.1)

end Iroha.Isi.Registry.DomainBalanceIndex
