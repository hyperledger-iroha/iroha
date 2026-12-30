import Iroha.Isi.Witness.PrivacyWalletBase

/-! Success witnesses of the KAGEMUSHA wallet retention instructions: abandoning a wallet, and retaining
an issuer certificate, a wallet credential and a receiver request. -/

namespace Iroha.Isi.Witness.Wallet
open Iroha.Isi.Privacy.Wallet

def abandonment : Abandonment := ⟨1, ⟨1, 5, 6, 41, true, 31, 1, 1, 1⟩, 77, 5, 3⟩

theorem abandon_succeeds :
    (abandon hashes ⟨1⟩ 5 [1] (fun _ => some abandonment)).succeeds world = true := by decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "Abandon" := abandon_succeeds

theorem certificate_succeeds :
    (retainCertificate hashes ⟨1⟩ 5 6 [1] (fun _ => some certificate)).succeeds world = true := by
  decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "RetainCertificate" := certificate_succeeds

theorem credential_succeeds :
    (retainCredential hashes ⟨1⟩ 5 [1] [1] (fun _ => some credential) (fun _ => some [certificate])).succeeds
      world = true := by decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "RetainCredential" := credential_succeeds

theorem request_succeeds :
    (retainRequest hashes ⟨1⟩ 5 [1] (fun _ => some request)).succeeds world = true := by decide +kernel
witness "iroha.kagemusha.wallet.ledger.v1" / "RetainRequest" := request_succeeds

end Iroha.Isi.Witness.Wallet
