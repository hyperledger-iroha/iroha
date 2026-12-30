import Conformance.RegistryMetadataCases

/-! Two owner-scoped data triggers. The IVM SET_TRIGGER_ENABLED syscall queues precisely the
boolean SetKeyValue<Trigger> replayed here. Non-boolean metadata values and removal exercise the
native eligibility rule and its active data-trigger index. -/
namespace Iroha.Conformance.TriggerMetadata
open Iroha RegistryMetadataCases

def seeded : Setup := {base with registry := {base.registry with
  triggers := [⟨4, 1⟩, ⟨5, 2⟩]
  entries := [⟨.trigger, 4, "note", "4"⟩, ⟨.trigger, 4, "keep", "5"⟩,
              ⟨.trigger, 5, "note", "6"⟩] ++ base.registry.entries}}

def disabled : Setup := {seeded with registry := {seeded.registry with
  entries := ⟨.trigger, 4, "__enabled", "false"⟩ :: seeded.registry.entries}}

def cases : List Case := both "trigger-metadata" .trigger 4 1 "CanModifyTriggerMetadata" seeded ++
  (["__registered_block_height", "__registered_at_ms", "__data_scope_authorization_v1",
    "__data_scope_authorization_grantee_v1", "__native_progress_remaining", "native_progress_attempts"].flatMap fun k => [
      ⟨"trigger-metadata/protected-set-" ++ k, 1, seeded, .registryMeta ⟨.trigger, 4, k, some "1"⟩⟩,
      ⟨"trigger-metadata/protected-remove-" ++ k, 1, seeded, .registryMeta ⟨.trigger, 4, k, none⟩⟩]) ++ [
    ⟨"trigger-metadata/disable", 1, seeded, .registryMeta ⟨.trigger, 4, "__enabled", some "false"⟩⟩,
    ⟨"trigger-metadata/enable", 1, disabled, .registryMeta ⟨.trigger, 4, "__enabled", some "true"⟩⟩,
    ⟨"trigger-metadata/disable-zero", 1, seeded, .registryMeta ⟨.trigger, 4, "__enabled", some "0"⟩⟩,
    ⟨"trigger-metadata/enable-integer", 1, disabled, .registryMeta ⟨.trigger, 4, "__enabled", some "2"⟩⟩,
    ⟨"trigger-metadata/disable-malformed", 1, seeded, .registryMeta ⟨.trigger, 4, "__enabled", some "\"true\""⟩⟩,
    ⟨"trigger-metadata/remove-restores-default", 1, disabled, .registryMeta ⟨.trigger, 4, "__enabled", none⟩⟩]
end Iroha.Conformance.TriggerMetadata
