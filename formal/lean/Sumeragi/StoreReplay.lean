import Sumeragi.DriverReplay

/-! Observable projection of a prepared global block through the Kura adapter.
The producer independently identifies the prepared frame and reopens the index and
data files after each call. Only the digest of the complete canonical wire crosses
this boundary. Marker and journal sync outcomes are covered by KuraDurability. -/
namespace Sumeragi.StoreReplay

abbrev Bytes := List UInt8

structure Identity where
  block : Bytes
  result : Bytes
  qc : Bytes
  wire : Bytes
  deriving DecidableEq, Repr

inductive Stage where | start | refused | stored | retry | published
  deriving DecidableEq, Repr

inductive Outcome where | observe | busy | ok
  deriving DecidableEq, Repr

structure Snapshot where
  state : Nat
  kura : Nat
  disk : Nat
  frame : Option Identity
  deriving DecidableEq, Repr

inductive Row where
  | request (height : Nat) (prepared : Identity)
  | observed (stage : Stage) (outcome : Outcome) (snapshot : Snapshot)
  deriving DecidableEq, Repr

private def digest (s : String) : Except String Bytes := do
  unless s.utf8ByteSize == 64 do throw "expected a 32-byte digest"
  DriverReplay.hex s

private def identityOf (b r q w : String) : Except String Identity := do
  return ⟨← digest b, ← digest r, ← digest q, ← digest w⟩

private def stageOf : String → Except String Stage
  | "start" => .ok .start
  | "refused" => .ok .refused
  | "stored" => .ok .stored
  | "retry" => .ok .retry
  | "published" => .ok .published
  | _ => .error "unknown storage stage"

private def outcomeOf : String → Except String Outcome
  | "observe" => .ok .observe
  | "stateViewBusy" => .ok .busy
  | "ok" => .ok .ok
  | _ => .error "unknown native call outcome"

private def row (line : String) : Except String Row := do
  let n := DriverReplay.number
  match line.splitOn " " with
  | ["request", h, b, r, q, w] => return .request (← n h) (← identityOf b r q w)
  | [stage, outcome, s, k, d, b, r, q, w] =>
    let frame ← if [b,r,q,w] == ["-","-","-","-"] then pure none
                else some <$> identityOf b r q w
    return .observed (← stageOf stage) (← outcomeOf outcome) ⟨← n s, ← n k, ← n d, frame⟩
  | _ => throw "malformed Kura observation"

def parse (capture : String) : Except String (List Row) := do
  unless capture.utf8ByteSize ≤ 4096 do throw "Kura capture exceeds 4 KiB"
  let lines := capture.splitOn "\n"
  unless lines.length == 7 && lines.getLast? == some "" do throw "expected six terminated records"
  lines.dropLast.mapM row

/-- Each call starts from the preceding observation. A busy historical schedule
read retains the predecessor. The first successful append adds exactly one
durable frame. Reissuing append at that height compares its identity. State
publication consumes the already stored frame. -/
def step (height : Nat) (prepared : Identity) (s : Snapshot) :
    Stage → Outcome → Option Snapshot
  | .refused, .busy => do
    guard (s.kura + 1 == height && s.frame.isNone)
    return s
  | .stored, .ok => do
    guard (s.kura + 1 == height && s.disk == s.kura && s.frame.isNone)
    return { s with kura := height, disk := height, frame := some prepared }
  | .retry, .ok => do
    guard (s.kura == height && s.disk == height && s.frame == some prepared)
    return s
  | .published, .ok => do
    guard (s.state + 1 == height && s.kura == height && s.disk == height && s.frame == some prepared)
    return { s with state := height }
  | _, _ => none

def check (rows : List Row) : Bool := Id.run do
  let .request height prepared :: .observed .start .observe initial :: calls := rows | return false
  unless initial.state + 1 == height && initial.kura == initial.state &&
      initial.disk == initial.state && initial.frame.isNone do return false
  let expected : List Stage := [.refused, .stored, .retry, .published]
  unless calls.length == expected.length do return false
  let mut previous := initial
  for (call, wanted) in calls.zip expected do
    let .observed stage outcome seen := call | return false
    unless stage == wanted && step height prepared previous stage outcome == some seen do return false
    previous := seen
  return true

end Sumeragi.StoreReplay
