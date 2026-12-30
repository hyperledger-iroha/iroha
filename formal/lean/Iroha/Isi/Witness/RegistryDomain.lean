import Iroha.Isi.Witness.RegistryBase
import Iroha.Isi.Registry.LifecycleDomain

/-! Success witness of domain registration. Registering a domain succeeds only in the genesis
context (height 1, no committed block hashes); that is the only way the instruction can succeed
(the handler's first guard), so the genesis context is not a degenerate choice here. No endorsement
is required (default quorum 0) and the domain's SNS record is seeded for the signer. -/

namespace Iroha.Isi.Witness.Registry
open Iroha Iroha.Isi.Registry.LifecycleDomain

def domainCodec : Codec :=
  ⟨fun s => some s, fun s => some s, fun _ => 5, fun _ => 6, fun _ => 7, fun _ => none, fun _ => none,
   fun _ _ _ => false, fun _ => some "controller"⟩

def domainState : Iroha.Isi.Registry.LifecycleDomain.State :=
  ⟨⟨1, 0, none⟩, 10, domainCodec, fun _ => none, fun _ _ => false, fun _ => none, fun _ => none,
   fun _ => none, [], 0, [], 0, 0, fun _ => [], fun _ => none, fun _ => none, fun _ => []⟩

def domainWorld : World Iroha.Isi.Registry.LifecycleDomain.State := ⟨aliceLedger, emptyAuthz, domainState⟩

theorem register_domain_succeeds :
    (Iroha.Isi.Registry.LifecycleDomain.exec alice ⟨"wonderland", none, []⟩).succeeds domainWorld = true := by
  decide +kernel

witness "iroha.register" / "Domain" := register_domain_succeeds

end Iroha.Isi.Witness.Registry
