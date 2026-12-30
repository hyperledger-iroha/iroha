import Iroha.Isi.Finance.RwaMerge

/-! A configured per-value bound applies to registration and field updates. The merge handler
copies its payload metadata to the child without consulting that bound. The witness uses a valid
two-byte JSON object and a one-byte committed bound. -/
namespace Iroha.Isi.Finance.Rwa.Merge

set_option exponentiation.threshold 1024 in
set_option maxRecDepth 8192 in
private theorem one_fits : representable 1 = true := by
  unfold representable
  rw [List.any_eq_true]
  exact ⟨28,by decide,by unfold fitsAt maxScale maxMantissa; decide⟩

private def parentId : Id := ⟨0,0⟩
private def childId : Id := ⟨0,1⟩
private def oldLot : Lot := {emptyLot with quantity := 1}
private def args : Args := ⟨[⟨parentId,⟨1,one_fits⟩⟩],"",none,[("m","{}")]⟩
private def original : World Tables :=
  { ledger := ⟨fun _ => none, fun _ => none, fun _ => 0, fun _ => true⟩
    authz := ⟨fun _ => [],fun _ => [],fun _ => none⟩
    fam := {
      rows := put (fun _ => none) parentId (some oldLot)
      byOwner := fun (a,i) => a == oldLot.owner && i == parentId
      byStatus := fun (st,i) => st.isNone && i == parentId
      byFrozen := fun (b,i) => !b && i == parentId
      domain := (· == 0)
      metadataLimit := some 1
      callHash := some 0
      ordinal := 0
      hashId := fun _ _ _ => 1 } }

theorem metadata_bound_counterexample :
    ∃ (w w' : World Tables) (a : AccountId) (x : Args) (k : Id) (r : Lot) (v : String),
      (exec a x).run w = .ok ((),w') ∧ w'.fam.rows k = some r ∧
      r.metadata.lookup "m" = some v ∧ w.fam.fits v = false := by
  let w' := {original with fam := afterState original.fam default args}
  refine ⟨original,w',default,args,childId,child original.fam default args,"{}",?_,?_,rfl,rfl⟩
  · apply (ok ..).2
    refine ⟨?_,rfl⟩
    simp [guards, args, Passed, scan,parentGuards, availability,original,row,oldLot,parentId,
      emptyLot,put,authorized,thawed,controller,domain,spec,NumericSpec.admits,subOK,
      Tables.generated,generatedGuards,one_fits,representable_zero]
  · rfl

isi "iroha.rwa" / "Merge" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/rwa.rs::impl Execute for MergeRwas {",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_positive_quantity(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn load_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authoritative_rwa(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_owner_or_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn authority_is_controller(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_matches_spec(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn ensure_quantity_available(",
    "crates/iroha_core/src/smartcontracts/isi/rwa.rs::fn child_from_merge(",
    "crates/iroha_data_model/src/rwa.rs::pub fn available_quantity(",
    "crates/iroha_core/src/state.rs::pub fn next_generated_rwa_id(",
    "crates/iroha_core/src/state.rs::pub(crate) fn insert_rwa_entry("]
  model := exec
  characterization := [ok]
  effects := [effect]
  authority := [authority]
  conservation := [conservation]
  invariant := [covered]
  property := [metadata_bound_counterexample]

end Iroha.Isi.Finance.Rwa.Merge
