import ParliamentUpgrade.ActivationReadiness

/-! Observable row writes during a successful block-start traversal. The earlier
rows determine the store on which the target's checks run. Later activations may
change the selection while preserving the target's published descriptors. -/

-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.ActivationRust
open Upgrade (Block Store)

/-- Keep each row's actual result, including its optional event, in execution
order. A refusal anywhere prevents this traversal from returning a journal. -/
def runRowsJournal (b : Block) (s : Store) : List Work → Option (List RowResult × Store)
  | [] => some ([], s)
  | w :: ws => do
    let row ← runRow b w.id w.record s (w.observations s)
    let (later, last) ← runRowsJournal b row.store ws
    return (row :: later, last)

/-- Projecting away the writes gives exactly the original production fold,
including its refusal result. -/
theorem journal_refines (b : Block) (s : Store) (ws : List Work) :
    (runRowsJournal b s ws).map Prod.snd = runRows b s ws := by
  induction ws generalizing s with
  | nil => rfl
  | cons w ws ih =>
    cases h : runRow b w.id w.record s (w.observations s) with
    | none => simp [runRows, runRowsJournal, h]
    | some row =>
      cases next : runRowsJournal b row.store ws <;>
        simp [runRows, runRowsJournal, h, ← ih row.store, next]

private theorem journal_of_rows {b s ws final} (h : runRows b s ws = some final) :
    ∃ rows, runRowsJournal b s ws = some (rows, final) := by
  rw [← journal_refines, Option.map_eq_some_iff] at h
  obtain ⟨⟨rows, endStore⟩, hj, rfl⟩ := h
  exact ⟨rows, hj⟩

private theorem journal_cons {b s w ws rows final}
    (h : runRowsJournal b s (w :: ws) = some (rows, final)) :
    ∃ row tail, runRow b w.id w.record s (w.observations s) = some row ∧
      runRowsJournal b row.store ws = some (tail, final) ∧ rows = row :: tail := by
  cases run : runRow b w.id w.record s (w.observations s) with
  | none => simp [runRowsJournal, run] at h
  | some row =>
    cases rest : runRowsJournal b row.store ws with
    | none => simp [runRowsJournal, run, rest] at h
    | some pair =>
      rcases pair with ⟨tail, endStore⟩
      simp [runRowsJournal, run, rest] at h
      rcases h with ⟨rfl, rfl⟩
      exact ⟨row, tail, rfl, rest, rfl⟩

private theorem journal_length {b s ws rows final} (h : runRowsJournal b s ws = some (rows, final)) :
    rows.length = ws.length := by
  induction ws generalizing s rows with
  | nil => cases h; rfl
  | cons w ws ih =>
    obtain ⟨row, tail, _, next, rfl⟩ := journal_cons h
    simp only [List.length_cons, ih next]

private theorem journal_append {b s before xs ys earlier later final}
    (first : runRowsJournal b s xs = some (earlier, before))
    (last : runRowsJournal b before ys = some (later, final)) :
    runRowsJournal b s (xs ++ ys) = some (earlier ++ later, final) := by
  induction xs generalizing s earlier with
  | nil => cases first; exact last
  | cons w xs ih =>
    obtain ⟨row, tail, run, next, rfl⟩ := journal_cons first
    simp [runRowsJournal, run, ih next]

/-- A row can always be settled when the support lookup completes and the activated
branch's installers are available. Missing support and protocol rejection still
take their ordinary branches. -/
theorem row_complete {b id r s} {x : Observations} (lookup : x.support ≠ .refusal) (installs : x.installs = true) :
    ∃ row, runRow b id r s x = some row := by
  obtain ⟨flag, release⟩ : ∃ flag, (checks x).releaseChecks = some flag := by
    cases hs : x.support with
    | refusal => exact (lookup hs).elim
    | missing => exact ⟨true, by simp [checks, releaseCheck, hs]⟩
    | supported => exact ⟨nativePass x.native, by simp [checks, releaseCheck, hs]⟩
  obtain ⟨result, stage⟩ : ∃ result, Upgrade.settleOne b id r s (checks x) = some result := by
    unfold Upgrade.settleOne
    split
    · exact ⟨_, rfl⟩
    · split
      · rw [release]; exact ⟨_, rfl⟩
      · exact ⟨_, rfl⟩
  rcases result with ⟨outcome, next⟩
  rw [runRow_refines, stage]
  simp [observe, installs]

/-- Concrete service availability ensures traversal of an arbitrary prefix or
suffix completes, including rows that lapse. -/
theorem rows_complete {b start} {ws : List Work}
    (available : ∀ w ∈ ws, ∀ s, (w.observations s).support ≠ .refusal ∧ (w.observations s).installs = true) :
    ∃ final, runRows b start ws = some final := by
  induction ws generalizing start with
  | nil => exact ⟨start, rfl⟩
  | cons w ws ih =>
    have service := available w (List.mem_cons_self ..) start
    obtain ⟨row, ran⟩ := row_complete (b := b) (id := w.id) (r := w.record) (s := start) service.1 service.2
    obtain ⟨last, finish⟩ := ih (start := row.store) (fun _ h => available _ (List.mem_cons_of_mem _ h))
    exact ⟨last, by simpa [runRows, ran] using finish⟩

/-- A suffix consisting only of skips and lapses leaves the entire incoming
store untouched. This also covers an empty suffix. -/
theorem journal_without_activation {b s ws rows final}
    (h : runRowsJournal b s ws = some (rows, final))
    (without : ∀ row ∈ rows, row.outcome ≠ .activated) : final = s := by
  induction ws generalizing s rows with
  | nil => cases h; rfl
  | cons w ws ih =>
    obtain ⟨row, tail, run, next, rfl⟩ := journal_cons h
    exact (ih next (fun a ha => without a (List.mem_cons_of_mem _ ha))).trans
      (Upgrade.unactivated_frame (completed_row run) (without row (List.mem_cons_self ..)))

/-- Successful execution of the full worklist containing a ready target. The recorded
event occupies the target's position. Every new and old descriptor survives the
suffix. Its final selection equals the target's successor whenever the suffix has no
further activation. Final release, output and retirement checks run on the final store. -/
theorem ready_in_block {b start before final pre post catalog finish} {target : Work}
    (earlier : runRows b start pre = some before)
    (ready : RowReady b target.id target.record before (target.observations before))
    (later : runRows b (activatedRow b target.id target.record before (target.observations before)).store post = some final)
    (catalogOk : catalog = true) (finished : canCommit (finish final) = true) :
    let active := activatedRow b target.id target.record before (target.observations before)
    runBlock catalog b start (pre ++ target :: post) finish = some final ∧
    (∃ prefixRows suffixRows,
      runRowsJournal b start (pre ++ target :: post) = some (prefixRows ++ active :: suffixRows, final) ∧
      prefixRows.length = pre.length ∧
      ((∀ r ∈ suffixRows, r.outcome ≠ .activated) → final.selection = target.record.changeSet.successor)) ∧
    (∀ k d, (k, d) ∈ publications (target.observations before).descriptors → final.definitions k = some d) ∧
    (∀ k d, start.definitions k = some d → final.definitions k = some d) := by
  let active := activatedRow b target.id target.record before (target.observations before)
  have ran : runRow b target.id target.record before (target.observations before) = some active := runRow_of_ready ready
  obtain ⟨prefixRows, preJ⟩ := journal_of_rows earlier
  obtain ⟨suffixRows, postJ⟩ := journal_of_rows later
  change runRowsJournal b active.store post = some (suffixRows, final) at postJ
  have joined := journal_append preJ (show runRowsJournal b before (target :: post) =
    some (active :: suffixRows, final) by simp [runRowsJournal, ran, postJ])
  have fold : runRows b start (pre ++ target :: post) = some final := by rw [← journal_refines, joined]; rfl
  refine ⟨by simp [runBlock, catalogOk, fold, finished], ⟨prefixRows, suffixRows, joined, journal_length preJ, ?_⟩,
    ?_, fun _ _ old => Upgrade.fold_preserves_definitions (completed_rows fold) old⟩
  · intro noMore
    rw [journal_without_activation postJ noMore]
    rfl
  · intro k d added
    have authorized := (Upgrade.activated_iff.mp (completed_row ran)).1
    exact Upgrade.fold_preserves_definitions (completed_rows later) (Upgrade.published_new authorized.fresh added)

end ParliamentUpgrade.ActivationRust
