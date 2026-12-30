import Sumeragi.AvailabilityTrace
import Sumeragi.AvailabilityPairLiveness

/-! Check all nine ways to withhold one coordinate in each of two signed RS16 stripes.
Each reconstruction consumes only the four rows admitted by that native acquisition. -/
namespace Sumeragi.Availability.PairTrace

structure Run where
  missing : Nat × Nat
  events : List Trace.Event
  deriving Repr

structure Capture where
  payload : Bytes
  runs : List Run
  deriving Repr

private def parseRuns : List String → Except String (List Run)
  | [] => return []
  | label :: e₀ :: e₁ :: e₂ :: e₃ :: e₄ :: e₅ :: rest => do
    let ["case", a, b] := label.splitOn " " | throw "missing erasure coordinates"
    let events ← [e₀, e₁, e₂, e₃, e₄, e₅].mapM Trace.event
    return ⟨(← Trace.natural a, ← Trace.natural b), events⟩ :: (← parseRuns rest)
  | _ => throw "truncated erasure case"

/-- Parse the rehearsal's two-stripe layout and six native observations per case. -/
def parse (input : String) : Except String Capture := do
  unless input.length ≤ 8192 do throw "oversized erasure capture"
  let lines := input.splitOn "\n"
  unless lines.getLast? == some "" do throw "missing final newline"
  let "layout 2 3 2" :: payload :: rest := lines.dropLast | throw "wrong erasure layout"
  let "payload" :: bytes := payload.splitOn " " | throw "missing original body"
  return ⟨← bytes.mapM Trace.byte, ← parseRuns rest⟩

/-- The omitted coordinate of each stripe varies independently. -/
def patterns : List (Nat × Nat) :=
  (List.range 3).flatMap fun i => (List.range 3).map fun j => (i, j)

private def survivors (missing : Nat) := (List.range 3).filter (· != missing)

/-- Full rows are eight bytes and terminal rows are two bytes. -/
private def shape : Shape := ⟨2, 3, 2, 8, 2⟩

/-- Run the temporal model's decoder on the observed slots. Return all six
regenerated rows in wire order and the systematic bytes including padding. -/
def repair (history : List Chunk) : Option (List Bytes × Bytes) := do
  let rows ← PairRecovery.decode shape (Frontier.replay 3 2 2 history).1
  let table := (List.range shape.stripes).flatMap fun s => (List.range shape.width).map (rows s)
  return (table, dataBytes shape rows)

/-- The terminal stripe arrives first. Poll after the third row and again after the fourth. -/
def finish (word : List Bytes) (r : Run) : Option Trace.Completion := do
  let [a, b] := survivors r.missing.1 | none
  let [c, d] := survivors r.missing.2 | none
  let [.push i true .accepted .., .push j true .accepted .., .push k true .accepted ..,
       .poll true .incomplete .., .push l true .accepted .., .poll true .delivered ..] :=
    r.events | none
  guard ([i,j,k,l] == [3+c,3+d,a,b])
  Trace.replay word [] r.events

private def validRun (source : Bytes) (r : Run) : Bool :=
  match finish (CompactPair.expectedRows source) r with
  | none => false
  | some d => decide (d.payload = source ∧ Trace.enough d.history.tail = false ∧
      Trace.enough d.history = true ∧ repair d.history = some (CompactPair.expectedRows source, d.payload ++ [0]))

/-- Check the fixed original bytes, exact coverage, and the native outcomes of every poll and push. -/
def check (t : Capture) : Bool :=
  t.payload == (List.range 19).map (fun i => UInt8.ofNat (7*i+3)) &&
  t.runs.map (·.missing) == patterns && t.runs.all (validRun t.payload)

/-- Each receiver delivers the original bytes on its fourth distinct row. The first three
leave one stripe short. All six regenerated rows and the padding come from admitted bytes. -/
def Repaired (source : Bytes) (r : Run) : Prop :=
  ∃ d, finish (CompactPair.expectedRows source) r = some d ∧ d.payload = source ∧
    ¬ Ready 2 3 2 (Frontier.replay 3 2 2 d.history.tail).1 ∧
    Ready 2 3 2 (Frontier.replay 3 2 2 d.history).1 ∧
    repair d.history = some (CompactPair.expectedRows source, d.payload ++ [0])

private theorem validRun_repaired {source r} (h : validRun source r = true) : Repaired source r := by
  cases final : finish (CompactPair.expectedRows source) r with
  | none => simp [validRun, final] at h
  | some d =>
    simp only [validRun, final, decide_eq_true_eq] at h
    obtain ⟨body, early, ready, restored⟩ := h
    refine ⟨d, final, body, ?_, (Trace.enough_iff_ready _).mp ready, restored⟩
    intro premature
    have ranks := (Trace.enough_iff_ready _).mpr premature
    simp [early] at ranks

/-- The nine case labels occur exactly in row-major order. For every choice of missing coordinates,
the captured receiver has an independently checked repair. -/
theorem allPairsRepaired {t} (h : check t = true) :
    t.runs.map (·.missing) = patterns ∧
    ∀ a b : Fin 3, ∃ r ∈ t.runs, r.missing = (a.val, b.val) ∧ Repaired t.payload r := by
  simp only [check, Bool.and_eq_true, beq_iff_eq, List.all_eq_true] at h
  obtain ⟨⟨_, tags⟩, each⟩ := h
  refine ⟨tags, ?_⟩
  intro a b
  have included : (a.val,b.val) ∈ patterns := by
    apply List.mem_flatMap.mpr
    exact ⟨a.val, List.mem_range.mpr a.isLt, List.mem_map.mpr ⟨b.val, List.mem_range.mpr b.isLt, rfl⟩⟩
  obtain ⟨r, mem, same⟩ := List.mem_map.mp (tags.symm ▸ included : (a.val,b.val) ∈ t.runs.map (·.missing))
  exact ⟨r, mem, same, validRun_repaired (each r mem)⟩

end Sumeragi.Availability.PairTrace
