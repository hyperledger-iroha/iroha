import ParliamentUpgrade.CorpusRules

/-! Refinement of the in-memory accumulator and board journal. Rust stores the journal
oldest first. Parliament's abstract history and the association-list representation of
the nullifier index are newest first. Local hash refusals are observable at either digest
call. The board's vector and map operations use the normal Rust collection semantics. -/

-- Rust: crates/iroha_parliament_ballot/src/corpus.rs::impl CorpusAccumulatorV1 {
-- Rust: crates/iroha_parliament_ballot/src/board.rs::fn accept(

namespace ParliamentUpgrade.CorpusRust
open Parliament

def project (b : Board) : Corpus :=
  ⟨b.journal.reverse.map Raw.view, b.state.aye, b.state.nay, b.state.abstain⟩

/-- Each nullifier is paired with the length of its older prefix. -/
def indexes : List Entry → List (Nat × Nat)
  | [] => []
  | e :: older => (e.nullifier, older.length) :: indexes older

private theorem indexes_length (es : List Entry) : (indexes es).length = es.length := by
  induction es <;> simp_all [indexes]

private theorem lookup_absent (k : Nat) (es : List Entry) :
    (indexes es).lookup k = none ↔ k ∉ es.map Entry.nullifier := by
  induction es with
  | nil => simp [indexes]
  | cons e rest ih =>
    by_cases he : k = e.nullifier
    · subst k; simp [indexes]
    · have off : (k == e.nullifier) = false := by simpa using he
      simpa [indexes, List.lookup_cons, off, he, Ne.symm he] using ih

/-- Digest of the complete accepted raw journal, including each canonical leaf's payload. -/
def journalRoot (h : Hashes) (ctx : Context) : List Raw → Option Nat
  | [] => h.empty ctx.profile ctx.scope ctx.listDigest ctx.policyHash
  | r :: older => do
      let before ← journalRoot h ctx older
      appendRoot h before older.length r

structure Coherent (h : Hashes) (b : Board) : Prop where
  reachable : Reachable b.state.ctx.scope b.state.ctx.profile b.state.ctx.seats.toNat (project b)
  last : b.state.last = (project b).entries.head?.map position
  keys : b.state.nullifiers = indexes (project b).entries
  digest : journalRoot h b.state.ctx b.journal.reverse = some b.state.root

theorem new_coherent {h ctx s} (made : newState h ctx = some s) :
    Coherent h ⟨s, [], false⟩ := by
  cases he : h.empty ctx.profile ctx.scope ctx.listDigest ctx.policyHash with
  | none => simp [newState, he] at made
  | some root =>
    simp [newState, he] at made
    subst s
    exact ⟨Reachable.empty, rfl, rfl, he⟩

/-- Rust accepted() returns the exact number of entries of the projected journal. -/
theorem accepted_exact {h b} (ok : Coherent h b) :
    accepted b.state = (project b).entries.length := by
  have bound := (reachable_corpus_invariant ok.reachable).bounded
  have width := b.state.ctx.seats.toNat_lt
  simp [accepted, ok.keys, indexes_length]
  omega

private theorem last_order (e : Entry) (entries : List Entry) :
    ((entries.head?.map position).any (fun p => decide (EntryOrder p (position e))) = false) ↔
    entries.head?.all (fun old => decide (e.follows old)) := by
  cases entries <;> simp [EntryOrder, position, Entry.follows, before] <;> omega

/-- Equivalence of the native admission guards before either fallible hash call.
The exact existing index is used for duplicate rejection, even on a full board. -/
theorem refusal_refines {h b} (ok : Coherent h b) (raw : Raw) :
    refusal b.state raw.view = none ↔
      Parliament.append b.state.ctx.scope b.state.ctx.profile b.state.ctx.seats.toNat
        (project b) raw.view = some ((project b).push raw.view) := by
  have pos := last_order raw.view (project b).entries
  have absent := lookup_absent raw.view.nullifier (project b).entries
  simp only [refusal, ok.last, ok.keys, accepted_exact ok, Parliament.append]
  cases hk : (indexes (project b).entries).lookup raw.view.nullifier <;> grind

/-- State after all checks, expressed with the independent abstract count update. -/
def nextState (b : Board) (raw : Raw) (root : Nat) : State :=
  let c := project b
  let tally := c.push raw.view
  { b.state with
    root := root
    last := some (position raw.view)
    nullifiers := (raw.view.nullifier, c.entries.length) :: b.state.nullifiers
    aye := tally.aye
    nay := tally.nay
    abstain := tally.abstain }

private theorem counts_safe {h b} (ok : Coherent h b) :
    b.state.aye + 1 < 2^32 ∧ b.state.nay + 1 < 2^32 ∧ b.state.abstain + 1 < 2^32 := by
  have inv := reachable_corpus_invariant ok.reachable
  have sum := inv.conserved
  have length := inv.bounded
  have width := b.state.ctx.seats.toNat_lt
  change b.state.aye + b.state.nay + b.state.abstain = (project b).entries.length at sum
  omega

theorem commit_total {h b} (ok : Coherent h b) (raw root) :
    commit b.state raw root = .ok (nextState b raw root) := by
  obtain ⟨ha, hn, hx⟩ := counts_safe ok
  cases choice : raw.view.choice <;>
    simp [commit, choice, ha, hn, hx, accepted_exact ok, nextState, Corpus.push, project]

def nextBoard (b : Board) (raw : Raw) (root : Nat) : Board :=
  { b with state := nextState b raw root, journal := b.journal ++ [raw] }

private theorem project_next (b : Board) (r : Raw) (root : Nat) :
    project (nextBoard b r root) = (project b).push r.view := by
  cases choice : r.view.choice <;> simp [project, nextBoard, nextState, Corpus.push, choice]

private theorem push_entries (c : Corpus) (e : Entry) : (c.push e).entries = e :: c.entries := by
  cases choice : e.choice <;> simp [Corpus.push, choice]

/-- Every Rust Result refusal leaves the entire board (including the raw journal, root,
last position, counters and nullifier index) identical to its incoming state. -/
theorem refusal_stutters {h b r err} (refused : (accept h b r).1 = .error err) :
    (accept h b r).2 = b := by
  unfold accept at *
  split <;> simp_all
  split <;> simp_all

/-- On a coherent board, Rust accepts iff the board is open, the Lean corpus accepts,
and the two hash calls return a root. The returned index is the previous journal length. -/
theorem accept_refines {h b} (ok : Coherent h b) (r : Raw) :
    (∃ index, (accept h b r).1 = .ok index) ↔
      b.closed = false ∧
      Parliament.append b.state.ctx.scope b.state.ctx.profile b.state.ctx.seats.toNat (project b) r.view =
        some ((project b).push r.view) ∧
      ∃ root, appendRoot h b.state.root b.journal.length r = some root := by
  rw [← refusal_refines ok]
  cases closed : b.closed <;> cases hr : refusal b.state r.view <;>
    simp [accept, closed, append, hr, accepted_exact ok, project, commit_total ok]
  cases hh : appendRoot h b.state.root b.journal.length r <;> simp [Except.map]

/-- A successful acceptance advances the abstract history, preserves its invariant,
and extends the canonical digest with the full raw entry at the returned index. -/
theorem accept_preserves {h b} (ok : Coherent h b) {r index} (success : (accept h b r).1 = .ok index) :
    index = b.journal.length ∧ Coherent h (accept h b r).2 ∧
    Parliament.append b.state.ctx.scope b.state.ctx.profile b.state.ctx.seats.toNat (project b) r.view =
      some (project (accept h b r).2) := by
  obtain ⟨opened, step, root, computed⟩ := (accept_refines ok r).mp ⟨index, success⟩
  have refusalOk := (refusal_refines ok r).mpr step
  have len : accepted b.state = b.journal.length := by simpa [project] using accepted_exact ok
  have outcome : accept h b r = (.ok b.journal.length, nextBoard b r root) := by
    simp [accept, opened, append, refusalOk, len, computed, commit_total ok, nextBoard, Except.map]
  rw [outcome] at success ⊢
  have projected := project_next b r root
  simp only [Except.ok.injEq] at success
  refine ⟨success.symm, ?_, projected ▸ step⟩
  constructor
  · rw [projected]
    exact Reachable.step ok.reachable step
  · rw [projected, push_entries]
    rfl
  · rw [projected, push_entries]
    simp [nextBoard, nextState, indexes, ok.keys]
  · simpa [nextBoard, nextState, journalRoot, ok.digest] using computed

private theorem index_of_entry (e : Entry) (newer older : List Entry)
    (unique : ((newer ++ e :: older).map Entry.nullifier).Nodup) :
    (indexes (newer ++ e :: older)).lookup e.nullifier = some older.length := by
  induction newer with
  | nil => simp [indexes]
  | cons a rest ih =>
    simp only [List.cons_append, List.map_cons, List.nodup_cons] at unique
    have different : e.nullifier ≠ a.nullifier := by
      intro eq
      have mem : e.nullifier ∈ ((rest ++ e :: older).map Entry.nullifier) := by simp
      exact unique.1 (eq ▸ mem)
    have off : (e.nullifier == a.nullifier) = false := by simpa using different
    simp [indexes, List.lookup_cons, off, ih unique.2]

/-- The map points to the entry's original zero-based journal index, including entries
whose vote is an abstention, after arbitrarily many later accepted ballots. -/
theorem rust_stored_index {h b} (ok : Coherent h b) {before after : List Raw} {r : Raw}
    (journal : b.journal = before ++ r :: after) :
    b.state.nullifiers.lookup r.view.nullifier = some before.length := by
  have unique := (reachable_corpus_invariant ok.reachable).unique
  have shape : (project b).entries = (after.reverse.map Raw.view) ++ r.view :: (before.reverse.map Raw.view) := by
    simp [project, journal, List.append_assoc]
  rw [ok.keys, shape]
  rw [shape] at unique
  simpa using index_of_entry r.view (after.reverse.map Raw.view) (before.reverse.map Raw.view) unique

/-- Rejected or unavailable input cannot change any board in the production dispatch. -/
theorem execute_error_stutters {h verify network height time envelope inputIndex boards err}
    (failed : (execute h verify network height time envelope inputIndex boards).1 = .error err) :
    (execute h verify network height time envelope inputIndex boards).2 = boards := by
  unfold execute at *
  split <;> simp_all
  split <;> simp_all
  split <;> simp_all

theorem rejected_input_stutters {h verify network height time envelope inputIndex boards why}
    (rejected : verify network height time boards envelope height inputIndex = some (.rejected why)) :
    execute h verify network height time envelope inputIndex boards = (.ok (.rejected why), boards) := by
  simp [execute, rejected]

/-- Successful block execution appends to the accepted entry's board, and every other
scope keeps its original state. The selected board satisfies the same corpus invariant. -/
theorem execute_success_refines {h verify network height time envelope inputIndex boards raw}
    (coherent : ∀ scope board, boards scope = some board → Coherent h board)
    (success : (execute h verify network height time envelope inputIndex boards).1 = .ok (.accepted raw)) :
    ∃ b next, boards raw.view.scope = some b ∧
      (execute h verify network height time envelope inputIndex boards).2 raw.view.scope = some next ∧
      Coherent h next ∧ Parliament.append b.state.ctx.scope b.state.ctx.profile b.state.ctx.seats.toNat
        (project b) raw.view = some (project next) ∧
      ∀ k, k ≠ raw.view.scope → (execute h verify network height time envelope inputIndex boards).2 k = boards k := by
  cases verdict : verify network height time boards envelope height inputIndex with
  | none => simp [execute, verdict] at success
  | some decision =>
    cases decision with
    | rejected why => simp [execute, verdict] at success
    | accepted r =>
      cases lookup : boards r.view.scope with
      | none => simp [execute, verdict, lookup] at success
      | some b =>
        cases applied : accept h b r with
        | mk result next =>
          cases result with
          | error err => simp [execute, verdict, lookup, applied] at success
          | ok index =>
            simp [execute, verdict, lookup, applied] at success
            subst raw
            have step := accept_preserves (coherent _ _ lookup)
              (show (accept h b r).1 = .ok index by rw [applied])
            simp only [applied] at step
            exact ⟨b, next, lookup, by simp [execute, verdict, lookup, applied], step.2.1,
              step.2.2, by intro k ne; simp [execute, verdict, lookup, applied, ne]⟩

/-- An arbitrary sequence of attempts may include rejected entries and fallible hashes.
Every resulting board retains the journal invariant, including equality of all three
stored counters to an independent recount. -/
def run (h : Hashes) (b : Board) : List Raw → Board
  | [] => b
  | r :: tail => run h (accept h b r).2 tail

theorem rust_corpus_trace_invariant {h b} (start : Coherent h b) (requests : List Raw) :
    let final := run h b requests
    Coherent h final ∧ CorpusInvariant final.state.ctx.scope final.state.ctx.profile
      final.state.ctx.seats.toNat (project final) := by
  have preserve (board : Board) (inv : Coherent h board) (r : Raw) : Coherent h (accept h board r).2 := by
    cases result : (accept h board r).1 with
    | ok index => exact (accept_preserves inv result).2.1
    | error err => simpa [refusal_stutters result] using inv
  have all : Coherent h (run h b requests) := by
    induction requests generalizing b with
    | nil => exact start
    | cons r tail ih => exact ih (preserve b start r)
  exact ⟨all, reachable_corpus_invariant all.reachable⟩

end ParliamentUpgrade.CorpusRust
