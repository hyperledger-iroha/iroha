import Iroha.Core.Catalog

/-! Who may make the set of triggers larger. A network may commit the custom parameter
`trigger_registration_policy_v1` in genesis. Every model that stores a trigger, adds repeats or
writes trigger metadata holds the committed value as one field of type `Registrars` and calls the
one check `admitted` of this file. A local refusal while the value is read defers the attempt and
decides nothing, so it is not a case here. -/
namespace Iroha.Isi.Registry.TriggerPolicy

/-- The committed value as the admission check reads it. -/
inductive Registrars where
  /-- No list: the network has no such rule. -/
  | absent
  /-- Only these accounts. The empty list names nobody. -/
  | listed (accounts : List AccountId)
  /-- A committed value that does not decode. It names nobody until it is replaced. -/
  | unreadable
  deriving DecidableEq

/-- Whether the list lets the submitting account through. -/
def Registrars.allows : Registrars → AccountId → Bool
  | .absent, _ => true
  | .listed accounts, a => accounts.contains a
  | .unreadable, _ => false

/-- `ensure_admitted`: genesis, a contract that an enacted Parliament proposal deploys or activates,
or an account that the list lets through. `a` is the submitting account and not the trigger's owner. -/
def admitted (p : Registrars) (genesis enacted : Bool) (a : AccountId) : Bool :=
  genesis || enacted || p.allows a

theorem admitted_iff {p : Registrars} {genesis enacted : Bool} {a : AccountId} :
    admitted p genesis enacted a = true ↔
      genesis = true ∨ enacted = true ∨ p = .absent ∨ ∃ l, p = .listed l ∧ a ∈ l := by
  cases p <;> simp [admitted, Registrars.allows, or_assoc]

/-- Without a list every registration rule stays as it was. -/
theorem admitted_absent (genesis enacted : Bool) (a : AccountId) : admitted .absent genesis enacted a = true := by
  simp [admitted, Registrars.allows]

/-- With a committed value, after block 1 and without an enacted proposal, only a listed account. -/
theorem admitted_listed {p : Registrars} {a : AccountId} (installed : p ≠ .absent) :
    admitted p false false a = true ↔ ∃ l, p = .listed l ∧ a ∈ l := by
  simp [admitted_iff, installed]

/-- The empty list and an unreadable value admit nobody after block 1. -/
theorem admitted_nobody (a : AccountId) :
    admitted (.listed []) false false a = false ∧ admitted .unreadable false false a = false := by
  simp [admitted, Registrars.allows]

/-- Most accounts of one list. -/
def maxRegistrars : Nat := 16

/-- `trigger_registration::registrars` over the decoded array of canonical account addresses. -/
def read (decoded : Option (List AccountId)) : Registrars :=
  match decoded with
  | some l => if l.length ≤ maxRegistrars ∧ l.Nodup then .listed l else .unreadable
  | none => .unreadable

theorem read_ne_absent (d : Option (List AccountId)) : read d ≠ .absent := by
  unfold read
  split
  · split <;> simp
  · simp

theorem read_listed {d : Option (List AccountId)} {l : List AccountId} :
    read d = .listed l ↔ d = some l ∧ l.length ≤ maxRegistrars ∧ l.Nodup := by
  cases d with
  | none => simp [read]
  | some x =>
    by_cases ok : x.length ≤ maxRegistrars ∧ x.Nodup
    · simp only [read, ok, and_self, if_true, Registrars.listed.injEq, Option.some.injEq]
      constructor
      · rintro rfl; exact ⟨rfl, ok⟩
      · exact fun h => h.1
    · simp only [read, ok, if_false, Option.some.injEq]
      constructor
      · intro h; cases h
      · rintro ⟨rfl, h⟩; exact absurd h ok

end Iroha.Isi.Registry.TriggerPolicy
