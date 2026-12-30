import Std

/-! Projection of the selected ordinary ledger's accounting step.
The registration, authenticated payout attribution and exact replay identity
are fixed by the caller. A successful movement and the staged rows share one
World publication. The arithmetic below concerns principal in base units.
Neither historical turnover nor unrelated deposits set the current debt. -/
namespace Iroha.Isi.Privacy.Wallet.Redemption

structure Bucket where
  remaining : Nat
  positive : Nat
  deriving DecidableEq

def present (n : Nat) : Nat := if n = 0 then 0 else 1

/-- No fresh plan means an exact retry. A payout uses its gross debit. -/
def stage (before : Bucket) (incoming : Bool) (gross : Option Nat) : Option Bucket :=
  match gross with
  | none => some before
  | some g =>
    let after := if incoming then before.remaining + g else before.remaining - g
    let count :=
      if before.remaining = 0 ∧ after ≠ 0 then before.positive + 1
      else if before.remaining ≠ 0 ∧ after = 0 then before.positive - 1
      else before.positive
    if g = 0 ∨ (before.remaining ≠ 0 ∧ before.positive = 0) ∨
        (incoming = false ∧ before.remaining < g) ∨ after ≥ 2^128 ∨ count ≥ 2^64
    then none else some ⟨after,count⟩

/-- The root's other positive registrations do not change. The only new
funding is the command principal and the only discharge is the payment. -/
def Conserves (incoming : Bool) (gross : Option Nat) : Prop :=
  ∀ before after, stage before incoming gross = some after →
    ∀ other funded paid, before.remaining + paid = funded →
    before.positive = other + present before.remaining →
    after.remaining + (paid + if incoming then 0 else gross.getD 0) =
      funded + (if incoming then gross.getD 0 else 0) ∧
    after.positive = other + present after.remaining ∧
    (gross = none → after = before)

theorem conserves (incoming : Bool) (gross : Option Nat) : Conserves incoming gross := by
  intro before after h other funded paid balance count
  cases gross with
  | none =>
    simp only [stage, Option.some.injEq] at h
    subst after
    simp [balance, count]
  | some g =>
    cases incoming <;> simp [stage] at h
    all_goals
      obtain ⟨valid, rfl⟩ := h
      unfold present at count
      simp [present]
      split at count <;> repeat' first | omega | split | constructor

/-! Snapshot restoration for one registration.
The hypotheses model the range and uniqueness checks in storage.rs (LoadOrdinals)
and the per-registration count equality in redemption.rs (Reconstruction.finish).
This argument assumes the rows have been grouped by wallet and registration.
It does not extract those checks from Rust. -/
namespace Restoration

theorem distinct_size {seen expected : List Nat}
    (unique : seen.Nodup) (inside : ∀ x ∈ seen, x ∈ expected) :
    seen.length ≤ expected.length := by
  induction seen generalizing expected with
  | nil => simp
  | cons x xs ih =>
    obtain ⟨absent, rest⟩ := List.nodup_cons.mp unique
    have hx := inside x (by simp)
    have subset : ∀ y ∈ xs, y ∈ expected.erase x := by
      intro y hy
      have ne : y ≠ x := by
        intro e
        subst y
        exact absent hy
      exact (List.mem_erase_of_ne ne).mpr (inside y (by simp [hy]))
    have bound := ih rest subset
    rw [List.length_erase_of_mem hx] at bound
    have positive := List.length_pos_of_mem hx
    simp only [List.length_cons]
    omega

structure Wallet where
  nextLoad : Nat
  seen : List Nat
  distinct : seen.Nodup
  inRange : ∀ x ∈ seen, x < nextLoad

theorem wallet_bound (w : Wallet) : w.seen.length ≤ w.nextLoad := by
  have sub : ∀ x ∈ w.seen, x ∈ List.range w.nextLoad :=
    fun x hx => List.mem_range.mpr (w.inRange x hx)
  simpa using distinct_size w.distinct sub

def issued : List Wallet → Nat
  | [] => 0
  | w :: ws => w.seen.length + issued ws

def promised : List Wallet → Nat
  | [] => 0
  | w :: ws => w.nextLoad + promised ws

theorem total_bound (wallets : List Wallet) : issued wallets ≤ promised wallets := by
  induction wallets with
  | nil => simp [issued, promised]
  | cons w ws ih =>
    simp only [issued, promised]
    exact Nat.add_le_add (wallet_bound w) ih

theorem wallet_count (wallets : List Wallet) (closed : issued wallets = promised wallets) :
    ∀ w ∈ wallets, w.seen.length = w.nextLoad := by
  induction wallets with
  | nil => simp
  | cons w ws ih =>
    have head := wallet_bound w
    have tail := total_bound ws
    simp only [issued, promised] at closed
    have hc : w.seen.length = w.nextLoad := by omega
    have tc : issued ws = promised ws := by omega
    intro v hv
    rcases List.mem_cons.mp hv with eq | rest
    · exact eq ▸ hc
    · exact ih tc v rest

/-- Every Load ordinal appears exactly once under the checked hypotheses.
    Uniqueness is a hypothesis on each wallet. Coverage is the conclusion. -/
theorem wallet_coverage (wallets : List Wallet) (closed : issued wallets = promised wallets)
    (w : Wallet) (hw : w ∈ wallets) (n : Nat) (hn : n < w.nextLoad) : n ∈ w.seen := by
  by_cases present : n ∈ w.seen
  · exact present
  have unique : (n :: w.seen).Nodup := List.nodup_cons.mpr ⟨present, w.distinct⟩
  have subset : ∀ x ∈ (n :: w.seen), x ∈ List.range w.nextLoad := by
    intro x hx
    apply List.mem_range.mpr
    rcases List.mem_cons.mp hx with eq | rest
    · exact eq ▸ hn
    · exact w.inRange x rest
  have bound := distinct_size unique subset
  have count := wallet_count wallets closed w hw
  simp only [List.length_cons, List.length_range] at bound
  omega

end Restoration
end Iroha.Isi.Privacy.Wallet.Redemption
