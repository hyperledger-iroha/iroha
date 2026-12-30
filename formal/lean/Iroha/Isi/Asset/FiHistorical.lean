import Iroha.Isi.Asset.FiObservation

/-! Historical FI assertion. The occurrence lookup uses the request's complete four-part key.
A later change in FI eligibility or owner consent leaves the committed historical rows alone. -/
namespace Iroha.Isi.Asset.Fi

structure Historical where
  key : ReceiptKey
  floor : Floor
  incarnation : Nat
  hash : Nat

def Receipt.key (v : Receipt) : ReceiptKey := (v.i.asset,v.i.wallet,v.call,v.idx)

def historyChecks (a : AccountId) (q : Historical) (w : World Observation) : Checks :=
  let s := w.fam
  let r := s.receipts q.key
  limits s ++ authorized a q.key.1 q.key.2.1 true w ++ floorChecks s q.floor ++
    [(incarnationValid q.incarnation,.policy),
     (fits (s.accountSize q.key.2.1) s.ceiling,.policy),
     (r.all (fun f => f.size ≤ s.ceiling),.policy),
     ((value r).isSome,.policy),
     ((value r).any Receipt.fields,.policy),
     ((value r).any (fun v => fits (s.receiptSize v) s.ceiling),.policy),
     ((value r).any (fun v => v.key == q.key && v.incarnation == q.incarnation &&
        v.network == s.network && s.receiptHash v == some q.hash),.policy)]

def assertHistory (a : AccountId) (q : Historical) := observe (historyChecks a q)

theorem assertHistory_ok (a q) (w w' : World Observation) :
    (assertHistory a q).run w = .ok ((),w') ↔ passed (historyChecks a q w) = true ∧ w' = w :=
  observe_ok _ _ _
theorem assertHistory_within (a q) : (assertHistory a q).Within Effects.none := observe_within _
theorem assertHistory_authority {a q w w'} (h : (assertHistory a q).run w = .ok ((),w')) :
    w.fam.owner q.key.1 = a ∨ q.key.2.1 = a := by
  have g := ((assertHistory_ok _ _ _ _).1 h).1
  simp [passed, historyChecks, authorized] at g
  grind
theorem assertHistory_occurrence {a q w w'} (h : (assertHistory a q).run w = .ok ((),w')) :
    ∃ v, value (w'.fam.receipts q.key) = some v ∧ v.key = q.key ∧
      v.incarnation = q.incarnation ∧ v.network = w.fam.network ∧ w.fam.receiptHash v = some q.hash := by
  obtain ⟨g,rfl⟩ := (assertHistory_ok _ _ _ _).1 h
  cases hr : value (w'.fam.receipts q.key) with
  | none => simp [passed, historyChecks, hr] at g
  | some r =>
    simp [passed, historyChecks, hr] at g
    exact ⟨r,rfl,by grind⟩

isi "iroha.asset.fi.transfer_receipt.assert.v1" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::impl Execute for AssertAssetFiTransferReceiptV1",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn historical(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn authorize(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn floor(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn within_limits<T>(",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn read<T:",
    "crates/iroha_core/src/smartcontracts/isi/asset_fi_context.rs::fn bounded_frame<T:",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn assertion_encoding_ceiling(",
    "crates/iroha_core/src/state/asset_fi/receipt.rs::pub fn validate_fields(",
    "crates/iroha_core/src/state/asset_fi/receipt.rs::pub fn key(",
    "crates/iroha_core/src/state/asset_fi.rs::pub fn validate_link_shape("]
  model := assertHistory
  characterization := [assertHistory_ok]
  effects := [assertHistory_within]
  authority := [assertHistory_authority]
  invariant := [assertHistory_occurrence]

end Iroha.Isi.Asset.Fi
