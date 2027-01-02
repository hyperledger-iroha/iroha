import ParliamentUpgrade.ActivationRustSource

/-! Refinement of the Rust row dispatch over all represented inputs. The observation record
supplies the actual return values of the external calls in this iteration. The theorem
compares both returned worlds and local refusals, including failure of the activated-row
installers before the caller may commit the block transaction. -/

-- Rust: crates/iroha_core/src/runtime/change_set.rs::pub fn activate_due(
-- Rust: crates/iroha_core/src/runtime/vault_deposit_query.rs::fn selected(
-- Rust: crates/iroha_core/src/runtime/vault_deposit_query.rs::pub(super) fn preserves_reservation(
-- Rust: crates/iroha_core/src/runtime/vault_deposit_query.rs::pub(super) fn validate_transition(
-- Rust: crates/iroha_core/src/runtime/vault_deposit_query.rs::pub(super) fn validate_installation(
-- Rust: crates/iroha_data_model/src/runtime/lifecycle.rs::fn apply_with_identities(

namespace ParliamentUpgrade.ActivationRust
open Iroha.Isi.Runtime.ChangeSets
open Upgrade (Checks Store Block Outcome Definitions Publications)

theorem counts_refines : countsFor = Upgrade.countsFor := rfl

theorem support_refines : committeeSupports = Upgrade.committeeSupports := rfl

theorem saturating_add_refines : u64SatAdd = Iroha.Isi.Runtime.satAdd := by
  funext x y
  unfold u64SatAdd Iroha.Isi.Runtime.satAdd Iroha.Isi.Runtime.u64Max
  split <;> omega

theorem notice_refines : noticeElapsed = Upgrade.noticeElapsed := by
  funext r now
  simp only [noticeElapsed, Upgrade.noticeElapsed, saturating_add_refines]

theorem window_refines : supportWindowEnd = Upgrade.windowEnd := rfl

theorem later_refines : hasLater = Upgrade.hasLater := by
  funext r height
  simp only [hasLater, Upgrade.hasLater, saturating_add_refines, window_refines]

theorem ready_refines : ready = Upgrade.ready := by
  funext verify committee id height now r
  simp only [ready, inWindow, Upgrade.ready, notice_refines, support_refines, window_refines,
    Bool.and_assoc]
  rfl

theorem ready_authorized {b : Block} {id r} :
    ready b.verify b.committee id b.height b.nowMs r = true ↔ Upgrade.Authorization b id r := by
  rw [ready_refines, Upgrade.ready_iff]

/-- A placeholder identity is irrelevant when an encoder failed: the abstract otherChecks
is then false for every successor and publication table. -/
def publications (xs : List (Option Nat × Nat)) : Publications :=
  xs.map fun (k, d) => (k.getD 0, d)

def encoded (xs : List (Option Nat × Nat)) : Bool := xs.all fun x => x.1.isSome

def releaseCheck (x : Observations) : Option Bool :=
  match x.support with
  | .refusal => none
  | .missing => none
  | .supported => some (nativePass x.native)

/-- Release support alone cannot bypass the ordinary redemption check.
The check is observed for this successor and its effective height. The
ledger predicate itself is an input to the activation translation. -/
theorem release_requires_redemption {x : Observations}
    (passed : releaseCheck x = some true) : x.native .redemptionTransition = true := by
  cases h : x.support <;> simp [releaseCheck, h, nativePass] at passed
  grind

def checks (x : Observations) : Checks :=
  ⟨x.predecessorEncodes, publications x.descriptors, x.resolved,
    encoded x.descriptors && x.capacity && x.transitions && x.migration && x.sccpVerifiers,
    x.stranded.isSome, releaseCheck x⟩

theorem checks_known (x : Observations) : (checks x).predecessorKnown = x.predecessorEncodes := rfl

theorem collect_refines (defs : Definitions) (prev : Option Nat) (xs : List (Option Nat × Nat)) :
    collect defs prev xs =
      if encoded xs && Upgrade.checkPublications defs prev (publications xs)
      then some (publications xs) else none := by
  induction xs generalizing prev with
  | nil => simp [collect, publications, encoded, Upgrade.checkPublications]
  | cons x xs ih =>
    obtain ⟨k, d⟩ := x
    cases k with
    | none => simp [collect, encoded, publications]
    | some id =>
      have negate : (prev.any fun p => decide (p ≥ id)) = !(prev.all fun p => decide (p < id)) := by
        cases prev with
        | none => rfl
        | some p => by_cases h : p < id <;> simp [h, Nat.not_le] <;> omega
      simp only [collect, bind, Option.bind, negate]
      rw [ih]
      cases ord : prev.all (fun p => decide (p < id)) <;> cases hd : defs id <;>
        cases enc : encoded xs <;> cases tail : Upgrade.checkPublications defs (some id) (publications xs) <;>
        simp_all [publications, encoded, Upgrade.checkPublications]
      intro k hk
      exact Bool.noConfusion (enc none k hk)

private theorem members_larger {defs p xs} (ok : Upgrade.checkPublications defs (some p) xs = true)
    {k d} (m : (k, d) ∈ xs) : p < k := by
  induction xs generalizing p with
  | nil => cases m
  | cons h xs ih =>
    obtain ⟨i, v⟩ := h
    simp only [Upgrade.checkPublications, Bool.and_eq_true, Option.all_some, decide_eq_true_eq] at ok
    rcases List.mem_cons.mp m with h | h
    · cases h; exact ok.1.1
    · exact Nat.lt_trans ok.1.1 (ih ok.2 h)

private theorem unmentioned (xs : Publications) (k : Nat) (h : ∀ d, (k, d) ∉ xs) (defs : Definitions) :
    insertAll defs xs k = defs k := by
  induction xs generalizing defs with
  | nil => rfl
  | cons x xs ih =>
    rcases x with ⟨i, d⟩
    rw [insertAll, ih (fun v m => h v (List.mem_cons_of_mem _ m))]
    have ne : k ≠ i := by rintro rfl; exact h d (List.mem_cons_self ..)
    simp [ne]

private theorem member_installed {xs : Publications} {old : Definitions} {prev}
    (ok : Upgrade.checkPublications old prev xs = true) {k d} (m : (k, d) ∈ xs) (defs : Definitions) :
    insertAll defs xs k = some d := by
  induction xs generalizing prev defs with
  | nil => cases m
  | cons x xs ih =>
    obtain ⟨i, v⟩ := x
    have tail := (Bool.and_eq_true_iff.mp ok).2
    rw [insertAll]
    rcases List.mem_cons.mp m with m | m
    · cases m
      rw [unmentioned xs k (fun d m => (Nat.lt_irrefl k) (members_larger tail m))]
      simp
    · exact ih tail m _

theorem insert_refines {xs : Publications} {defs : Definitions} {prev}
    (ok : Upgrade.checkPublications defs prev xs = true) : insertAll defs xs = Upgrade.publish defs xs := by
  funext k
  by_cases h : ∃ d, (k, d) ∈ xs
  · obtain ⟨d, m⟩ := h
    rw [member_installed ok m, Upgrade.published_new ok m]
  · have absent : ∀ d, (k, d) ∉ xs := fun d hd => h ⟨d, hd⟩
    rw [unmentioned xs k absent]
    have no : xs.find? (fun p => p.1 == k) = none := by
      apply List.find?_eq_none.mpr
      rintro ⟨i, d⟩ hd eq
      have eq' : i = k := by simpa using eq
      exact absent d (eq' ▸ hd)
    simp [Upgrade.publish, no]

private theorem prepared (s : Store) (r : Record) (x : Observations) :
    (apply s r x).filter (fun _ => common x) =
      if Upgrade.applicable s r (checks x)
      then some ⟨r.changeSet.successor, publications x.descriptors⟩ else none := by
  simp only [apply, collect_refines, Upgrade.applicable, checks, common]
  by_cases hp : x.predecessorEncodes = true <;> by_cases pred : s.selection = r.changeSet.predecessor <;>
    simp [*, bne] <;> by_cases enc : encoded x.descriptors = true <;>
    by_cases pubok : Upgrade.checkPublications s.definitions none (publications x.descriptors) = true <;>
    simp [*] <;> cases res : x.resolved <;> simp [*] <;> rename_i v <;>
    by_cases succ : v = r.changeSet.successor <;> simp_all [Option.filter, Bool.and_assoc] <;>
    cases x.stranded <;> simp [and_assoc]

/-- Observe the model through the actual row/event projection and the fallible World writes. -/
def observe (b : Block) (id : Nat) (r : Record) (x : Observations) (o : Outcome) (s : Store) :
    Option RowResult :=
  let event := match o with
    | .skipped => none
    | .lapsed => some (.lapsed, id, b.height, none)
    | .activated => some (.activated, id, b.height, some r.changeSet.successor)
  if o == .activated && !x.installs then none
  else some ⟨o, Upgrade.History.writeOutcome b.height r o, s, event⟩

/-- Equality for every row, committee, signed-attestation list, store, release and callback
outcome. Descriptor insertion is extensional at every key. A refusal returns no row or event. -/
theorem runRow_refines (b : Block) (id : Nat) (r : Record) (s : Store) (x : Observations) :
    runRow b id r s x =
      (Upgrade.settleOne b id r s (checks x)).bind (fun (o, t) => observe b id r x o t) := by
  classical
  have skip : (!due r b.height) = (r.status != .scheduled || decide (b.height < r.changeSet.effective)) := by
    by_cases hs : r.status = .scheduled <;> by_cases h : r.changeSet.effective ≤ b.height <;> simp [due, bne, Nat.not_lt_of_ge, *] <;> omega
  simp only [runRow, runDue, skip, ready_refines, later_refines, prepared, Upgrade.settleOne]
  split
  · simp [observe, Upgrade.History.writeOutcome]
  · rw [checks_known]
    split
    · split
      · rfl
      · split <;> rfl
    · cases rd : Upgrade.ready b.verify b.committee id b.height b.nowMs r <;>
        cases ap : Upgrade.applicable s r (checks x) <;>
        simp [*, filterRelease, observe, Upgrade.History.writeOutcome]
      have pubok : Upgrade.checkPublications s.definitions none (publications x.descriptors) = true :=
        (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp (Bool.and_eq_true_iff.mp
          (Bool.and_eq_true_iff.mp ap).1).1).1).2
      cases rel : x.support <;> cases nat : nativePass x.native <;> cases ins : x.installs <;>
        simp [checks, releaseCheck, rel, nat, insert_refines pubok]

theorem completed_row {b id r s x row} (ok : runRow b id r s x = some row) :
    Upgrade.settleOne b id r s (checks x) = some (row.outcome, row.store) := by
  rw [runRow_refines] at ok
  cases step : Upgrade.settleOne b id r s (checks x) with
  | none => simp [step] at ok
  | some pair =>
    obtain ⟨o, t⟩ := pair
    cases o <;> cases ins : x.installs <;> simp [step, observe, ins] at ok <;> cases ok <;> rfl

private theorem supported_activation_native_pass {b id r s x row}
    (ok : runRow b id r s x = some row) (activated : row.outcome = .activated)
    (support : x.support = .supported) : nativePass x.native = true := by
  have settled := completed_row ok
  rw [activated] at settled
  simpa [checks, releaseCheck, support] using (Upgrade.activated_iff.mp settled).1.checked

/-- Every activation passed the ballot installation guard, even on first selection
when the default policy supplies the reservation. -/
theorem activation_checked_ballot_capacity {b id r s x row}
    (ok : runRow b id r s x = some row) (activated : row.outcome = .activated) :
    x.native .ballotCapacity = true := by
  have settled := completed_row ok
  rw [activated] at settled
  have checked := (Upgrade.activated_iff.mp settled).1.checked
  cases hs : x.support <;> cases hp : x.native .ballotCapacity <;>
    simp [checks, releaseCheck, hs, nativePass, hp] at checked ⊢

/-- Every activation passed the signed vault deposit query check on the scheduled
change, current selection and applied successor using the release catalog. -/
theorem activation_checked_vault_deposit {b id r s x row}
    (ok : runRow b id r s x = some row) (activated : row.outcome = .activated) :
    x.native .vaultDeposit = true := by
  have settled := completed_row ok
  rw [activated] at settled
  have checked := (Upgrade.activated_iff.mp settled).1.checked
  cases hs : x.support <;> cases hp : x.native .vaultDeposit <;>
    simp [checks, releaseCheck, hs, nativePass, hp] at checked ⊢

/-- Every activation passed the private sponsorship check on the predecessor
and the applied successor. The catalog supplies the native check result. -/
theorem activation_checked_private_sponsorship {b id r s x row}
    (ok : runRow b id r s x = some row) (activated : row.outcome = .activated) :
    x.native .privateSponsorship = true := by
  have settled := completed_row ok
  rw [activated] at settled
  have checked := (Upgrade.activated_iff.mp settled).1.checked
  cases hs : x.support <;> cases hp : x.native .privateSponsorship <;>
    simp [checks, releaseCheck, hs, nativePass, hp] at checked ⊢

/-- Successful activation requires the catalog's vault transition check on
the predecessor and applied selection. The returned Boolean is a native
observation, including on changes submitted outside the draft API. -/
theorem activation_checked_vault_deposit {b id r s x row}
    (ok : runRow b id r s x = some row) (activated : row.outcome = .activated) :
    x.native .vaultDeposit = true := by
  have settled := completed_row ok
  rw [activated] at settled
  have checked := (Upgrade.activated_iff.mp settled).1.checked
  cases hs : x.support <;> cases hp : x.native .vaultDeposit <;>
    simp [checks, releaseCheck, hs, nativePass, hp] at checked ⊢

/-- An activated row on a supporting release passed the catalog-dependent SCCP
accounting check, including the completion paths of outstanding obligations. -/
theorem supported_activation_checked_sccp {b id r s x row}
    (ok : runRow b id r s x = some row) (activated : row.outcome = .activated)
    (support : x.support = .supported) : x.native .sccpAccounting = true := by
  have passed := supported_activation_native_pass ok activated support
  cases hp : x.native .sccpAccounting <;> simp [nativePass, hp] at *

/-- Supported local activation passed the actual Parliament family's transition check. -/
theorem supported_activation_checked_parliament {b id r s x row}
    (ok : runRow b id r s x = some row) (activated : row.outcome = .activated)
    (support : x.support = .supported) : x.native .parliament = true := by
  have passed := supported_activation_native_pass ok activated support
  cases hp : x.native .parliament <;> simp [nativePass, hp] at *

/-- Supported activation passed the private sponsorship check at the effective height.
The native guard keeps the family together, requires signed child authority for a new
owner and checks the previous owner's disable height on a custody switch. -/
theorem supported_activation_checked_private_sponsorship {b id r s x row}
    (ok : runRow b id r s x = some row) (activated : row.outcome = .activated)
    (support : x.support = .supported) : x.native .privateSponsorship = true := by
  have passed := supported_activation_native_pass ok activated support
  cases hp : x.native .privateSponsorship <;> simp [nativePass, hp] at *

def modelWork (w : Work) : Upgrade.Work := ⟨w.id, w.record, fun s => checks (w.observations s)⟩

theorem completed_step {b waiting s w row} (ok : stepRow b waiting s w = some row) :
    Upgrade.settleStep b waiting s (modelWork w) = some (row.outcome, row.store) := by
  unfold stepRow at ok
  change (if waiting && due w.record b.height then
    some (if Upgrade.hasLater w.record b.height then Outcome.skipped else .lapsed, s)
    else Upgrade.settleOne b w.id w.record s (checks (w.observations s))) = _
  rw [← later_refines]
  split at ok
  · rename_i blocked
    rw [if_pos blocked]
    unfold blockedRow at ok
    split at ok <;> cases ok <;> simp [*]
  · rename_i clear
    rw [if_neg clear]
    exact completed_row ok

private theorem completed_from {b waiting s ws t} (ok : runRowsFrom b waiting s ws = some t) :
    Upgrade.settleAllFrom b waiting s (ws.map modelWork) = some t := by
  induction ws generalizing waiting s with
  | nil => exact ok
  | cons w ws ih =>
    cases h : stepRow b waiting s w with
    | none => simp [runRowsFrom, h] at ok
    | some row =>
      have tail := ih (waiting := advance b waiting w row) (s := row.store)
        (by simpa [runRowsFrom, h] using ok)
      have next : Upgrade.advance b waiting (modelWork w) row.outcome = advance b waiting w row := by
        cases hr : row.outcome <;> simp [Upgrade.advance, advance, modelWork, Upgrade.due, due, hr] <;> rfl
      simpa [Upgrade.settleAllFrom, completed_step h, next] using tail

/-- No processed row has forced the rest of this pass to wait. Empty and
terminal-only prefixes are clear regardless of service availability. -/
def Clear (b : Block) (s : Store) : List Work → Prop
  | [] => True
  | w :: ws => ∀ row, stepRow b false s w = some row →
    advance b false w row = false ∧ Clear b row.store ws

/-- Every completed iteration sequence has the abstract store for that exact order. -/
theorem completed_rows {b s ws t} (ok : runRows b s ws = some t) :
    Upgrade.settleAll b s (ws.map modelWork) = some t := completed_from ok

/-- If activate_due completes, the ordered abstract fold and the release checks return
the same selection and the same descriptor at every key. -/
theorem completed_block {catalogOk b s ws finish t} (ok : runBlock catalogOk b s ws finish = some t) :
    Upgrade.finishBlock b s (ws.map modelWork) (fun u => canCommit (finish u)) = some t := by
  cases catalogOk with
  | false => simp [runBlock] at ok
  | true =>
    cases rows : runRows b s ws with
    | none => simp [runBlock, rows] at ok
    | some next =>
      cases final : canCommit (finish next) <;> simp [runBlock, rows, final] at ok
      subst next
      simp [Upgrade.finishBlock, completed_rows rows, final]

end ParliamentUpgrade.ActivationRust
