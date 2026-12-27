import Sumeragi.AvailabilityNativeFrontier
import Sumeragi.AvailabilityCompactPair

/-! Conformance of the signed two-stripe acquisition rehearsal. The native recorder
opens the signed table and exports actual row and poll results. This checker
compares the openings with an independent encoder, replays each call on distinct
received slots and checks every reported count, cache and outcome. Cryptographic
verification and original-pool allocation are exercised in Rust. The replay uses
the actual offered bytes and the test's explicit funding decisions. -/
namespace Sumeragi.Availability.Trace

structure Observation where
  count : Nat
  stripe : Nat
  rows : Nat
  deriving BEq, DecidableEq, Repr

inductive PushResult where
  | accepted | duplicate | invalid | refused
  deriving BEq, DecidableEq, Repr

inductive PollResult where
  | incomplete | refused | delivered
  deriving BEq, DecidableEq, Repr

inductive Event where
  | push (index : Nat) (funded : Bool) (result : PushResult) (obs : Observation) (bytes : Bytes)
  | poll (funded : Bool) (result : PollResult) (obs : Observation) (bytes : Bytes)
  deriving BEq, DecidableEq, Repr

structure Capture where
  stripes : Nat
  width : Nat
  k : Nat
  payload : Bytes
  expected : List (Nat × Bytes)
  prepared : Observation
  events : List Event
  deriving BEq, DecidableEq, Repr

def natural (s : String) : Except String Nat := do
  let some n := s.toNat? | throw "expected an unsigned decimal integer"
  unless s == toString n do throw "expected canonical decimal"
  return n

def byte (s : String) : Except String UInt8 := do
  let n ← natural s
  unless n < 256 do throw "byte out of range"
  return n.toUInt8

private def funding : String → Except String Bool
  | "0" => .ok false
  | "1" => .ok true
  | _ => .error "expected funding bit"

private def pushResult : String → Except String PushResult
  | "accepted" => .ok .accepted
  | "duplicate" => .ok .duplicate
  | "invalid" => .ok .invalid
  | "refused" => .ok .refused
  | _ => .error "unknown push result"

private def pollResult : String → Except String PollResult
  | "incomplete" => .ok .incomplete
  | "refused" => .ok .refused
  | "delivered" => .ok .delivered
  | _ => .error "unknown poll result"

private def observation (count stripe rows : String) : Except String Observation := do
  return ⟨← natural count, ← natural stripe, ← natural rows⟩

def event (line : String) : Except String Event := do
  match line.splitOn " " with
  | "push" :: i :: funded :: result :: count :: stripe :: rows :: bytes =>
    return .push (← natural i) (← funding funded) (← pushResult result)
      (← observation count stripe rows) (← bytes.mapM byte)
  | "poll" :: funded :: result :: count :: stripe :: rows :: bytes =>
    return .poll (← funding funded) (← pollResult result)
      (← observation count stripe rows) (← bytes.mapM byte)
  | _ => throw "malformed acquisition event"

private def opening (line : String) : Except String (Nat × Bytes) := do
  let "expected" :: i :: bytes := line.splitOn " " | throw "missing expected row"
  return (← natural i, ← bytes.mapM byte)

/-- Decode only the bounded ASCII rehearsal grammar. Observations and the reported
geometry survive parsing so that the kernel checks them against the modeled run. -/
def parse (input : String) : Except String Capture := do
  unless input.length ≤ 4096 do throw "capture exceeds the rehearsal size"
  let lines := input.splitOn "\n"
  unless lines.getLast? == some "" do throw "missing final newline"
  let layout :: payload :: rest := lines.dropLast | throw "missing layout or original payload"
  let ["layout", stripes, width, k] := layout.splitOn " " | throw "malformed layout"
  let "payload" :: body := payload.splitOn " " | throw "missing payload"
  let prepared :: events := rest.drop 6 | throw "missing prepared job"
  let ["prepared", count, stripe, rows] := prepared.splitOn " " | throw "malformed prepared job"
  return ⟨← natural stripes, ← natural width, ← natural k, ← body.mapM byte,
    ← (rest.take 6).mapM opening, ← observation count stripe rows, ← events.mapM event⟩

/-- The rehearsal uses one fixed, independently prepared source. Routing fields
are erased from the native capture. Its flat indices retain their wire meaning. -/
private def chunk (flat : Nat) (bytes : Bytes) : Chunk :=
  ⟨0, 0, 0, flat / 3, flat % 3, bytes⟩

private def slotsAndCursor (received : List Chunk) := Frontier.replay 3 2 2 received

private def observationOf (state : NativeFrontier.State) : Observation :=
  ⟨state.rows.countP Option.isSome, state.cursor.stripe, state.cursor.rows⟩

/-- Validate the complete rehearsal stimulus independently of native outcomes.
This makes removal of a refusal, corruption, retry, or withholding interval observable. -/
private inductive RowKind where
  | original | short | corrupt | unexpected
  deriving BEq

private inductive Input where
  | push (index : Nat) (funded : Bool) (kind : RowKind)
  | poll (funded : Bool)
  deriving BEq

private def input (word : List Bytes) : Event → Input
  | .poll funded .. => .poll funded
  | .push i funded _ _ bytes =>
    let original := word[i]?.getD []
    let kind := if bytes == original then .original
      else if bytes.length + 1 == original.length && bytes == original.dropLast then .short
      else match original with
        | head :: tail => if bytes == (head ^^^ 1) :: tail then .corrupt else .unexpected
        | [] => .unexpected
    .push i funded kind

private def rehearsal : List Input :=
  [.poll true, .push 5 true .original, .push 5 true .original, .push 0 true .corrupt,
   .push 0 true .short, .push 3 true .original, .push 4 true .original,
   .push 2 true .original, .poll true, .push 1 false .original,
   .push 1 true .original, .poll false, .poll true]

/-- The declarative per-stripe rank is independently counted from actual slots. -/
def enough (received : List Chunk) : Bool :=
  (List.range 2).all fun s => decide (2 ≤ Frontier.countRows 3 (slotsAndCursor received).1 s)

/-- The executable rank check is equivalent to the general per-stripe readiness rule. -/
theorem enough_iff_ready (received : List Chunk) :
    enough received = true ↔ Ready 2 3 2 (Frontier.replay 3 2 2 received).1 := by
  simp only [enough, List.all_eq_true, List.mem_range, decide_eq_true_eq,
    slotsAndCursor, Frontier.ready_iff_count]

structure Completion where
  history : List Chunk
  payload : Bytes

private def replayFrom (word : List Bytes) (received : List Chunk) (state : NativeFrontier.State) :
    List Event → Option Completion
  | [] => none
  | .push i funded reported obs bytes :: later => do
    let original ← word[i]?
    let c := chunk i bytes
    let occupied := ((slotsAndCursor received).1 c.stripe c.index).isSome
    let actual : PushResult := if bytes != original then .invalid else if !funded then .refused
      else if occupied then .duplicate else .accepted
    let next := if actual == .accepted then c :: received else received
    let updated := NativeFrontier.push 2 1 i bytes (bytes == original && funded) false state
    guard (reported == actual && obs == observationOf updated)
    replayFrom word next updated later
  | .poll funded reported obs bytes :: later => do
    guard (obs == observationOf state)
    let ready := !NativeRules.incomplete state.cursor.stripe 2
    guard (ready == enough received)
    let actual : PollResult := if !ready then .incomplete else if funded then .delivered else .refused
    guard (reported == actual)
    if actual == .delivered then
      guard later.isEmpty
      return ⟨received, bytes⟩
    else
      guard bytes.isEmpty
      replayFrom word received state later

/-- Run every wire-index push on the native flat buffer. At each poll, compare
the extracted guard with the independent per-stripe count of admitted rows. -/
def replay (word : List Bytes) (received : List Chunk) (events : List Event) : Option Completion :=
  replayFrom word received (NativeFrontier.replay 2 2 1 received) events

/-- Derive the data rows, terminal zero padding and parity from the original bytes.
Only an exact final completion can produce a result. -/
def finish (t : Capture) : Option Completion := do
  guard (t.stripes == 2 && t.width == 3 && t.k == 2)
  guard (t.payload == (List.range 19).map (fun i => UInt8.ofNat (7*i+3)))
  let word := CompactPair.expectedRows t.payload
  guard (word.length == 6 && t.expected == word.zipIdx.map (fun (row, i) => (i, row)))
  guard (t.prepared == observationOf (NativeFrontier.initial 2 2 1))
  guard (t.events.map (input word) == rehearsal)
  replay word [] t.events

/-- Rebuild the rehearsal's padded data from occupied slots. Stripe zero is
missing its first systematic row and must repair it from its second and parity
rows. The terminal stripe has both systematic rows, including the padding. -/
def recoveredPadded (received : List Chunk) : Option Bytes := do
  let slots := (slotsAndCursor received).1
  guard (slots 0 0).isNone
  let second ← slots 0 1
  let parity ← slots 0 2
  let first ← CompactPair.recoverFirst second parity
  let tailFirst ← slots 1 0
  let tailSecond ← slots 1 1
  return first ++ second ++ tailFirst ++ tailSecond

/-- Check the native return, per-stripe rank, and the payload independently
recovered from the admitted rows, down to the terminal zero byte. -/
def check (t : Capture) : Bool :=
  match finish t with
  | none => false
  | some d => decide (d.payload = t.payload ∧ enough d.history = true ∧
      recoveredPadded d.history = some (d.payload ++ [0]))

/-- The native return and the repair from held rows agree on every byte of the
original payload. The executable rank check implies the general DA readiness
predicate for the same row history. -/
theorem checkedRepair {t} (accepted : check t = true) :
    ∃ d, finish t = some d ∧ d.payload = t.payload ∧
      Ready 2 3 2 (Frontier.replay 3 2 2 d.history).1 ∧
      recoveredPadded d.history = some (d.payload ++ [0]) := by
  cases seen : finish t with
  | none => simp [check, seen] at accepted
  | some d =>
    simp only [check, seen, decide_eq_true_eq] at accepted
    obtain ⟨payload, ranks, repair⟩ := accepted
    exact ⟨d, rfl, payload, (enough_iff_ready d.history).mp ranks, repair⟩

end Sumeragi.Availability.Trace
