import Sumeragi.ReceiveVote
import Sumeragi.DriverReplay
import Sumeragi.VoteReplayWire

/-! Replay canonical Rust validator-packet observations at a seven-member
proxy. The kernel checks complete canonical vote and QC bytes, binds the
signature bytes to the signing identities, and compares receipt, pool,
evidence and formation outcomes with the native observations. Native BLS
verification supplies the cryptographic result for each observed packet. -/
namespace Sumeragi.VoteReplay
open VotePool
abbrev Bytes := List UInt8

inductive Row where
  | committee (n q proxy : Nat)
  | round (phase : Kind) (height view : Nat)
  | vote (signer result : Nat) (auth : Bool) (bytes : Bytes)
  | observed (evidence certificates : Nat)
  | qc (phase : Kind) (height view result : Nat) (bytes : Bytes) (signers : List Nat)
  deriving DecidableEq, Repr

private def kind : String → Except String Kind
  | "prepare" => .ok .prepare
  | "commit" => .ok .commit
  | _ => .error "unknown vote kind"

private def flag : String → Except String Bool
  | "0" => .ok false
  | "1" => .ok true
  | _ => .error "invalid signature result"

private def read (line : String) : Except String Row := do
  let n := DriverReplay.number
  let hex := DriverReplay.hex
  match line.splitOn " " with
  | ["committee",a,b,c] => return .committee (← n a) (← n b) (← n c)
  | ["round",k,h,v] => return .round (← kind k) (← n h) (← n v)
  | ["vote",s,r,a,b] => return .vote (← n s) (← n r) (← flag a) (← hex b)
  | ["observed",e,q] => return .observed (← n e) (← n q)
  | ["qc",k,h,v,r,b,a,c,d,e,f] =>
    return .qc (← kind k) (← n h) (← n v) (← n r) (← hex b) (← [a,c,d,e,f].mapM n)
  | _ => throw "malformed vote observation"

def parse (text : String) : Except String (List Row) := do
  if text.utf8ByteSize > 2^20 then throw "vote capture exceeds 1 MiB"
  let lines := text.splitOn "\n"
  unless lines.getLast? == some "" do throw "vote capture requires a terminal newline"
  unless lines.length == 42 do throw "unexpected number of vote observations"
  lines.dropLast.mapM read

private inductive Expected where | pooled | duplicate | invalid | report
  deriving DecidableEq, Repr

private structure Input where
  signer : Nat
  signedBy : Nat
  result : Nat
  expected : Expected
  duplicateFrame : Bool := false
  deriving DecidableEq

private def plan (proxy : Nat) : Option (List Input) := do
  let [a,b,c,d,e,f] := (List.range 7).filter (· != proxy) | none
  return [⟨a,a,1,.pooled,false⟩,⟨a,a,1,.duplicate,true⟩,⟨b,a,1,.invalid,false⟩,
    ⟨f,f,2,.pooled,false⟩,⟨a,a,2,.report,false⟩,⟨b,b,1,.pooled,false⟩,
    ⟨c,c,1,.pooled,false⟩,⟨d,d,1,.pooled,false⟩,⟨e,e,1,.pooled,false⟩]

private structure Machine where
  slots : Pool := VotePool.empty
  seen : List Bytes := []
  first : Option (Vote × Bytes) := none
  signatures : List (Nat × Bytes) := []

-- Preserve the equality of opaque signature identities and the captured
-- bytes in both directions, across all steps and both fresh Core instances.
private def remember (s : Machine) (id : Nat) (bytes : Bytes) : Option Machine := do
  match s.signatures.lookup id with
  | some prior => guard (prior == bytes); return s
  | none =>
    guard (!(s.signatures.any fun p => p.2 == bytes))
    return {s with signatures := (id,bytes) :: s.signatures}

private def fields (phase : Kind) (result : Nat) : Fields :=
  ⟨phase,0,0,1,0,⟨0x42,result⟩⟩

-- Label each fixture signature by signing key and preimage. The two fixture
-- result digests occupy slots 1 and 2 in each phase. The wrong-key vote
-- claims b but carries a's genuine signature on precisely the first preimage.
private def signature (phase : Kind) (pk result : Nat) :=
  (2 * pk + (if phase == .prepare then 0 else 1)) * 3 + result

private def config : ReceiveVote.Config :=
  ⟨0,0,List.range 7,fun pk f sig =>
    (f.value.result == 1 || f.value.result == 2) && f == fields f.kind f.value.result &&
      sig == signature f.kind pk f.value.result⟩

private def body (proxy : Nat) (phase : Kind) (indices : List Nat) (s : Machine) (i : Input)
    (auth : Bool) (bytes : Bytes) :
    Option (Machine × Nat × Option QC) := do
  let sig ← VoteReplayWire.read (.vote i.signer) phase 1 0 i.result bytes
  let label := signature phase i.signedBy i.result
  let s ← remember s label sig
  if i.duplicateFrame then guard (s.first.map Prod.snd == some bytes)
  else guard (!s.seen.contains bytes)
  let x : Vote := ⟨fields phase i.result,i.signer,label⟩
  guard (ReceiveVote.verifyVote config x == auth)
  let core : ReceiveVote.Core :=
    ⟨1,0,s.slots,some proxy,fun _ => proxy,none,fun _ _ => false,(· == proxy)⟩
  let outcome := ReceiveVote.receive config core i.signer x
  guard (outcome.answer == {})
  let first := s.first.orElse (fun _ => some (x,bytes))
  let next := {s with seen := if i.duplicateFrame then s.seen else bytes :: s.seen, first}
  match outcome.decision, i.expected with
  | .pool admitted, .pooled =>
    guard (admitted == x)
    let site : Site := ⟨1,0,0,some proxy,proxy,none,false,false⟩
    -- The native verifier authenticated the aggregate for these five keys on
    -- the result-1 preimage. Supply success only for the five corresponding
    -- signature inputs in canonical signer order.
    let agg := fun shares => if shares == indices.map (fun j => signature phase j 1)
      then some (if phase == .prepare then 50 else 51) else none
    let (slots, cert) := VotePool.insert 7 agg (fun p site => (p,site)) site s.slots admitted
    return ({next with slots},0,cert)
  | .duplicate, .duplicate | .invalid, .invalid => return (next,0,none)
  | .report old incoming, .report =>
    guard (s.first.map Prod.fst == some old && incoming == x)
    return (next,1,none)
  | _, _ => none

private def runRound (proxy : Nat) (phase : Kind) (indices : List Nat) (s : Machine) :
    List Input → List Row → Option (Machine × List Row)
  | [], rows => some (s,rows)
  | i :: rest, .vote j result ok bytes :: .observed e q :: rows => do
    guard (i.signer == j && i.result == result)
    let (next, count, cert) ← body proxy phase indices s i ok bytes
    guard (count == e && q == cert.toList.length)
    match cert, rest with
    | none, _ :: _ => runRound proxy phase indices next rest rows
    | some formed, [] =>
      let .qc k h w r packet ss :: after := rows | none
      guard (formed.fields == fields phase 1 && formed.signers == indices && indices.length == VotePool.quorum 7)
      guard (k == formed.fields.kind && h == formed.fields.height.toNat && w == formed.fields.view.toNat &&
        r == formed.fields.value.result && ss == formed.signers)
      let sig ← VoteReplayWire.read (.qc ss) k h w r packet
      let final ← remember next formed.signature sig
      guard (!final.seen.contains packet)
      return ({final with seen := packet :: final.seen},after)
    | _, _ => none
  | _, _ => none

def replay (rows : List Row) : Option Nat := do
  let .committee 7 5 proxy :: .round .prepare 1 0 :: rest := rows | none
  let inputs ← plan proxy
  let indices := ((List.range 7).filter (· != proxy)).take 5
  let (first, .round .commit 1 0 :: rest) ← runRound proxy .prepare indices {} inputs rest | none
  let restarted := {first with slots := VotePool.empty, first := none}
  let (last, []) ← runRound proxy .commit indices restarted inputs rest | none
  return last.seen.length

/-- Sixteen distinct vote packets and two QC packets are accounted for. In
each phase only the first vote's wire bytes occur twice. -/
def check (rows : List Row) : Bool := replay rows == some 18

theorem verified {rows : List Row} (accepted : check rows = true) : replay rows = some 18 := by
  simpa [check] using accepted

-- Small logic witnesses carry canonical frames with synthetic signature data.
-- The separate Rust capture uses independently verified BLS signatures.
private def sampleVote (k : Kind) (j byKey result : Nat) (auth : Bool) : Row :=
  let sig := List.replicate 96 (signature k byKey result).toUInt8
  .vote j result auth (VoteReplayWire.encode (.vote j) k 1 0 result sig)
private def sampleQC (k : Kind) :=
  let sig := List.replicate 96 (if k == .prepare then 50 else 51)
  VoteReplayWire.encode (.qc [0,1,2,3,4]) k 1 0 1 sig
private def sampleRound (k : Kind) :=
  let v := sampleVote k
  [.round k 1 0, v 0 0 1 true, .observed 0 0, v 0 0 1 true, .observed 0 0,
   v 1 0 1 false, .observed 0 0, v 5 5 2 true, .observed 0 0, v 0 0 2 true, .observed 1 0,
   v 1 1 1 true, .observed 0 0, v 2 2 1 true, .observed 0 0, v 3 3 1 true, .observed 0 0,
   v 4 4 1 true, .observed 0 1, .qc k 1 0 1 (sampleQC k) [0,1,2,3,4]]
private def sample := .committee 7 5 6 :: (sampleRound .prepare ++ sampleRound .commit)

example : let sig := signature .prepare 0 1
    ReceiveVote.verifyVote config ⟨fields .prepare 1,0,sig⟩ = true ∧
    ReceiveVote.verifyVote config ⟨fields .prepare 1,1,sig⟩ = false ∧
    ReceiveVote.verifyVote config ⟨fields .commit 1,0,sig⟩ = false := by decide +kernel
#guard check sample
#guard !check (sample.set 4 (.vote 0 1 true [22]))
#guard !check (sample.replace (.observed 1 0) (.observed 0 0))
#guard !check (sample.set 6 (sampleVote .prepare 1 0 1 true))
#guard !check ((sample.set 14 (sampleVote .prepare 3 3 1 true)).set 16 (sampleVote .prepare 2 2 1 true))
#guard !check (sample.set 20 (.qc .prepare 1 0 1 (sampleQC .prepare) [1,0,2,3,4]))
#guard !check (sample.set 40 (.qc .commit 1 0 1 (sampleQC .prepare) [0,1,2,3,4]))
#guard !check sample.dropLast

end Sumeragi.VoteReplay
