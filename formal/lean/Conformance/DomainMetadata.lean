import Conformance.RegistryMetadataCases

/-! The exact governance allowlist key accepts a typed allowlist subject to a 500-account cap.
The independent native byte ceiling equals the maximum document size accepted by Json itself. -/
namespace Iroha.Conformance.DomainMetadata
open Iroha RegistryMetadataCases

def cases : List Case := both "domain-metadata" .domain 0 0 "CanModifyDomainMetadata" base ++
  (["kaigi__call", "kaigi_relay__relay", "kaigi_relay_feedback__report"].flatMap fun k => [
    ⟨"domain-metadata/reserved-set-" ++ k, 0, base, .registryMeta ⟨.domain, 0, k, some "1"⟩⟩,
    ⟨"domain-metadata/reserved-remove-" ++ k, 0, base, .registryMeta ⟨.domain, 0, k, none⟩⟩]) ++ [
    ⟨"domain-metadata/allowlist-empty", 0, base,
      .registryMeta ⟨.domain, 0, "kaigi_relay_allowlist", some "{\"allowed_relays\":[]}"⟩⟩,
    ⟨"domain-metadata/allowlist-wrong-shape", 0, base,
      .registryMeta ⟨.domain, 0, "kaigi_relay_allowlist", some "false"⟩⟩,
    ⟨"domain-metadata/allowlist-at-cap", 0, base,
      .registryMeta ⟨.domain, 0, "kaigi_relay_allowlist", some (countedAllowlist 500)⟩⟩,
    ⟨"domain-metadata/allowlist-over-cap", 0, base,
      .registryMeta ⟨.domain, 0, "kaigi_relay_allowlist", some (countedAllowlist 501)⟩⟩]

end Iroha.Conformance.DomainMetadata
