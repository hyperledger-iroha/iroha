import Amx.Coordinator

/-! Completeness of the positive vote path. Count fresh certified deliveries, so that the
finite progress measure is the number of distinct participant votes still outstanding. -/

-- Rust: crates/iroha_data_model/src/sumeragi_amx/state.rs::fn relay_prepared(
-- Rust: crates/iroha_data_model/src/sumeragi_amx/tracker.rs::fn verify_record(
-- Rust: crates/iroha_core/src/sumeragi/amx/mod.rs::fn execute_relay_prepared_original(

namespace Amx
open Iroha Iroha.Isi.Amx

/-- Inputs for the next timely fresh Yes, in any participant order. The global guards
authenticate the certificate against the registered tracker and check participant membership. -/
structure Ballot (ctx : GCtx) (w : World GState) (tx : Nat) where
  proof : RecordProof
  entry : Entry
  participant : Nat
  effects : Nat
  openRow : openEntry w.fam tx = some entry
  record : proof.record = .prepared ⟨tx, participant, some effects⟩
  admitted : Passed (voteGuards ctx w.fam entry proof ⟨tx, participant, some effects⟩)
  fresh : entry.yes.any (fun y => y.1 == participant) = false
  timely : entry.begun.due ctx.height ctx.time = false

/-- The state computed by the admitted ballot. -/
def Ballot.next {ctx w tx} (v : Ballot ctx w tx) : World GState :=
  { w with fam := counted ctx w.fam v.entry ⟨tx, v.participant, some v.effects⟩ }

theorem Ballot.executes {ctx w tx} (v : Ballot ctx w tx) :
    (relay ctx v.proof).run w = .ok ((), v.next) := by
  exact relay_ok.2 (.inr ⟨v.entry, _, by rw [v.record]; exact v.openRow, v.record, v.admitted,
    .inr ⟨v.fresh, rfl⟩⟩)

/-- Consecutive progress opportunities. Each proof and its capture guards may differ, as
may the local height and time, provided every delivery occurs before both cutoffs. -/
inductive YesRun (tx : Nat) : World GState → Nat → World GState → Prop
  | stop (w : World GState) : YesRun tx w 0 w
  | deliver {w target count} (ctx : GCtx) (v : Ballot ctx w tx) (rest : YesRun tx v.next count target) :
      YesRun tx w (count+1) target

private theorem Ballot.records {ctx w tx} (v : Ballot ctx w tx) :
    ∀ r ∈ w.fam.written, r ∈ v.next.fam.written := by
  simp only [Ballot.next, counted]
  split
  · exact fun _ h => h
  · exact fun _ => List.mem_append_left _

private theorem YesRun.records {tx w n target} (run : YesRun tx w n target) :
    ∀ r ∈ w.fam.written, r ∈ target.fam.written := by
  induction run with
  | stop => exact fun _ h => h
  | deliver ctx v _ ih => exact fun r h => ih r (v.records r h)

private theorem vote_lookup {f : GState} {tx : Nat} {e : Entry} (vs : List (Nat × Nat))
    (h : openEntry f tx = some e) : openEntry (recordYes f tx vs) tx = some { e with yes := vs } := by
  have row := Option.filter_eq_some_iff.mp h
  have id := (entry_mem row.1).2
  let upd := fun (z : Entry) => if z.begun.tx = tx then { z with yes := vs } else z
  have key : ((fun z : Entry => z.begun.tx == tx) ∘ upd) = (fun z : Entry => z.begun.tx == tx) := by
    funext z
    simp only [Function.comp, upd]
    split <;> rfl
  change ((f.entries.map upd).find? (fun z => z.begun.tx == tx)).filter _ = _
  rw [List.find?_map, key]
  change ((f.entry tx).map upd).filter _ = _
  rw [row.1]
  simp [upd, id, row.2]

/-- Every fresh Yes either decides Commit or leaves exactly one fewer vote outstanding.
Thus any complete run of the outstanding timely ballots reaches Commit. -/
theorem all_timely_yes_commit {tx w n target} (run : YesRun tx w n target) {e : Entry}
    (start : openEntry w.fam tx = some e) (incomplete : e.yes.length < e.begun.participants.length)
    (enough : e.begun.participants.length ≤ e.yes.length + n) : Decided target.fam tx .commit := by
  induction run generalizing e with
  | stop => omega
  | @deliver w target n ctx v rest ih =>
    have he := Option.some.inj (v.openRow.symm.trans start)
    subst e
    by_cases missing : v.entry.yes.length + 1 < v.entry.begun.participants.length
    · let votes := withVote v.entry v.participant v.effects
      have next : v.next.fam = recordYes w.fam tx votes := by
        simp [Ballot.next, counted, withVote, missing, votes]
      apply ih (e := { v.entry with yes := votes })
      · rw [next]
        exact vote_lookup votes v.openRow
      · simpa [votes, withVote] using missing
      · simp [votes, withVote]; omega
    · apply rest.records
      simp [Ballot.next, counted, withVote, missing, v.timely, decide']

end Amx
