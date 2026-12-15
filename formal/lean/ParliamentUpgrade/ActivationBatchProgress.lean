import ParliamentUpgrade.ActivationReadiness

/-! Observable row writes during a successful block-start traversal. The earlier
rows determine the store on which the target's checks run. Later activations may
change the selection while preserving the target's published descriptors. -/

-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(

namespace ParliamentUpgrade.ActivationRust
open Upgrade (Block Store)

/-- Keep each row's actual result, including its optional event, in execution
order. A refusal anywhere prevents this traversal from returning a journal. -/
def runRowsJournalFrom (b : Block) (waiting : Bool) (s : Store) : List Work → Option (List RowResult × Store)
  | [] => some ([], s)
  | w :: ws => do
    let row ← stepRow b waiting s w
    let (later, last) ← runRowsJournalFrom b (advance b waiting w row) row.store ws
    return (row :: later, last)

def runRowsJournal (b : Block) (s : Store) := runRowsJournalFrom b false s

private theorem journal_refines_from (b : Block) (waiting : Bool) (s : Store) (ws : List Work) :
    (runRowsJournalFrom b waiting s ws).map Prod.snd = runRowsFrom b waiting s ws := by
  induction ws generalizing waiting s with
  | nil => rfl
  | cons w ws ih =>
    cases h : stepRow b waiting s w with
    | none => simp [runRowsFrom, runRowsJournalFrom, h]
    | some row =>
      cases next : runRowsJournalFrom b (advance b waiting w row) row.store ws <;>
        simp [runRowsFrom, runRowsJournalFrom, h, ← ih, next]

/-- Projecting away the writes gives exactly the original production fold,
including its refusal result. -/
theorem journal_refines (b : Block) (s : Store) (ws : List Work) :
    (runRowsJournal b s ws).map Prod.snd = runRows b s ws := journal_refines_from b false s ws

private theorem journal_of_rows {b s ws final} (h : runRows b s ws = some final) :
    ∃ rows, runRowsJournal b s ws = some (rows, final) := by
  rw [← journal_refines, Option.map_eq_some_iff] at h
  obtain ⟨⟨rows, endStore⟩, hj, rfl⟩ := h
  exact ⟨rows, hj⟩

private theorem journal_cons {b waiting s w ws rows final}
    (h : runRowsJournalFrom b waiting s (w :: ws) = some (rows, final)) :
    ∃ row tail, stepRow b waiting s w = some row ∧
      runRowsJournalFrom b (advance b waiting w row) row.store ws = some (tail, final) ∧ rows = row :: tail := by
  cases run : stepRow b waiting s w with
  | none => simp [runRowsJournalFrom, run] at h
  | some row =>
    cases rest : runRowsJournalFrom b (advance b waiting w row) row.store ws with
    | none => simp [runRowsJournalFrom, run, rest] at h
    | some pair =>
      rcases pair with ⟨tail, endStore⟩
      simp [runRowsJournalFrom, run, rest] at h
      rcases h with ⟨rfl, rfl⟩
      exact ⟨row, tail, rfl, rest, rfl⟩

/-- A predecessor that still has time to gather support blocks every later
activation in this pass. Even a lapse cannot release the barrier. -/
theorem blocked_suffix {b s ws rows final}
    (h : runRowsJournalFrom b true s ws = some (rows, final)) :
    final = s ∧ ∀ row ∈ rows, row.outcome ≠ .activated := by
  induction ws generalizing s rows with
  | nil => cases h; exact ⟨rfl, by simp⟩
  | cons w ws ih =>
    obtain ⟨row, tail, run, next, rfl⟩ := journal_cons h
    have blocked : row.store = s ∧ row.outcome ≠ .activated := by
      cases selected : due w.record b.height with
      | false =>
        simp [stepRow, runRow, selected] at run
        cases run
        exact ⟨rfl, by intro impossible; cases impossible⟩
      | true =>
        cases later : hasLater w.record b.height <;>
          simp [stepRow, selected, blockedRow, later] at run <;> cases run <;>
          exact ⟨rfl, by intro impossible; cases impossible⟩
    have sticky : advance b true w row = true := rfl
    rw [sticky] at next
    obtain ⟨frame, rest⟩ := ih next
    exact ⟨frame.trans blocked.1, List.forall_mem_cons.mpr ⟨blocked.2, rest⟩⟩

private theorem journal_length {b waiting s ws rows final} (h : runRowsJournalFrom b waiting s ws = some (rows, final)) :
    rows.length = ws.length := by
  induction ws generalizing waiting s rows with
  | nil => cases h; rfl
  | cons w ws ih =>
    obtain ⟨row, tail, _, next, rfl⟩ := journal_cons h
    simp only [List.length_cons, ih next]

private theorem journal_append {b s before xs ys earlier later final}
    (clear : Clear b s xs)
    (first : runRowsJournal b s xs = some (earlier, before))
    (last : runRowsJournal b before ys = some (later, final)) :
    runRowsJournal b s (xs ++ ys) = some (earlier ++ later, final) := by
  induction xs generalizing s earlier with
  | nil => cases first; exact last
  | cons w xs ih =>
    obtain ⟨row, tail, run, next, rfl⟩ := journal_cons first
    obtain ⟨nextFlag, rest⟩ := clear row run
    rw [nextFlag] at next
    have tailRun := ih rest next
    unfold runRowsJournal at tailRun ⊢
    simp [runRowsJournalFrom, run, nextFlag, tailRun]

/-- A row can be settled with local release support and available installers.
Missing validator statements and protocol rejection take their ordinary branches. -/
theorem row_complete {b id r s} {x : Observations} (encodes : x.predecessorEncodes = true)
    (lookup : x.support = .supported) (installs : x.installs = true) :
    ∃ row, runRow b id r s x = some row := by
  have release : (checks x).releaseChecks = some (nativePass x.native) := by
    simp [checks, releaseCheck, lookup]
  obtain ⟨result, stage⟩ : ∃ result, Upgrade.settleOne b id r s (checks x) = some result := by
    unfold Upgrade.settleOne
    split
    · exact ⟨_, rfl⟩
    · split
      · rw [checks_known, encodes]
        simp only [Bool.not_true, Bool.false_eq_true, if_false]
        split <;> exact ⟨_, rfl⟩
      · split
        · rw [release]; exact ⟨_, rfl⟩
        · exact ⟨_, rfl⟩
  rcases result with ⟨outcome, next⟩
  rw [runRow_refines, stage]
  simp [observe, installs]

/-- Availability of the fallible checks. No service result is needed by a blocked row. -/
def Available (w : Work) (s : Store) : Prop :=
  (w.observations s).predecessorEncodes = true ∧
  (w.observations s).support = .supported ∧ (w.observations s).installs = true

private theorem complete_from {b waiting start} {ws : List Work}
    (available : ∀ w ∈ ws, ∀ s, Available w s) :
    ∃ final, runRowsFrom b waiting start ws = some final := by
  induction ws generalizing waiting start with
  | nil => exact ⟨start, rfl⟩
  | cons w ws ih =>
    have service := available w (List.mem_cons_self ..) start
    obtain ⟨row, ran⟩ : ∃ row, stepRow b waiting start w = some row := by
      unfold stepRow
      split
      · exact ⟨_, rfl⟩
      · exact row_complete service.1 service.2.1 service.2.2
    obtain ⟨last, finish⟩ := ih (waiting := advance b waiting w row) (start := row.store)
      (fun _ h => available _ (List.mem_cons_of_mem _ h))
    exact ⟨last, by simpa [runRowsFrom, ran] using finish⟩

/-- Concrete service availability ensures traversal of an arbitrary prefix or
suffix completes, including rows that lapse. -/
theorem rows_complete {b start} {ws : List Work}
    (available : ∀ w ∈ ws, ∀ s, Available w s) :
    ∃ final, runRows b start ws = some final := complete_from available

private theorem no_activation_from {b waiting s ws rows final}
    (h : runRowsJournalFrom b waiting s ws = some (rows, final))
    (without : ∀ row ∈ rows, row.outcome ≠ .activated) : final = s := by
  induction ws generalizing waiting s rows with
  | nil => cases h; rfl
  | cons w ws ih =>
    obtain ⟨row, tail, run, next, rfl⟩ := journal_cons h
    apply (ih next (fun a ha => without a (List.mem_cons_of_mem _ ha))).trans
    unfold stepRow at run
    split at run
    · unfold blockedRow at run; split at run <;> cases run <;> rfl
    · exact Upgrade.unactivated_frame (completed_row run) (without row (List.mem_cons_self ..))

/-- A suffix consisting only of skips and lapses leaves the entire incoming
store untouched. This also covers an empty suffix. -/
theorem journal_without_activation {b s ws rows final}
    (h : runRowsJournal b s ws = some (rows, final))
    (without : ∀ row ∈ rows, row.outcome ≠ .activated) : final = s :=
  no_activation_from h without

/-- Successful execution of the full worklist containing a ready target. The recorded
event occupies the target's position. Every new and old descriptor survives the
suffix. Its final selection equals the target's successor whenever the suffix has no
further activation. Final release, output and retirement checks run on the final store. -/
theorem ready_in_block {b start before final pre post catalog finish} {target : Work}
    (earlier : runRows b start pre = some before) (clear : Clear b start pre)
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
  have step : stepRow b false before target = some active := ran
  have next : advance b false target active = false := by simp [advance, active, activatedRow]
  have joined := journal_append clear preJ (show runRowsJournal b before (target :: post) =
    some (active :: suffixRows, final) by
      unfold runRowsJournal at postJ ⊢
      simp [runRowsJournalFrom, step, next, postJ])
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
