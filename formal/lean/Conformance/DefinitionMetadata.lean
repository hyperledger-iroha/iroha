import Conformance.RegistryMetadataCases

/-! Modifying the issuer usage policy requires the definition owner even when the caller holds
the exact ordinary metadata token. The native handler stores the owner's JSON value verbatim. -/
namespace Iroha.Conformance.DefinitionMetadata
open Iroha RegistryMetadataCases

def cases : List Case := both "definition-metadata" .definition 8 1 "CanModifyAssetDefinitionMetadata" base ++
  let key := Iroha.Isi.Registry.Metadata.Objects.issuerKey
  let s := {base with registry := {base.registry with entries := ⟨.definition, 8, key, "1"⟩ :: base.registry.entries}}
  [some "2", none].flatMap fun (v : Option String) =>
    let op := if v.isSome then "set" else "remove"
    [⟨"definition-metadata/issuer-" ++ op ++ "-owner", 1, s, .registryMeta ⟨.definition, 8, key, v⟩⟩,
     ⟨"definition-metadata/issuer-" ++ op ++ "-grantee", 2,
       {s with grants := [⟨2, ⟨"CanModifyAssetDefinitionMetadata", [8]⟩⟩]},
       .registryMeta ⟨.definition, 8, key, v⟩⟩]

end Iroha.Conformance.DefinitionMetadata
