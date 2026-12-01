import Iroha.Isi.Asset.RetailCursor

/-! Repeated materialization of prepared transfer endpoints. The first pass can collect fees
and can change the balances that will be prepared. The second pass is a ledger identity. -/
namespace Iroha.Isi.Asset.Maintenance

theorem second_settle_ledger {w v final : World State} {k : AssetKey}
    (keys : Keyed w.fam) (first : (settle k).run w = .ok ((),v))
    (second : (settle k).run v = .ok ((),final)) : final.ledger = v.ledger :=
  settle_ready_ledger (settle_cursor keys first).2.1 second

/-- Both preparation settlements can collect fees, including a treasury credit to the other
endpoint. Subsequent materialization of both endpoints makes no additional ledger write.
The middle state can contain payment observations; only the maintenance projection is framed.
The two endpoints may be the same. -/
theorem prepare_then_resettle {w srcPrepared prepared recorded srcApplied applied : World State}
    {src dst : AssetKey} (keys : Keyed w.fam)
    (prepSrc : (settle src).run w = .ok ((),srcPrepared))
    (prepDst : (settle dst).run srcPrepared = .ok ((),prepared))
    (observed : recorded.fam = prepared.fam)
    (applySrc : (settle src).run recorded = .ok ((),srcApplied))
    (applyDst : (settle dst).run srcApplied = .ok ((),applied)) :
    srcApplied.ledger = recorded.ledger ∧ applied.ledger = recorded.ledger := by
  obtain ⟨ks,readyS,_⟩ := settle_cursor keys prepSrc
  obtain ⟨kd,readyD,others,_⟩ := settle_cursor ks prepDst
  have ks' : Keyed recorded.fam := observed ▸ kd
  have s : Ready recorded.fam src := observed ▸ others _ readyS
  have d : Ready recorded.fam dst := observed ▸ readyD
  have fs := settle_ready_ledger s applySrc
  have still := (settle_cursor ks' applySrc).2.2.1 dst d
  exact ⟨fs,(settle_ready_ledger still applyDst).trans fs⟩

end Iroha.Isi.Asset.Maintenance
