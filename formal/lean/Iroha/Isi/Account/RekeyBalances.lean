import Iroha.Core.Catalog

/-!
# Balance relocation during controller replacement

`rekey_account_id` takes its partition snapshot from the account range of the primary assets
table (`state.rs::assets_in_account_iter`). It preflights all destinations before any account
write. Between this scan and the relocation loop, retail fee settlement can remove a source
balance. The loop tests the *current* source again. In particular, an absent entry and a stored
zero have different outcomes. This module proves the ledger projection of these two loops.
The index, metadata and ownership effects are studied separately.
-/

namespace Iroha.Isi.Account.Rekey

/-- The two components preserved when replacing the account in an asset ID. -/
structure Partition where
  definition : AssetDefId
  scope : Scope
  deriving DecidableEq

def Partition.key (p : Partition) (owner : AccountId) : AssetKey :=
  ⟨owner, p.definition, p.scope⟩

@[simp] theorem key_eq {p q : Partition} {a b : AccountId} :
    p.key a = q.key b ↔ a = b ∧ p = q := by
  cases p; cases q; simp [Partition.key]

/-- The complete account range of a BTreeMap contains each stored key once, including zero. -/
structure Snapshot (l : Ledger) (owner : AccountId) where
  rows : List Partition
  unique : rows.Nodup
  exact : ∀ p, p ∈ rows ↔ (l.bal (p.key owner)).isSome

/-- The Rust loop's early rejection before mutating accounts, roles or balances. -/
def checkDestinations {σ : Type} (dst : AccountId) (rows : List Partition) : Prog σ Unit := do
  let w ← view
  require (rows.all fun p => (w.ledger.bal (p.key dst)).isNone) .alreadyExists

theorem checkDestinations_ok {σ} (dst : AccountId) (rows : List Partition) (w w' : World σ) :
    (checkDestinations dst rows).run w = .ok ((), w') ↔
    (∀ p ∈ rows, w.ledger.bal (p.key dst) = none) ∧ w' = w := by
  isi_ok [checkDestinations, List.all_eq_true, Option.isNone_iff_eq_none]

theorem occupied_destination_refused {σ} (dst : AccountId) (rows : List Partition)
    {w : World σ} {p : Partition} (hp : p ∈ rows) {q : Nat}
    (hq : w.ledger.bal (p.key dst) = some q) :
    (checkDestinations dst rows).run w = .error .alreadyExists := by
  have hc : ¬ (rows.all fun t => (w.ledger.bal (t.key dst)).isNone) = true := by
    intro h; simpa [hq] using (List.all_eq_true.1 h p hp)
  simp [checkDestinations, hc]

/-- Ledger projection of one iteration, including the case when maintenance removed the source. -/
def relocatePresent {σ} (src dst : AccountId) (p : Partition) : Prog σ Unit := do
  let w ← view
  if (w.ledger.bal (p.key src)).isSome then
    ledger (.relocate (p.key src) (p.key dst))
  else pure ()

/-- Result of the raw Rust remove/insert pair. Reading the source before either write matters. -/
def afterRow (src dst : AccountId) (p : Partition) (l : Ledger) : Ledger :=
  match l.bal (p.key src) with
  | none => l
  | some q => (l.setBal (p.key src) none).setBal (p.key dst) (some q)

theorem relocatePresent_run {σ} (src dst : AccountId) (hne : src ≠ dst)
    (p : Partition) (w : World σ) (hempty : w.ledger.bal (p.key dst) = none) :
    (relocatePresent src dst p).run w = .ok ((), {w with ledger := afterRow src dst p w.ledger}) := by
  cases hs : w.ledger.bal (p.key src) <;>
    simp [relocatePresent, afterRow, hs, LedgerEvent.apply, Ledger.relocate,
      Partition.key, hempty, hne] at *

theorem afterRow_other (src dst : AccountId) {p t : Partition} (hp : t ≠ p)
    (l : Ledger) (a : AccountId) : (afterRow src dst p l).bal (t.key a) = l.bal (t.key a) := by
  unfold afterRow
  split <;> simp_all [Ledger.setBal]

theorem afterRow_keys (src dst : AccountId) (hne : src ≠ dst) (p : Partition) (l : Ledger)
    (hempty : l.bal (p.key dst) = none) :
    (afterRow src dst p l).bal (p.key src) = none ∧
    (afterRow src dst p l).bal (p.key dst) = l.bal (p.key src) := by
  unfold afterRow
  split <;> simp_all [Ledger.setBal]

def relocateRows {σ} (src dst : AccountId) (rows : List Partition) : Prog σ Unit :=
  seq (rows.map (relocatePresent src dst))

def afterRows (src dst : AccountId) (rows : List Partition) (l : Ledger) : Ledger :=
  rows.foldl (fun state p => afterRow src dst p state) l

theorem relocateRows_run {σ} (src dst : AccountId) (hne : src ≠ dst)
    (rows : List Partition) (hn : rows.Nodup) (w : World σ)
    (hempty : ∀ p ∈ rows, w.ledger.bal (p.key dst) = none) :
    (relocateRows src dst rows).run w = .ok ((), {w with ledger := afterRows src dst rows w.ledger}) := by
  induction rows generalizing w with
  | nil => rfl
  | cons p ps ih =>
    obtain ⟨hp, hu⟩ := List.nodup_cons.1 hn
    simp only [relocateRows, List.map_cons, seq, run_bind',
      relocatePresent_run src dst hne p w (hempty p List.mem_cons_self)]
    apply ih hu
    intro t ht
    have htp : t ≠ p := fun e => hp (e ▸ ht)
    rw [afterRow_other src dst htp]
    exact hempty t (List.mem_cons_of_mem p ht)

theorem afterRows_frame (src dst : AccountId) (rows : List Partition) (l : Ledger)
    (a : AccountId) (p : Partition) (hp : p ∉ rows) :
    (afterRows src dst rows l).bal (p.key a) = l.bal (p.key a) := by
  induction rows generalizing l with
  | nil => rfl
  | cons t ts ih =>
    simp only [List.mem_cons, not_or] at hp
    obtain ⟨hne, hts⟩ := hp
    exact (ih (afterRow src dst t l) hts).trans (afterRow_other src dst hne l a)

theorem afterRows_keys (src dst : AccountId) (hne : src ≠ dst)
    (rows : List Partition) (hn : rows.Nodup) (l : Ledger)
    (hempty : ∀ p ∈ rows, l.bal (p.key dst) = none) (p : Partition) (hp : p ∈ rows) :
    (afterRows src dst rows l).bal (p.key src) = none ∧
    (afterRows src dst rows l).bal (p.key dst) = l.bal (p.key src) := by
  induction rows generalizing l with
  | nil => cases hp
  | cons t ts ih =>
    obtain ⟨ht, hu⟩ := List.nodup_cons.1 hn
    change (afterRows src dst ts (afterRow src dst t l)).bal _ = _ ∧
      (afterRows src dst ts (afterRow src dst t l)).bal _ = _
    rcases List.mem_cons.1 hp with rfl | hp
    · rw [afterRows_frame src dst ts _ src p ht, afterRows_frame src dst ts _ dst p ht]
      exact afterRow_keys src dst hne p l (hempty p List.mem_cons_self)
    · have hne' : p ≠ t := fun e => ht (e ▸ hp)
      have h := ih hu (afterRow src dst t l) (fun q hq =>
        (afterRow_other src dst (p := t) (t := q) (fun e => ht (e ▸ hq)) l dst).trans
          (hempty q (List.mem_cons_of_mem t hq))) hp
      exact ⟨h.1, h.2.trans (afterRow_other src dst hne' l src)⟩

/-- Complete snapshot plus a successful preflight and destination stability: at the end of
the loop every snapshotted partition holds exactly its current source option at its destination.
The result distinguishes a stored zero from absence even at the destination. -/
theorem every_snapshot_balance (before : Ledger) (src dst : AccountId) (hne : src ≠ dst)
    (snap : Snapshot before src) (atLoop : World σ)
    (clear : ∀ p ∈ snap.rows, before.bal (p.key dst) = none)
    (stable : ∀ p ∈ snap.rows, atLoop.ledger.bal (p.key dst) = before.bal (p.key dst)) :
    ∃ out, (relocateRows src dst snap.rows).run atLoop = .ok ((), out) ∧
      ∀ (p : Partition), (before.bal (p.key src)).isSome →
        out.ledger.bal (p.key src) = none ∧ out.ledger.bal (p.key dst) = atLoop.ledger.bal (p.key src) := by
  have empty := fun p hp => (stable p hp).trans (clear p hp)
  exact ⟨_, relocateRows_run src dst hne _ snap.unique atLoop empty,
    fun p hp => afterRows_keys src dst hne _ snap.unique _ empty p ((snap.exact p).2 hp)⟩

theorem relocateRows_within {σ} (src dst : AccountId) (rows : List Partition) :
    (relocateRows (σ := σ) src dst rows).Within {moves := true} := by
  apply Prog.Within.seq
  intro op h
  obtain ⟨p, _, rfl⟩ := List.mem_map.1 h
  unfold relocatePresent
  effects

theorem relocateRows_supply (src dst : AccountId) (rows : List Partition) (w w' : World σ)
    (h : (relocateRows src dst rows).run w = .ok ((), w')) : w'.ledger.supply = w.ledger.supply :=
  (relocateRows_within src dst rows).supply_eq rfl rfl rfl h

end Iroha.Isi.Account.Rekey
