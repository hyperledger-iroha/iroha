import Iroha.Core.Catalog

/-!
# Resolved numeric movement projection

A successful projected movement is one exact face-value debit and credit through
`Iroha.Ledger.move`. Account and definition identities, separate source/destination balance
partitions, quantity checks and arithmetic are visible in the theorems below.

The functions `route` and `admits` summarize routing and policy in this arithmetic projection.
The typed handlers separately compose the shared numeric preparation and application programs. The Rust preparation and application
paths can also settle retail fees, admit an account, change transfer-control, retail and UID
usage, remove asset metadata and record a transfer transcript. A fixed predicate cannot
represent these changes between legs. Settlement, VPN and other typed batches additionally
preflight and aggregate their legs before application. These limitations preclude using
this projection as a complete ISI characterization or as evidence of actual custody solvency.
-/

namespace Iroha.Isi.Custody

/-- Parameters of the resolved, face-value projection. -/
structure Kernel where
  /-- `resolve_numeric_asset_transfer_scope` (ambient scope policy): the balance partitions of the
  debited and the credited account, or `none` when scope resolution refuses the route. -/
  route : AssetDefId → (src dst : AccountId) → Option (Scope × Scope)
  /-- Admission by the asset family's policy tables for a movement of the named source-policy
  class (`NumericAssetTransferSourcePolicy` with its control policy). -/
  admits : String → (src dst : AssetKey) → Nat → Bool

variable {σ : Type}

/-- One kernel movement of `q` units of `d` from `src` to `dst` under source-policy class `cls`. -/
def kernelMove (k : Kernel) (cls : String) (d : AssetDefId) (src dst : AccountId) (q : Nat) :
    Prog σ Unit := do
  require (q != 0) .policy
  let r ← expect (k.route d src dst) .policy
  require (k.admits cls ⟨src, d, r.1⟩ ⟨dst, d, r.2⟩ q) .policy
  move ⟨src, d, r.1⟩ ⟨dst, d, r.2⟩ q

/-- Exact success condition of one kernel movement. -/
theorem kernelMove_ok_iff {k : Kernel} {cls : String} {d : AssetDefId} {src dst : AccountId}
    {q : Nat} {w w' : World σ} {u : Unit} :
    (kernelMove k cls d src dst q).run w = .ok (u, w') ↔
      q ≠ 0 ∧ ∃ s₁ s₂, k.route d src dst = some (s₁, s₂) ∧
        k.admits cls ⟨src, d, s₁⟩ ⟨dst, d, s₂⟩ q = true ∧
        ∃ l, w.ledger.move ⟨src, d, s₁⟩ ⟨dst, d, s₂⟩ q = .ok l ∧ w' = { w with ledger := l } := by
  unfold kernelMove
  simp only [bind_ok_iff, require_ok_iff, expect_ok_iff, move_ok_iff, bne_iff_ne, ne_eq,
    Prod.exists]
  constructor
  · rintro ⟨_, m₁, ⟨hq, rfl⟩, s₁, s₂, m₂, ⟨hr, rfl⟩, _, m₃, ⟨ha, rfl⟩, l, hm, rfl⟩
    exact ⟨hq, s₁, s₂, hr, ha, l, hm, rfl⟩
  · rintro ⟨hq, s₁, s₂, hr, ha, l, hm, rfl⟩
    exact ⟨(), w, ⟨hq, rfl⟩, s₁, s₂, w, ⟨hr, rfl⟩, (), w, ⟨ha, rfl⟩, l, hm, rfl⟩

/-- A kernel movement only moves value. -/
theorem kernelMove_within {c : Effects} (hc : c.moves = true) (k : Kernel) (cls : String)
    (d : AssetDefId) (src dst : AccountId) (q : Nat) :
    (kernelMove k cls d src dst q : Prog σ Unit).Within c := by
  unfold kernelMove
  effects [Prog.Within.move _ _ _ hc]

/-- What a successful kernel movement did to the balances: only the two resolved partitions change,
by exactly `q`, and nothing else in the projected world changes. -/
theorem kernelMove_effect {k : Kernel} {cls : String} {d : AssetDefId} {src dst : AccountId}
    {q : Nat} {w w' : World σ} {u : Unit}
    (h : (kernelMove k cls d src dst q).run w = .ok (u, w')) :
    w'.fam = w.fam ∧ w'.authz = w.authz ∧ q ≠ 0 ∧
    w'.ledger.account = w.ledger.account ∧ w'.ledger.spec = w.ledger.spec ∧
    w'.ledger.supply = w.ledger.supply ∧ w.ledger.account dst = true ∧
    ∃ s₁ s₂, k.route d src dst = some (s₁, s₂) ∧ q ≤ w.ledger.amount ⟨src, d, s₁⟩ ∧
      ∀ key, w'.ledger.amount key =
        if (⟨src, d, s₁⟩ : AssetKey) = ⟨dst, d, s₂⟩ then w.ledger.amount key
        else if key = ⟨src, d, s₁⟩ then w.ledger.amount ⟨src, d, s₁⟩ - q
        else if key = ⟨dst, d, s₂⟩ then w.ledger.amount ⟨dst, d, s₂⟩ + q
        else w.ledger.amount key := by
  obtain ⟨hq, s₁, s₂, hr, _, l, hm, rfl⟩ := kernelMove_ok_iff.1 h
  obtain ⟨_, hle, _, hacc, _, hs, hsp, ha, ham⟩ := Ledger.move_ok hm
  exact ⟨rfl, rfl, hq, ha, hsp, hs, hacc, s₁, s₂, hr, hle, ham⟩

end Iroha.Isi.Custody
