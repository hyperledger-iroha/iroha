import Iroha.Isi.Asset.NumericGuards

/-! In ordinary asset admission `Custody.vaults` is the union of the indexed vault
destinations. A producer finance reverse registration survives withdrawal of its
mandate. No ordinary mint, burn or movement may use either side of that registration.
The separate, exact transfer and retirement legs are modeled in `Governance.Economics`. -/

namespace Iroha.Isi.Asset.Numeric

def Custody.withProducer (c : Custody) (registered : AccountId → Bool) : Custody :=
  { c with vaults := fun a => c.vaults a || registered a }

theorem producer_vault (c : Custody) (registered : AccountId → Bool) (a : AccountId)
    (held : registered a = true) : (c.withProducer registered).vaults a = true := by
  simp [Custody.withProducer, held]

theorem producer_debit_closed (c : Custody) (registered : AccountId → Bool) (k : AssetKey)
    (held : registered k.account = true) : noNative (c.withProducer registered) k = .error .policy := by
  unfold noNative
  cases h : nativeEscrow (c.withProducer registered) k <;>
    simp [check, producer_vault _ _ _ held] <;> rfl

end Iroha.Isi.Asset.Numeric
