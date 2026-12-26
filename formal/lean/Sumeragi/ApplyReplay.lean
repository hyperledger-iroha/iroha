import Sumeragi.ApplyHeader
import Sumeragi.DelayedApply
import Sumeragi.DriverFeedback
import Sumeragi.AppliedWindow
import Sumeragi.VoteAuthentication
import Sumeragi.VoteReplayWire
import Sumeragi.DriverReplay

/-! Replay the native CommitQC, delayed body, worker operations and applied
notice. The native BLS verifier attests each captured share and aggregate.
The worker returns explicit prepare, durable-append and publication outcomes. -/
namespace Sumeragi.ApplyReplay
open VotePool
abbrev Bytes := List UInt8

inductive Row where
  | scenario (good : Bool)
  | committee (size quorum proxy : Nat)
  | genesis (height : Nat) (hash result : Bytes)
  | vote (signer : Nat) (frame : Bytes)
  | qc (frame : Bytes)
  | tip (committed applied : Nat)
  | missing (count : Nat)
  | body (height : Nat) (hash parent result preimage : Bytes)
  | emit (height : Nat) (hash frame : Bytes)
  | prepare (height : Nat) (hash result : Bytes)
  | append (height : Nat) (hash : Bytes)
  | publish (height : Nat) (hash : Bytes)
  | applied (height : Nat) (hash header : Bytes) (epoch : Nat) (context : Bytes)
  | parent (height : Nat) (hash result : Bytes) (epoch : Nat) (context : Bytes)
  | halt
  deriving DecidableEq, Repr

private def digest (s : String) : Except String Bytes := do
  let bytes ← DriverReplay.hex s
  unless bytes.length == 32 do throw "expected a 32-byte digest"
  return bytes

private def read (line : String) : Except String Row := do
  let n := DriverReplay.number
  let bytes := DriverReplay.hex
  match line.splitOn " " with
  | ["case","good"] => return .scenario true
  | ["case","wrongParent"] => return .scenario false
  | ["committee",a,b,c] => return .committee (← n a) (← n b) (← n c)
  | ["genesis",h,b,r] => return .genesis (← n h) (← digest b) (← digest r)
  | ["vote",i,f] => return .vote (← n i) (← bytes f)
  | ["qc",f] => return .qc (← bytes f)
  | ["tip",h,a] => return .tip (← n h) (← n a)
  | ["missing",c] => return .missing (← n c)
  | ["body",h,b,p,r,header] => return .body (← n h) (← digest b) (← digest p) (← digest r) (← bytes header)
  | ["emit",h,b,f] => return .emit (← n h) (← digest b) (← bytes f)
  | ["prepare",h,b,r] => return .prepare (← n h) (← digest b) (← digest r)
  | ["append",h,b] => return .append (← n h) (← digest b)
  | ["publish",h,b] => return .publish (← n h) (← digest b)
  | ["applied",h,b,hd,e,c] => return .applied (← n h) (← digest b) (← digest hd) (← n e) (← digest c)
  | ["parent",h,b,r,e,c] => return .parent (← n h) (← digest b) (← digest r) (← n e) (← digest c)
  | ["halt","inconsistent"] => return .halt
  | _ => throw "unrecognized commit/application observation"

def parse (text : String) : Except String (List Row) := do
  unless text.utf8ByteSize ≤ 2^20 do throw "apply capture exceeds 1 MiB"
  let lines := text.splitOn "\n"
  unless lines.getLast? == some "" do throw "apply capture requires a terminal newline"
  lines.dropLast.mapM read

private abbrev identityOf := VoteAuthentication.byteIdentity
private def repeated (b : UInt8) := List.replicate 32 b
private def result := repeated 1
private def epochContext := repeated 0xe0

-- The fixture always uses height one and view zero. All frame fields including
-- both digest values are checked by readValue before the input can enter a pool.
private def form (proxy : Nat) (block packet : Bytes) (rows : List Row) : Option QC := do
  let voters := ((List.range 7).filter (· != proxy)).take (quorum 7)
  let aggregate ← VoteReplayWire.readValue (.qc voters) .commit 1 0 block result packet
  let fields : Fields := ⟨.commit,identityOf (repeated 5),identityOf (List.replicate 8 0 ++ epochContext),
    1,0,⟨identityOf block,identityOf result⟩⟩
  let shares ← rows.mapM fun row => do
    let .vote i frame := row | none
    let sig ← VoteReplayWire.readValue (.vote i) .commit 1 0 block result frame
    return (⟨fields,i,identityOf sig⟩ : Vote)
  guard (shares.map Vote.signer == voters && (shares.map Vote.sig).eraseDups.length == voters.length)
  let agg := fun sigs => if sigs == shares.map Vote.sig then some (identityOf aggregate) else none
  let site : Site := ⟨1,0,0,some proxy,proxy,none,false,false⟩
  let mut pool := VotePool.empty
  let mut formed := none
  for x in shares do
    guard formed.isNone
    let (next,cert) := VotePool.insert 7 agg (fun p s => (p,s)) site pool x
    pool := next
    formed := cert
  let cert ← formed
  guard (cert.signers == voters && cert.signature == identityOf aggregate)
  return cert

private def config : AppliedNotice.Config :=
  ⟨⟨⟨0,identityOf epochContext⟩,16,identityOf (repeated 0xe1),0,UInt64.ofNat (2^64-1),identityOf (repeated 0xe2)⟩,
    List.range 7,0⟩

private def applied (head : CommitApply.Head) (tip : CommitInstall.Tip) (rows : List Row) : Option (List Row) := do
  let .prepare ph pb localResult :: .append ah ab :: .publish ch cb :: .applied eh eb hd ep ctx ::
      .parent nextHeight parentHash parentResult nextEpoch nextContext :: .tip installed appliedHeight :: rest := rows | none
  let backoff : DriverPersistence.Backoff := ⟨1,10⟩
  let qualified := fun (h : Nat) (b : Bytes) => h == head.height.toNat && identityOf b == head.qc.fields.value.blockHash
  let (c1,p) := CommitApply.start head .fresh {} 0 (fun _ => false) false
  guard (p == some (.prepare,head) && qualified ph pb)
  let prepared := CommitApply.complete backoff 0 head .fresh c1 0 (.prepared (some (identityOf localResult)))
  let (c2,a) := CommitApply.start head prepared.phase prepared.cursor 0 (fun _ => false) false
  guard (a == some (.append,head) && qualified ah ab)
  let appended := CommitApply.complete backoff 0 head prepared.phase c2 0 (.appended true none)
  let (c3,c) := CommitApply.start head appended.phase appended.cursor 0 (fun _ => false) false
  guard (c == some (.publish,head) && qualified ch cb)
  let published := CommitApply.complete backoff 0 head appended.phase c3 0 (.published config.params)
  -- The fixture observes next_input(0), but does not export the deadlines.
  -- Check the collected FIFO head against that observation.
  let feedback := DriverFeedback.collect ⟨false,[]⟩ (published.event.toList.map DriverFeedback.Item.worker)
  let [.worker (raw@(.blockApplied height hash header cfg))] := feedback.pending | none
  guard (height.toNat == eh && hash == identityOf eb && header == head.header && identityOf hd == hash && cfg == config.params &&
    ep == config.epoch.id.number.toNat && ctx == epochContext)
  let slots : AppliedNotice.Window := fun k => if k == 1 || k == 2 then some (.ready config) else none
  let state : AppliedNotice.State := ⟨0,⟨tip.height,tip.value.blockHash,tip.prev.map Value.blockHash⟩,slots⟩
  let headers : AppliedNotice.Headers := ⟨fun _ => head.height,fun _ => identityOf hd,fun _ => config.epoch.id⟩
  let update := AppliedNotice.Update.continuation (.ready config)
  let event ← CertifiedApply.notice (fun id => if id == config.params then some update else none) raw
  let writeSet ← AppliedNotice.consume headers (· == config) state event
  guard (writeSet == AppliedWindow.writes height update)
  let after := AppliedNotice.publish state event (some writeSet)
  guard (AppliedNotice.consume headers (· == config) after event).isNone
  let next ← AppliedNotice.ahead after.applied 1
  let some (.ready nextConfig) := after.slots next | none
  guard (nextHeight == next.toNat && identityOf parentHash == tip.value.blockHash &&
    identityOf parentResult == tip.value.result && nextEpoch == nextConfig.epoch.id.number.toNat &&
    identityOf nextContext == nextConfig.epoch.id.context && after.applied.toNat == appliedHeight &&
    installed == after.tip.height.toNat)
  return rest

private def runCase (expected : Bool) (rows : List Row) : Option (Bytes × List Row) := do
  let .scenario good :: .committee n q proxy :: .genesis genesis oldHash oldResult :: tail := rows | none
  guard (expected == good && n == 7 && q == quorum n && proxy < n && genesis == 0 &&
    oldHash == repeated 0xa0 && oldResult == repeated 0xa1)
  let votes := tail.take q
  let .qc packet :: .tip committed initialApplied :: .missing count :: .body bh hash parent parentResult preimage :: rest :=
    tail.drop q | none
  guard (bh == 1 && initialApplied == genesis && parent == oldHash &&
    parentResult == (if good then oldResult else repeated 0xa2))
  guard (ApplyHeader.check bh hash parent parentResult preimage)
  let qc ← form proxy hash packet votes
  let env : CommitInstall.Env := ⟨fun _ => none, fun _ => some (List.range n),fun _ _ => true⟩
  let old : CommitInstall.Tip := ⟨0,⟨identityOf oldHash,identityOf oldResult⟩,none,false,none,none,none⟩
  let installed ← CommitInstall.commitHeight env ⟨old,[],fun _ => none⟩ false 1 .formed false qc
  guard (installed.tip.height.toNat == committed && installed.tip.commitQC == some qc &&
    installed.result.emitted.length == count && installed.result.stop == .missing &&
    installed.want == some ⟨identityOf hash,1,qc.signers⟩)
  let key := identityOf hash
  let body : CommitInstall.Body := ⟨key,identityOf preimage,key,UInt64.ofNat bh,⟨identityOf parent,identityOf parentResult⟩⟩
  -- The fresh kernel has no earlier wants. Native admission checks the
  -- signed body and allocation owners, which the capture does not serialize.
  let want ← installed.want
  let wants := DelayedApply.request (fun _ => none) (fun _ => none) 0 want
  guard (wants key == some body.height)
  let arrival := DelayedApply.admitBody ⟨installed.result.blocks,wants⟩ installed.result.pending body
  guard (arrival.stored == some body && (arrival.wants key).isNone)
  let flushed := arrival.result
  if good then
    let [action] := flushed.emitted | none
    let .emit h b f :: after := rest | none
    guard (action == ⟨body,qc⟩ && flushed.stop == .drained && h == action.body.height.toNat &&
      identityOf b == action.body.hash && f == packet)
    let head : CommitApply.Head := ⟨action.body.height,action.body.headerId,action.body.bodyId,action.qc⟩
    return (hash, ← applied head installed.tip after)
  else
    let .halt :: .tip t a :: after := rest | none
    guard (flushed.newHalt false && flushed.emitted.isEmpty && flushed.pending == installed.result.pending &&
      t == installed.tip.height.toNat && a == initialApplied)
    return (hash,after)

def check (rows : List Row) : Bool := (do
  let (good,rest) ← runCase true rows
  let (bad,after) ← runCase false rest
  return after.isEmpty && good != bad).getD false

end Sumeragi.ApplyReplay
