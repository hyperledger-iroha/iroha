import Iroha.Isi.Registry.TriggerExecutionRepeat

/-! Lazy event scans freeze the generation watermark when an event buffer is captured. Each
event's posting lists are read when it becomes current. A continuation retains only the rest
of that event's candidates and the yet-unscanned events. -/
namespace Iroha.Isi.Registry.TriggerExecution
open TriggerRegistration (Row)

structure Match where
  event : Event
  id : Nat
  generation : UInt64
  row : Row
  depth : Nat

structure Scan where
  events : List Event
  current : Option (Event × List Nat)
  watermark : UInt64
  depth : Nat

def capture (s : State) (depth : Nat) : State × List Scan :=
  ({s with pending := []}, if s.pending.isEmpty then [] else [⟨s.pending,none,s.reg.generation,depth⟩])

def postingIds (s : State) (e : Event) := e.keys.eraseDups.flatMap s.postings

def candidates (s : State) (e : Event) :=
  let regular := ((postingIds s e).eraseDups).mergeSort (· ≤ ·)
  let c10ids := s.reg.candidates.toList.filterMap (fun (id,k) => if k == .data then some id else none)
  (regular ++ c10ids).mergeSort (· ≤ ·)

def matching (s : State) (e : Event) (id : Nat) (watermark : UInt64) : Option Row := do
  if generation s id > watermark || (s.reg.eligibility id).getD 0 > watermark then none else
    (row s .data id).filter (fun r => dataMatches s r e)

/-- Match and use-time recheck run without intervening callbacks. The only intervening writes
are gas counters, so generation, existence, enabled flag, filter and repeats are identical.
An unready consent record skips before depth and recheck charges. -/
def findCandidate (l : Ledger) (z : Authz) (e : Event) (watermark : UInt64) (depth : Nat) :
    List Nat → State → Except Err (State × Option (Match × List Nat))
  | [],s => .ok (s,none)
  | id :: rest, s => do
    let s ← charge s 1
    let some r := matching s e id watermark | findCandidate l z e watermark depth rest s
    if !(ready s id) then findCandidate l z e watermark depth rest s else
    if depth > s.maxDepth.toNat then .error .policy else
    let saved := generation s id
    let s ← charge s 1
    if !(authorized ⟨l,z,s⟩ r) then findCandidate l z e watermark depth rest s else
    if (s.reg.c10 id).isSome && s.c10Proved id then .error .closed else
    if s.firings ≥ 256 then .error .policy else
    let s ← charge s 1
    return ({s with firings := s.firings + 1}, some (⟨e,id,saved,r,depth⟩,rest))

def findEvents (l : Ledger) (z : Authz) (watermark : UInt64) (depth : Nat) :
    List Event → State → Except Err (State × Option (Match × Scan))
  | [],s => .ok (s,none)
  | e :: rest,s => do
    let scanGas := min (2^64-1) ((postingIds s e).length + s.reg.candidates.size)
    let s ← charge s scanGas
    let (s,found) ← findCandidate l z e watermark depth (candidates s e) s
    match found with
    | none => findEvents l z watermark depth rest s
    | some (hit,ids) => return (s,some (hit,⟨rest,some (e,ids),watermark,depth⟩))

def findScan (l : Ledger) (z : Authz) (scan : Scan) (s : State) :
    Except Err (State × Option (Match × Scan)) := do
  if let some (e,ids) := scan.current then
    let (s,found) ← findCandidate l z e scan.watermark scan.depth ids s
    match found with
    | some (hit,rest) => return (s,some (hit,{scan with current := some (e,rest)}))
    | none => findEvents l z scan.watermark scan.depth scan.events s
  else findEvents l z scan.watermark scan.depth scan.events s

def next (l : Ledger) (z : Authz) :
    List Scan → State → Except Err (State × Option (Match × List Scan))
  | [],s => .ok (s,none)
  | head :: stack,s => do
    let (s,found) ← findScan l z head s
    let some (hit,again) := found | next l z stack s
    let hasMore := !again.events.isEmpty || again.current.any (fun (_,ids) => !ids.isEmpty)
    return (s,some (hit,if hasMore then again :: stack else stack))

/-- A refreshed or re-enabled registration cannot match a batch from an earlier generation. -/
theorem matching_watermark {s e id watermark r} (h : matching s e id watermark = some r) :
    generation s id ≤ watermark ∧ (s.reg.eligibility id).getD 0 ≤ watermark := by
  by_cases hg : generation s id > watermark
  · simp [matching,hg] at h
  by_cases he : (s.reg.eligibility id).getD 0 > watermark
  · simp [matching,he] at h
  exact ⟨UInt64.not_lt.mp hg,UInt64.not_lt.mp he⟩

end Iroha.Isi.Registry.TriggerExecution
