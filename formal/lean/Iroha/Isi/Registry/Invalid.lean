import Iroha.Core.Catalog

/-! The malformed instruction sentinel formats its diagnostic and returns an error. -/

namespace Iroha.Isi.Registry.Invalid

/-- The three diagnostic fields only affect the text attached to the error. -/
structure Diagnostic where
  wireId : String
  payloadHash : List UInt8
  message : String

def exec (_ : Diagnostic) (_ : AccountId) : Prog Unit Unit := fail .malformed

theorem refusal (d : Diagnostic) (a : AccountId) (w : World Unit) :
    (exec d a).run w = .error .malformed := rfl

theorem within (d : Diagnostic) (a : AccountId) : (exec d a).Within Effects.none := by
  unfold exec
  effects

theorem never_commits (d : Diagnostic) (a : AccountId) (w : World Unit) :
    Tx.apply [exec d a] w = w := rfl

isi "iroha.invalid_instruction" where
  rust := ["crates/iroha_core/src/smartcontracts/isi/mod.rs::impl Execute for iroha_data_model::isi::InvalidInstruction"]
  model := exec
  refusal := [refusal]
  effects := [within]
  invariant := [never_commits]

end Iroha.Isi.Registry.Invalid
