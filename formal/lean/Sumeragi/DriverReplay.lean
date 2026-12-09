import Sumeragi.DriverFileWorker
import Sumeragi.DriverOutbox

/-! Replay a fresh Core timeout in the node kernel through a failed directory
sync, a retry, a successful file write, transport output and an intact restart.
The capture comes from one instance and key. Rust checks the original signed
vote, the recipients, and the complete record decoded from the observed bytes. -/
namespace Sumeragi.DriverReplay

open DriverPipeline
abbrev Bytes := List UInt8

inductive Buffer where | bytes | visible | loaded
  deriving BEq, DecidableEq, Repr

structure RecordedViews where
  proposal : Option Nat
  prepare : Option Nat
  timeout : Option Nat
  lock : Option Nat
  highTc : Option Nat
  deriving BEq, DecidableEq, Repr

inductive Row where
  | start (prior now : Nat)
  | reserve (height view : Nat)
  | broadcast (height view : Nat) (packet : Bytes)
  | hold (count : Nat)
  | buffer (kind : Buffer) (value : Bytes)
  | begin (seq now : Nat)
  | create
  | stage (op : Stage)
  | failed (seq : Nat)
  | waiting (now : Nat)
  | retry (seq now : Nat)
  | durable (seq : Nat)
  | sent (height view : Nat) (packet : Bytes) (peers : List Nat)
  | views (record : RecordedViews)
  | restored (height view : Nat)
  deriving DecidableEq, Repr

def number (s : String) : Except String Nat := do
  let some n := s.toNat? | throw "invalid unsigned integer"
  unless n < 2^64 && toString n == s do throw "noncanonical u64"
  return n

private def optional (s : String) : Except String (Option Nat) :=
  if s == "-" then .ok none else some <$> number s

private def nibble (c : Char) : Option Nat :=
  if '0' ≤ c && c ≤ '9' then some (c.toNat - '0'.toNat)
  else if 'a' ≤ c && c ≤ 'f' then some (c.toNat - 'a'.toNat + 10) else none

def hex (s : String) : Except String Bytes := do
  -- Bound individual record, vote and certificate fields before allocating them.
  if s.utf8ByteSize > 16384 then throw "byte string exceeds driver replay limit"
  let rec read (acc : Bytes) : List Char → Option Bytes
    | [] => some acc.reverse
    | a :: b :: cs => do
      let hi ← nibble a
      let lo ← nibble b
      read (UInt8.ofNat (16*hi+lo) :: acc) cs
    | [_] => none
  let some bytes := read [] s.toList | throw "malformed record hex"
  if bytes.isEmpty then throw "empty byte string"
  return bytes

private def readRow (s : String) : Except String Row := do
  match s.splitOn " " with
  | ["start", p,t] => return .start (← number p) (← number t)
  | ["reserve", h,v] => return .reserve (← number h) (← number v)
  | ["broadcast", h,v,packet] => return .broadcast (← number h) (← number v) (← hex packet)
  | ["hold", n] => return .hold (← number n)
  | ["bytes", data] => return .buffer .bytes (← hex data)
  | ["visible", data] => return .buffer .visible (← hex data)
  | ["loaded", data] => return .buffer .loaded (← hex data)
  | ["begin", n,t] => return .begin (← number n) (← number t)
  | ["create"] => return .create
  | ["head"] => return .stage .head
  | ["tail"] => return .stage .tail
  | ["syncFile"] => return .stage .syncFile
  | ["rename"] => return .stage .rename
  | ["syncDir"] => return .stage .syncDir
  | ["failed", n] => return .failed (← number n)
  | ["waiting", t] => return .waiting (← number t)
  | ["retry", n,t] => return .retry (← number n) (← number t)
  | ["durable", n] => return .durable (← number n)
  | "sent" :: h :: v :: packet :: peers => return .sent (← number h) (← number v) (← hex packet) (← peers.mapM number)
  | ["views", a,b,c,d,e] => return .views ⟨← optional a, ← optional b, ← optional c, ← optional d, ← optional e⟩
  | ["restored", h,v] => return .restored (← number h) (← number v)
  | _ => throw "unknown driver observation"

def parse (input : String) : Except String (List Row) := do
  if input.utf8ByteSize > 2^20 then throw "driver capture exceeds replay limit"
  let lines := input.splitOn "\n"
  let some (rows, "") := lines.getLast?.map (lines.dropLast, ·) | throw "expected terminal newline"
  if rows.length > 4096 then throw "too many driver observations"
  rows.mapM readRow

structure Params where
  prior : Nat
  now : Nat
  height : Nat
  view : Nat
  count : Nat
  packet : Bytes
  bytes : Bytes
  restored : RecordedViews

/-- Only the external inputs and offered messages are taken from the capture.
All output and ordering observations must equal the projection below. -/
def params : List Row → Option Params
  | .start prior now :: .reserve height view :: rest => do
    let isBroadcast : Row → Bool := fun | .broadcast .. => true | _ => false
    let .broadcast _ _ packet :: _ := rest | none
    let count := (rest.takeWhile isBroadcast).length
    let .hold _ :: .buffer .bytes payload :: _ := rest.dropWhile isBroadcast | none
    let .restored .. :: .views restored :: _ := rest.reverse | none
    return ⟨prior,now,height,view,count,packet,payload,restored⟩
  | _ => none

private def word (n : Nat) : DriverPersistence.Time := Fin.ofNat _ n
private def asViews (v : RecordedViews) : SigningRefinement.Views :=
  ⟨v.proposal.map word, v.prepare.map word, v.timeout.map word, v.lock.map word, v.highTc.map word⟩

/-- The only authenticated instance/key selected by this particular capture.
Rust checks these identities before erasing them in the export. -/
private def owner : DriverPersistence.Key := ⟨0,0⟩

/-- A distinct natural number represents each finite byte string. The file
observations also compare the complete byte arrays directly. -/
def contents : Bytes → Nat
  | [] => 1
  | b :: tail => 256 * contents tail + b.toNat

private theorem positiveContents (xs : Bytes) : 0 < contents xs := by
  induction xs <;> simp [contents] <;> omega

theorem contents_injective {xs ys : Bytes} (same : contents xs = contents ys) : xs = ys := by
  induction xs generalizing ys with
  | nil =>
    cases ys with
    | nil => rfl
    | cons b bs => have h := positiveContents bs; simp [contents] at same; omega
  | cons a as ih =>
    cases ys with
    | nil => have h := positiveContents as; simp [contents] at same; omega
    | cons b bs =>
      simp only [contents] at same
      have aFits := a.toNat_lt
      have bFits := b.toNat_lt
      have ab : a = b := UInt8.toNat_inj.mp (by omega)
      simp [ab, ih (by omega : contents as = contents bs)]

private def message (packet : Bytes) : DriverBarrier.Action :=
  ⟨.Broadcast,0,contents packet,DriverBarrier.timeoutPayloadBytes⟩

private def offerAll (s : State) : List DriverBarrier.Action → State × List DriverBarrier.Action
  | [] => (s, [])
  | a :: xs =>
    let (s', immediate) := routeHeld s a
    let (after, later) := offerAll s' xs
    (after, immediate.toList ++ later)

private def job (e : DriverPersistence.Entry) (visible ack : Option Bytes) (syncDir : Bool) :
    Option DriverFileWorker.Invocation := do
  let .record key token := e.write | none
  return ⟨e.seq,key,token,visible,ack,true,(fun stage => stage != .syncDir || syncDir),true⟩

structure Result where
  expected : List Row
  work : DriverPersistence.Entry
  retryWork : DriverPersistence.Entry
  afterFailure : State
  afterSuccess : State
  earlyEffects : List DriverBarrier.Action
  earlyWrite : Option DriverPersistence.Entry
  heldAfterFailure : List (Nat × DriverBarrier.Action)
  offered : List DriverBarrier.Action
  released : List DriverBarrier.Action
  polledSends : List DriverOutbox.Op
  firstFile : FileState × Bool
  lastFile : FileState × Bool
  resumed : Nat

/-- The initial watermark is observed after the startup queue drains. No receipt
for the selected timeout exists at that cut. `none` in the prior file projection
means no acknowledgement for this occurrence. The initial record can already
exist on disk. -/
def run (p : Params) : Option Result := do
  guard (p.prior + 1 < 2^64 && p.now < 2^64 && p.count > 0 && p.count ≤ 1024)
  let boot := initial ⟨10,1000⟩ 1024 (32*2^20)
  let quiet := {boot with writes := {boot.writes with durable := p.prior, last := p.prior}}
  let stored := routeRecord quiet owner (contents p.bytes)
  let offers := List.replicate p.count (message p.packet)
  let (held, immediate) := offerAll stored offers
  let (writing, some work) := poll held (word p.now) | none
  let encode : DriverFileWorker.Encode := fun key token =>
    if key = owner ∧ token = contents p.bytes then some p.bytes else none
  let failedJob ← job work none none false
  let first := DriverFileWorker.run encode failedJob
  guard (!first.2)
  let (rejected, escaped) := DriverFileWorker.complete encode writing failedJob (word p.now)
  guard escaped.isEmpty
  let some retryAt := rejected.writes.retryAt | none
  guard (p.now < retryAt && retryAt < 2^64)
  let (early, premature) := poll rejected (word (retryAt-1))
  let (retrying, some retried) := poll early (word retryAt) | none
  let retriedJob ← job retried first.1.visible first.1.acknowledged true
  let last := DriverFileWorker.run encode retriedJob
  guard last.2
  let (finish, released) := DriverFileWorker.complete encode retrying retriedJob (word retryAt)
  let to := fun (_ : DriverBarrier.Action) => DriverOutbox.recipients [0] [0,1,2,3]
  let outbound := released.flatMap (DriverOutbox.operations [0] to (fun _ => []))
  let sends := (DriverOutbox.poll outbound).1
  let sendRows ← sends.mapM fun op => do
    let .send peers id := op | none
    guard (id == contents p.packet)
    return Row.sent p.height p.view p.packet peers
  let resumed := SigningRefinement.resumeView (asViews p.restored)
  let fileRows := Row.create :: stages.map Row.stage
  let rows : List Row :=
    [.start p.prior p.now, .reserve p.height p.view] ++
    offers.map (fun _ => .broadcast p.height p.view p.packet) ++
    [.hold held.barrier.held.length, .buffer .bytes p.bytes, .begin work.seq p.now] ++ fileRows ++
    [.failed work.seq, .buffer .visible (first.1.visible.getD []), .waiting (retryAt-1),
      .retry retried.seq retryAt] ++ fileRows ++ [.durable finish.writes.durable] ++
    sendRows ++
    [.buffer .loaded (last.1.acknowledged.getD []), .views p.restored, .restored p.height resumed]
  return ⟨rows,work,retried,rejected,finish,immediate,premature,rejected.barrier.held,
    offers,released,sends,first,last,resumed⟩

/-- Each released timeout matches an offered timeout and its held write sequence.
The durable receipt is for the same bytes supplied to both file attempts. -/
def Verified (rows : List Row) (p : Params) (r : Result) : Prop :=
  rows = r.expected ∧ p.height = 1 ∧ p.view = 0 ∧ p.bytes ≠ [] ∧ p.packet ≠ [] ∧
  r.offered ≠ [] ∧ r.earlyEffects = [] ∧ r.earlyWrite = none ∧
  r.work = ⟨p.prior+1, .record owner (contents p.bytes)⟩ ∧ r.retryWork = r.work ∧
  r.afterFailure.writes.durable = p.prior ∧ r.afterFailure.receipts = [] ∧
  r.heldAfterFailure = r.offered.map (r.work.seq, ·) ∧
  r.firstFile.2 = false ∧ r.firstFile.1.visible = some p.bytes ∧ r.firstFile.1.acknowledged = none ∧
  r.lastFile.2 = true ∧ r.lastFile.1.acknowledged = some p.bytes ∧
  r.afterSuccess.receipts = [r.work] ∧ DriverTimeoutRelease.lastFile owner r.afterSuccess.receipts = some r.work ∧
  r.afterSuccess.writes.durable = r.work.seq ∧
  r.released = r.offered ∧ r.afterSuccess.barrier.held = [] ∧
  r.polledSends = List.replicate p.count (.send [1,2,3] (contents p.packet)) ∧
  p.restored.timeout = some p.view ∧ r.resumed = p.view ∧
  SigningRefinement.voteFenced (SigningRefinement.timeoutView (asViews p.restored)) r.resumed = true

instance (rows p r) : Decidable (Verified rows p r) := by unfold Verified; infer_instance

def check (rows : List Row) : Bool :=
  match params rows with
  | none => false
  | some p => match run p with
    | none => false
    | some r => decide (Verified rows p r)

theorem verified {rows : List Row} (accept : check rows = true) :
    ∃ p r, params rows = some p ∧ run p = some r ∧ Verified rows p r := by
  cases hp : params rows with
  | none => simp [check,hp] at accept
  | some p =>
    cases hr : run p with
    | none => simp [check,hp,hr] at accept
    | some r => exact ⟨p,r,rfl,hr,of_decide_eq_true (by simpa only [check,hp,hr] using accept)⟩

/-- A small witness includes two broadcasts and an earlier startup write.
Corrupting the retry correlation, file order, release count or restored fence
invalidates it. Each change acts only on that observable row. -/
private def control : List Row := [
  .start 1 60000, .reserve 1 0, .broadcast 1 0 [71,5], .broadcast 1 0 [71,5], .hold 2,
  .buffer .bytes [11,7], .begin 2 60000, .create, .stage .head, .stage .tail,
  .stage .syncFile, .stage .rename, .stage .syncDir, .failed 2, .buffer .visible [11,7],
  .waiting 60009, .retry 2 60010, .create, .stage .head, .stage .tail,
  .stage .syncFile, .stage .rename, .stage .syncDir, .durable 2, .sent 1 0 [71,5] [1,2,3],
  .sent 1 0 [71,5] [1,2,3], .buffer .loaded [11,7], .views ⟨none,none,some 0,none,none⟩, .restored 1 0]

example : check control = true := by decide +kernel
example : check (control.replace (.retry 2 60010) (.retry 1 60010)) = false := by decide +kernel
example : check (control.replace (.waiting 60009) (.waiting 60010)) = false := by decide +kernel
example : check (control.erase (.stage .syncFile)) = false := by decide +kernel
example : check (control.replace (.buffer .loaded [11,7]) (.buffer .loaded [11,8])) = false := by decide +kernel
example : check (control.erase (.sent 1 0 [71,5] [1,2,3])) = false := by decide +kernel
example : check (control.replace (.views ⟨none,none,some 0,none,none⟩)
    (.views ⟨none,none,none,none,none⟩)) = false := by decide +kernel

example : check (control.replace (.sent 1 0 [71,5] [1,2,3]) (.sent 1 0 [71,6] [1,2,3])) = false := by decide +kernel
example : check (control.replace (.sent 1 0 [71,5] [1,2,3]) (.sent 1 0 [71,5] [1,3,2])) = false := by decide +kernel

end Sumeragi.DriverReplay
