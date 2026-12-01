import Iroha.Isi.Witness.SettlementSort
import Iroha.Isi.Witness.Settlement

/-! Success witnesses of delivery-versus-payment and payment-versus-payment settlement (see
`Witness.Settlement` for the fixture). Both run the two-leg batch aggregation, which the kernel can
evaluate only through its equal two-element sorting variant (`Witness.Sort`). -/

namespace Iroha.Isi.Witness.Settlement
open Iroha.Isi.Custody Iroha.Isi.Custody.Settlement

theorem dvp_succeeds : (Dvp.exec ctx A proposal).succeeds bilateral = true := by
  have h : Dvp.exec ctx A proposal = Sort.bilateral' .dvp ctx A proposal := by
    rw [Sort.bilateral'_eq]; rfl
  rw [h]; decide +kernel
witness "iroha.settlement" / "Dvp" := dvp_succeeds

theorem pvp_succeeds : (Pvp.exec ctx A proposal).succeeds bilateral = true := by
  have h : Pvp.exec ctx A proposal = Sort.bilateral' .pvp ctx A proposal := by
    rw [Sort.bilateral'_eq]; rfl
  rw [h]; decide +kernel
witness "iroha.settlement" / "Pvp" := pvp_succeeds

end Iroha.Isi.Witness.Settlement
