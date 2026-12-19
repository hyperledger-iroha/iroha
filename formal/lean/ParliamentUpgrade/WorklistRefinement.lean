import ParliamentUpgrade.WorklistSource
import ParliamentUpgrade.ActivationBatchProgress

/-! Block-start worklist refinement from the enumerated World table. Uniqueness
and the frame for mutable installer calls suffice to justify every row re-read. -/
-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.Worklist
open Iroha.Isi.Runtime.ChangeSets (Record)
open Upgrade (Block Store)
open ActivationRust (Work)

theorem mem_key {table height eff id} : (eff, id) ∈ keys height table ↔
    ∃ r, (id, r) ∈ table ∧ r.status = .scheduled ∧ r.changeSet.effective = eff ∧ eff ≤ height := by
  simp only [keys, List.mem_mergeSort, List.mem_map, List.mem_filter, ActivationRust.due,
    Bool.and_eq_true, beq_iff_eq, decide_eq_true_eq]
  constructor
  · rintro ⟨⟨k,r⟩, ⟨m, hs, le⟩, eq⟩
    cases eq
    exact ⟨r, m, hs, rfl, le⟩
  · rintro ⟨r, m, hs, rfl, le⟩
    exact ⟨(_, r), ⟨m, hs, le⟩, rfl⟩

theorem ordered_keys (height table) : (keys height table).Pairwise (fun a b => order a b = true) := by
  apply List.pairwise_mergeSort
  · intro a b c; simp only [order, decide_eq_true_eq]; omega
  · intro a b; simp [order]; omega

theorem unique_ids {table : Table} (unique : (table.map Prod.fst).Nodup) (h : Nat) :
    ((keys h table).map Prod.snd).Nodup := by
  unfold keys
  apply ((List.mergeSort_perm ..).map Prod.snd).nodup_iff.mpr
  simp only [List.map_map]
  exact ((List.filter_sublist ..).map Prod.fst).nodup unique

theorem read_member {table : Table} (u : (table.map Prod.fst).Nodup)
    {id r} (m : (id, r) ∈ table) : table.lookup id = some r := by
  induction table with
  | nil => cases m
  | cons hd rest ih =>
    obtain ⟨k, v⟩ := hd
    obtain ⟨fresh, ur⟩ := List.nodup_cons.mp u
    rcases List.mem_cons.mp m with eq | later
    · cases eq; simp
    · have idmem : id ∈ rest.map Prod.fst := List.mem_map.mpr ⟨_, later, rfl⟩
      have ne : id ≠ k := fun h => fresh (h ▸ idmem)
      simp [List.lookup_cons, beq_false_of_ne ne, ih ur later]

/-- With native map uniqueness, every selected row reads back under its original ID.
In particular a stale row is selected even after its effective height. -/
theorem mem_work {table : Table} {height id r} (obs : Observe)
    (unique : (table.map Prod.fst).Nodup) (m : (id, r) ∈ table) :
    (⟨id, r, obs id r⟩ : Work) ∈ work height table obs ↔ r.status = .scheduled ∧ r.changeSet.effective ≤ height := by
  have read := read_member unique m
  simp only [work, collect, List.mem_filterMap]
  constructor
  · rintro ⟨⟨eff,k⟩, mem, eq⟩
    cases hk : table.lookup k with
    | none => simp [hk] at eq
    | some v =>
      simp only [hk, Option.map_some, Option.some.injEq] at eq
      cases eq
      obtain ⟨orig, stored, hs, he, le⟩ := mem_key.mp mem
      have same := read_member unique stored
      rw [hk] at same
      cases same
      exact ⟨hs, he ▸ le⟩
  · rintro ⟨hs, le⟩
    exact ⟨(r.changeSet.effective, id), mem_key.mpr ⟨r, m, hs, rfl, le⟩, by simp [read]⟩

def Frame (effects : Effects) : Prop :=
  ∀ id row read k, k ≠ id → effects id row read k = read k

theorem dispatch_eq {b : Block} {r id s x} (hd : ActivationRust.due r b.height = true) :
    dispatch b id r s x = ActivationRust.runRow b id r s x := by
  simp [ActivationRust.runRow, hd, dispatch]

/-- A scheduled row whose support window has closed is processed into a lapse with its
original store, the current height in its terminal record, and a lapse event for this exact ID. -/
theorem overdue_dispatch {b : Block} {id r s x}
    (hs : r.status = .scheduled) (started : r.changeSet.effective ≤ b.height)
    (late : Upgrade.windowEnd r ≤ b.height) :
    dispatch b id r s x = some ⟨.lapsed, {r with status := .lapsed b.height}, s,
      some (.lapsed, id, b.height, none)⟩ := by
  have due : ActivationRust.due r b.height = true := by
    simp [ActivationRust.due, hs, started]
  rw [dispatch_eq due, ActivationRust.runRow_refines, Upgrade.overdue_lapses hs started late]
  rfl

/-- A row that waits inside its support window is left as it was read, with the incoming
store and no event. -/
theorem waiting_dispatch {b : Block} {id r s x}
    (denied : ActivationRust.ready b.verify b.committee id b.height b.nowMs r = false)
    (later : ActivationRust.hasLater r b.height = true)
    (known : x.predecessorEncodes = true) (pred : s.selection = r.changeSet.predecessor) :
    dispatch b id r s x = some ⟨.skipped, r, s, none⟩ := by
  simp [dispatch, ActivationRust.runDue, denied, later, known, pred]

private theorem join_branch {α β : Type} (p : Prop) [Decidable p] (x y : Option α) (k : α → Option β) :
    (if p then x >>= k else y >>= k) = (if p then x else y) >>= k := by
  split <;> rfl

private theorem journal_eq (b : Block) (obs : Observe) {effects : Effects} (frame : Frame effects)
    (ks : List Key) (initial : ReadTable)
    (due : ∀ k ∈ ks, ∀ r, initial k.2 = some r → ActivationRust.due r b.height = true)
    (unique : (ks.map Prod.snd).Nodup) (read : ReadTable)
    (same : ∀ k ∈ ks, read k.2 = initial k.2) (s : Store) :
    ∀ waiting, journalFrom b obs effects waiting ks read s =
      ActivationRust.runRowsJournalFrom b waiting s (collect initial obs ks) := by
  intro waiting
  induction ks generalizing read s waiting with
  | nil => rfl
  | cons k rest ih =>
    rcases k with ⟨eff, id⟩
    have cur := same (eff, id) (List.mem_cons_self ..)
    obtain ⟨fresh, tail⟩ := List.nodup_cons.mp unique
    have nextDue := fun k (m : k ∈ rest) => due k (List.mem_cons_of_mem _ m)
    have eqTail := fun k (m : k ∈ rest) => same k (List.mem_cons_of_mem _ m)
    cases rd : initial id with
    | none => simpa [journalFrom, collect, cur, rd] using ih nextDue tail read eqTail s waiting
    | some r =>
      have ok := due (eff,id) (List.mem_cons_self ..) r rd
      simp only [journalFrom, cur, rd, collect, List.filterMap_cons, Option.map_some,
        ActivationRust.runRowsJournalFrom, dispatch_eq ok, ActivationRust.stepRow,
        ActivationRust.advance, ok, Bool.and_true, Bool.true_and, join_branch]
      cases step : (if waiting then some (ActivationRust.blockedRow b id r s)
          else ActivationRust.runRow b id r s (obs id r s)) with
      | none => rfl
      | some row =>
        have untouched : ∀ k ∈ rest,
            (if k.2 = id then some row.record else effects id row read k.2) = initial k.2 := by
          intro k m
          have keyMem : k.2 ∈ rest.map Prod.snd := List.mem_map.mpr ⟨k, m, rfl⟩
          have ne : k.2 ≠ id := fun eq => fresh (eq ▸ keyMem)
          simp [ne, frame _ _ _ _ ne, eqTail k m]
        have next := ih nextDue tail (fun k => if k = id then some row.record else effects id row read k)
          untouched row.store
        cases skip : row.outcome == .skipped <;>
          simp only [bind, Option.bind, skip, Bool.false_eq_true, if_false, if_true,
            next, ih nextDue tail read eqTail row.store, collect]

theorem journal_refines (b s table obs effects)
    (unique : (table.map Prod.fst).Nodup) (frame : Frame effects) :
    journal b obs effects (keys b.height table) (fun id => table.lookup id) s =
      ActivationRust.runRowsJournal b s (work b.height table obs) := by
  have due : ∀ k ∈ keys b.height table, ∀ r, table.lookup k.2 = some r →
      ActivationRust.due r b.height = true := by
    rintro ⟨eff,id⟩ mem r read
    obtain ⟨orig, stored, hs, he, le⟩ := mem_key.mp mem
    rw [read_member unique stored] at read
    cases read
    simp [ActivationRust.due, hs, he, le]
  exact journal_eq b obs frame (keys b.height table) (fun id => table.lookup id) due
    (unique_ids unique _) _ (fun _ _ => rfl) s false

theorem run_refines (cat b s table obs effects finish)
    (unique : (table.map Prod.fst).Nodup) (frame : Frame effects) :
    run cat b s table obs effects finish =
    ActivationRust.runBlock cat b s (work b.height table obs) finish := by
  simp only [run, ActivationRust.runBlock, loop, journal_refines b s table obs effects unique frame,
    ActivationRust.journal_refines]

theorem completed_block {cat b s table obs effects finish t}
    (unique : (table.map Prod.fst).Nodup) (frame : Frame effects)
    (done_ : run cat b s table obs effects finish = some t) :
    Upgrade.finishBlock b s ((work b.height table obs).map ActivationRust.modelWork)
      (fun u => ActivationRust.canCommit (finish u)) = some t :=
  ActivationRust.completed_block (by rwa [run_refines _ _ _ _ _ _ _ unique frame] at done_)

end ParliamentUpgrade.Worklist
