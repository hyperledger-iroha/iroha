import ParliamentUpgrade.ParliamentBallot

/-! Accepted ballot history at one scoped board. Hashing the checked entry and verifying
its ballot proof are external operations. Entries are stored newest first in the model;
the incremental choice counters and nullifier set project the Rust accumulator. -/

-- Rust: crates/iroha_parliament_ballot/src/corpus.rs::pub fn append(
-- Rust: crates/iroha_parliament_ballot/src/corpus.rs::pub fn accepted(
-- Rust: crates/iroha_parliament_ballot/src/corpus.rs::pub fn new(context: &ScopedBallotContextV1)
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/ballot.rs::impl AnonymousBallotCorpusEntryV1 {
-- Rust: crates/iroha_parliament_ballot/src/corpus.rs::pub fn build_closure_record_v1(
-- Rust: crates/iroha_parliament_ballot/src/ballot.rs::pub const fn is_open_at(
-- Rust: crates/iroha_data_model/src/governance/anonymous_ballot/closure.rs::fn validate_under_tier(
-- Rust: crates/iroha_parliament_ballot/src/board.rs::fn accept(&mut self, entry:

namespace ParliamentUpgrade.Parliament

inductive Choice | aye | nay | abstain
  deriving DecidableEq, Repr

structure Entry where
  scope : Nat
  profile : Nat
  height : Nat
  inputIndex : Nat
  nullifier : Nat
  choice : Choice
  deriving Repr

def Entry.follows (new old : Entry) : Prop :=
  old.height < new.height ∨ (old.height = new.height ∧ old.inputIndex < new.inputIndex)

instance (new old : Entry) : Decidable (new.follows old) := by
  unfold Entry.follows
  infer_instance

private theorem Entry.follows_trans {a b c : Entry} (ab : a.follows b) (bc : b.follows c) :
    a.follows c := by
  unfold Entry.follows at *
  omega

structure Corpus where
  entries : List Entry
  aye : Nat
  nay : Nat
  abstain : Nat
  deriving Repr

def Corpus.empty : Corpus := ⟨[], 0, 0, 0⟩

def Corpus.tally (seats : Nat) (c : Corpus) : Tally := ⟨seats, c.aye, c.nay, c.abstain⟩

def Corpus.push (c : Corpus) (e : Entry) : Corpus :=
  match e.choice with
  | .aye => { c with entries := e :: c.entries, aye := c.aye + 1 }
  | .nay => { c with entries := e :: c.entries, nay := c.nay + 1 }
  | .abstain => { c with entries := e :: c.entries, abstain := c.abstain + 1 }

/-- The nullifier lookup projects the Rust map over accepted entries. -/
def append (scope profile seats : Nat) (c : Corpus) (e : Entry) : Option Corpus :=
  if 0 < e.height ∧ e.scope = scope ∧ e.profile = profile ∧
      (c.entries.head?.all (fun prev => decide (e.follows prev))) ∧
      e.nullifier ∉ c.entries.map Entry.nullifier ∧ c.entries.length < seats
  then some (c.push e) else none

/-- Accepted prefixes, including partial progress before a rejected or delayed entry. -/
inductive Reachable (scope profile seats : Nat) : Corpus → Prop where
  | empty : Reachable scope profile seats Corpus.empty
  | step {c next e} : Reachable scope profile seats c →
      append scope profile seats c e = some next → Reachable scope profile seats next

/-- Independent recount from the history, including separate choice counts. -/
def countChoice (choice : Choice) (entries : List Entry) : Nat :=
  (entries.map Entry.choice).count choice

structure CorpusInvariant (scope profile seats : Nat) (c : Corpus) : Prop where
  inScope : ∀ e ∈ c.entries, e.scope = scope ∧ e.profile = profile ∧ 0 < e.height
  ordered : c.entries.Pairwise Entry.follows
  unique : (c.entries.map Entry.nullifier).Nodup
  bounded : c.entries.length ≤ seats
  aye : c.aye = countChoice .aye c.entries
  nay : c.nay = countChoice .nay c.entries
  abstain : c.abstain = countChoice .abstain c.entries
  conserved : (c.tally seats).turnout = c.entries.length

private theorem newer_than_every {e : Entry} {entries : List Entry}
    (sorted : entries.Pairwise Entry.follows)
    (latest : entries.head?.all (fun prev => decide (e.follows prev)) = true) :
    ∀ old ∈ entries, e.follows old := by
  cases entries with
  | nil => simp
  | cons last rest =>
    simp at latest
    have all := (List.pairwise_cons.mp sorted).1
    intro old member
    rcases List.mem_cons.mp member with rfl | mem
    · exact latest
    · exact Entry.follows_trans latest (all _ mem)

theorem reachable_corpus_invariant {scope profile seats c}
    (run : Reachable scope profile seats c) : CorpusInvariant scope profile seats c := by
  induction run with
  | empty =>
    constructor <;> simp [Corpus.empty, countChoice, Corpus.tally, Tally.turnout]
  | @step c next e _ accepted ih =>
    unfold append at accepted
    split at accepted
    next guards =>
      have result := Option.some.inj accepted
      subst next
      obtain ⟨positive, hs, hp, latest, fresh, space⟩ := guards
      have all := newer_than_every ih.ordered latest
      have inScope : ∀ x ∈ e :: c.entries, x.scope = scope ∧ x.profile = profile ∧ 0 < x.height := by
        intro x mem
        rcases List.mem_cons.mp mem with rfl | hx
        · exact ⟨hs, hp, positive⟩
        · exact ih.inScope x hx
      have order := List.pairwise_cons.mpr ⟨all, ih.ordered⟩
      have unique := List.nodup_cons.mpr ⟨fresh, ih.unique⟩
      have ha := ih.aye
      have hn := ih.nay
      have hx := ih.abstain
      have hc := ih.conserved
      simp only [countChoice, Corpus.tally, Tally.turnout] at ha hn hx hc
      cases choice : e.choice <;> constructor <;>
        simp [Corpus.push, choice, countChoice, Corpus.tally, Tally.turnout,
          inScope, order, unique, ha, hn, hx] at * <;> first | assumption | omega
    next => contradiction

theorem duplicate_refused {scope profile seats c e}
    (known : e.nullifier ∈ c.entries.map Entry.nullifier) : append scope profile seats c e = none := by
  simp [append, known]

/-- Approval on a reachable board refers to the actual number of distinct accepted
nullifiers, including the abstentions. The jury cannot gain turnout from a repeated ballot. -/
theorem approval_requires_distinct_turnout {scope profile seats c body emergency narrow}
    (run : Reachable scope profile seats c)
    (approved : decideBallot body emergency (c.tally seats) = some (.approved, narrow)) :
    (c.entries.map Entry.nullifier).Nodup ∧ 3 ≤ c.entries.length ∧
        2 * seats ≤ 3 * c.entries.length := by
  have inv := reachable_corpus_invariant run
  have rule := ((approval_iff ..).mp approved).1
  have minTurnout := rule.2.2.2.2.1
  have twoThirds := rule.2.2.2.2.2.1
  rw [inv.conserved] at minTurnout twoThirds
  exact ⟨inv.unique, minTurnout, twoThirds⟩

/-- The opening block admits ballots before the clock is established. Subsequent
blocks require an established clock and a strict upper bound on the timestamp. -/
def castingOpen (opening : Nat) (closing closedAt : Option Nat) (height time : Nat) : Bool :=
  decide (opening ≤ height) && closedAt.all (fun h => decide (height < h)) &&
    (decide (height = opening) || closing.any (fun t => decide (time < t)))

/-- Rust's closure record checks an immediate successor clock block, monotone time,
the checked u64 deadline, a strictly later closure height and the elapsed window. -/
def closureDue (openingHeight openingTime clockHeight clockTime duration closeHeight closeTime : Nat) :
    Bool :=
  decide (clockHeight = openingHeight + 1 ∧ clockHeight < 2^64 ∧ openingTime ≤ clockTime ∧
    clockTime + duration < 2^64 ∧ clockHeight < closeHeight ∧ clockTime + duration ≤ closeTime)

/-- The closing block cannot both admit a new ballot and close the same corpus.
Even delaying the positioned close leaves the deadline exclusive for casting. -/
theorem due_excludes_casting {oh ot ch ct duration h t}
    (due : closureDue oh ot ch ct duration h t = true) (recordedClose : Option Nat) :
    castingOpen oh (some (ct + duration)) recordedClose h t = false := by
  have guards := of_decide_eq_true due
  change ch = oh + 1 ∧ _ at guards
  simp [castingOpen]
  omega

end ParliamentUpgrade.Parliament
