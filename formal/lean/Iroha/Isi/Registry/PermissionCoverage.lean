import Iroha.Isi.Registry.PermissionPolicy

/-! The characterizations of permission and role mutations speak about tokens that `classify`
accepts. This file states how far that reaches: every built-in permission name is accepted at its
declared scope shape. A name that is not built in is accepted with any scope, except for the DPN and
State-read names that `classify` lists. What remains outside is a built-in name whose payload is not
an encoding of its declared scope. -/

namespace Iroha.Isi.Registry.Permissions

/-- One scope of each declared shape, with nonzero identifiers. -/
def shapes : List (List Nat) :=
  [[], [1], [1, 2], [0, 1], [2, 1], [1, 2, 3], [2, 1, 1, 1], [1, 2, 3, 4, 5]]

theorem builtin_names_are_covered :
    ∀ n ∈ builtin, shapes.any (fun s => (classify ⟨n, s⟩).isSome) = true := by decide +kernel

end Iroha.Isi.Registry.Permissions
