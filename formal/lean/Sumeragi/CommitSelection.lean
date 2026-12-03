import Sumeragi.SigningRefinement
import Sumeragi.Safety

/-! The current-view high PrepareQC selection and Commit cast in Core::try_commit.
The input is the observed view and value of the optional high PrepareQC. Its
authentication, local signer eligibility, stage, persistence and signing success
are separate obligations. A cast names the call into cast_vote. -/
namespace Sumeragi.CommitSelection

open SigningRefinement (View Views voteFenced timeoutView)

/-- The three QC fields the selection and its Commit vote consume. -/
structure Candidate where
  view : View
  value : Value
  deriving DecidableEq

private inductive Predicate where
  | sameView
  | ms5
  | either (left right : Predicate)

private def Predicate.eval (q : Candidate) (v : View) (mutation : Bool) : Predicate → Bool
  | .sameView => q.view == v
  | .ms5 => mutation
  | .either left right => left.eval q v mutation || right.eval q v mutation

private def Predicate.rust : Predicate → String
  | .sameView => "q.view == view"
  | .ms5 => "cfg!(sumeragi_mutation = \"MS5\")"
  | .either left right => left.rust ++ " || " ++ right.rust

private def accepts : Predicate := .either .sameView .ms5

private inductive Digest where | block | execution

private def Digest.read : Digest → Value → Nat
  | .block, x => x.blockHash
  | .execution, x => x.result

private def Digest.qcField : Digest → String
  | .block => "q.block_hash"
  | .execution => "q.result"

private def Digest.binding : Digest → String
  | .block => "bh"
  | .execution => "result"

/-- The two components are ordered in both the Rust tuple and the signed value. -/
private structure Pair where
  first : Digest
  second : Digest

private def Pair.read (pair : Pair) (x : Value) : Value :=
  ⟨pair.first.read x, pair.second.read x⟩

private def Pair.rust (pair : Pair) (name : Digest → String) : String :=
  "(" ++ name pair.first ++ ", " ++ name pair.second ++ ")"

private def fromQC : Pair := ⟨.block, .execution⟩
private def toSigner : Pair := ⟨.block, .execution⟩

private inductive Phase where | prepare | commit

private def Phase.rust : Phase → String
  | .prepare => "VoteKind::Prepare"
  | .commit => "VoteKind::Commit"

private def Phase.event : Phase → Nat → Value → Event
  | .prepare => .prepare
  | .commit => .commit

private def castPhase : Phase := .commit

/-- Rust let-else from the production voting site, including the MS5 mutation branch. -/
def selectRust : String :=
  "let Some((bh, result)) = self.high_pqc.as_ref().filter(|q| " ++ accepts.rust ++
    ").map(|q| " ++ fromQC.rust Digest.qcField ++ ") else { return; };"

/-- Rust cast statement after eligibility and persistence. -/
def castRust : String :=
  "self.cast_vote(me, " ++ castPhase.rust ++ ", " ++ toSigner.rust Digest.binding ++ ");"

/-- Evaluate the filter and read both fields of the retained candidate.
The normal-build cfg gives `mutation = false`. -/
def select (high : Option Candidate) (v : View) (mutation : Bool) : Option Value :=
  (high.filter (fun q => accepts.eval q v mutation)).map (fun q => fromQC.read q.value)

/-- The phase, view and value offered to the signer if the later gates pass. -/
def castEvent (high : Option Candidate) (v : View) (mutation : Bool) : Option Event :=
  (select high v mutation).map (fun x => castPhase.event v.val (toSigner.read x))

/-- Precisely the candidate at the current view supplies the entire value. -/
theorem select_iff (high : Option Candidate) (v : View) (x : Value) :
    select high v false = some x ↔ high = some ⟨v, x⟩ := by
  cases high with
  | none => simp [select]
  | some q =>
    rcases q with ⟨w, y⟩
    by_cases same : w = v
    · subst w
      simp [select, Option.filter, accepts, Predicate.eval, fromQC, Pair.read, Digest.read]
    · simp [select, Option.filter, accepts, Predicate.eval, same, fromQC, Pair.read, Digest.read]

/-- The data supplied to cast_vote names Commit and preserves both digests. -/
theorem cast_iff (high : Option Candidate) (v : View) (x : Value) :
    castEvent high v false = some (.commit v.val x) ↔ high = some ⟨v, x⟩ := by
  rw [← select_iff]
  cases h : select high v false <;>
    simp [castEvent, h, castPhase, Phase.event, toSigner, Pair.read, Digest.read]

/-- The view and complete value kept as the modeled signer lock. -/
def lockOf (high : Option Candidate) : Option (Nat × Value) :=
  high.map (fun q => (q.view.val, q.value))

private theorem lock_iff (high : Option Candidate) (v : View) (x : Value) :
    lockOf high = some (v.val, x) ↔ high = some ⟨v, x⟩ := by
  cases high with
  | none => simp [lockOf]
  | some q =>
    rcases q with ⟨w, y⟩
    simp [lockOf, Fin.ext_iff]

/-- Under explicit restoration of the timeout floor and the high PrepareQC lock,
the passing fence and the proposed cast discharge exactly the Commit signing rule. -/
theorem restoredCommitAllowed (r : Views) (s : Signer.Record) (high : Option Candidate)
    (v : View) (x : Value) (restored : s.voteFloor = Signer.rank (r.timeout.map Fin.val))
    (locked : s.lock = lockOf high) :
    Signer.Allowed s (.commit v.val x) ↔
      voteFenced (timeoutView r) v.val = false ∧ castEvent high v false = some (.commit v.val x) := by
  rw [(SigningRefinement.restoredVoteGuards r s v x restored).2, locked, lock_iff, cast_iff]

/-- Authentication of the installed high PrepareQC is an explicit premise. -/
theorem castHasPrepareQC {c : Committee} (h : History c) (high : Option Candidate)
    (verified : ∀ q, high = some q → PrepareQC h q.view.val q.value)
    {v : View} {x : Value} (cast : castEvent high v false = some (.commit v.val x)) :
    PrepareQC h v.val x :=
  verified ⟨v, x⟩ ((cast_iff high v x).mp cast)

/-- Distinct commitments make a swapped projection observable. MS5 admits a stale
view that the normal path rejects, including at the representable view boundary. -/
example : let last : View := ⟨2^64 - 1, by decide⟩
    let x : Value := ⟨11, 29⟩
    let high : Option Candidate := some ⟨0, x⟩
    castEvent high 0 false = some (.commit 0 x) ∧
    castEvent high last false = none ∧
    castEvent high last true = some (.commit last.val x) ∧
    castEvent (some ⟨last, x⟩) last false = some (.commit last.val x) ∧
    castEvent none last true = none := by decide

end Sumeragi.CommitSelection
