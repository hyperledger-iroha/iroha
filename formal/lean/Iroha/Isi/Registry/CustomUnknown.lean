import Iroha.Core.Catalog

/-! The Initial executor handles unknown custom JSON after selected-grammar decoding.
The unrecognized variant is a semantic decode refusal. A local decoder deferral exits
before this branch and retains its retry owner. The payload is opaque only at the codec
boundary. A user-provided executor can implement a different custom language. -/

namespace Iroha.Isi.Registry.CustomUnknown

structure Payload where
  bytes : List UInt8
  selectedGrammar : Nat

/-- Decoding rejection at the local match arm of execute_initial_instruction. -/
def exec (_ : Payload) (_ : AccountId) : Prog σ Unit := fail .closed

theorem refusal (p : Payload) (a : AccountId) (w : World σ) :
    (exec p a).run w = .error .closed := rfl

theorem within (p : Payload) (a : AccountId) : (exec (σ := σ) p a).Within Effects.none := by
  unfold exec; effects

theorem overlay_discarded (p : Payload) (a : AccountId) (w : World σ) :
    Tx.apply [exec p a] w = w := rfl

isi "iroha.custom" / "Unrecognized" where
  rust := ["crates/iroha_core/src/executor.rs::fn execute_initial_instruction(",
           "crates/iroha_core/src/runtime/ironwood/admission.rs::pub(crate) fn multisig_instruction(",
           "crates/iroha_core/src/runtime/ironwood/admission.rs::pub(crate) fn multisig_for_selection(",
           "crates/iroha_core/src/smartcontracts/isi/multisig.rs::pub(crate) fn multisig_instruction_decode_attempt<E>("]
  model := exec
  refusal := [refusal]
  effects := [within]
  invariant := [overlay_discarded]

end Iroha.Isi.Registry.CustomUnknown
