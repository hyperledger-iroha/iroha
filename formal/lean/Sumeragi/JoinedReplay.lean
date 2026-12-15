import Sumeragi.CertificateBitmap
import Sumeragi.VoteReplayWire
import Sumeragi.ApplyHeader
import Sumeragi.StoreReplay
import Sumeragi.VoteAuthentication

/-! Recheck the single native execution that forms a QC at the proxy, appends
the same certified frame to Kura, publishes State and delivers BlockApplied.
Signatures and filesystem observations are supplied by the Rust run. -/
namespace Sumeragi.JoinedReplay
open VotePool

abbrev Bytes := List UInt8

structure Capture where
  genesis : Nat
  height : Nat
  instanceId : Bytes
  epoch : Nat
  context : Bytes
  size : Nat
  threshold : Nat
  shares : List (Nat × Bytes)
  certificate : Bytes
  header : Bytes
  prepared : Nat × Bytes × Bytes
  refused : Nat
  appended : Nat
  published : Nat
  feedback : Nat × Bytes
  applied : Nat × Bytes × Bytes
  storage : List StoreReplay.Row
  deriving Repr

private def share (line : String) : Except String (Nat × Bytes) := do
  let ["vote",i,frame] := line.splitOn " " | throw "expected vote"
  return (← DriverReplay.number i, ← DriverReplay.hex frame)

def parse (s : String) : Except String Capture := do
  unless s.utf8ByteSize ≤ 65536 do throw "joined capture exceeds 64 KiB"
  let domain :: tail := s.splitOn "\n" | throw "missing domain"
  let ["domain",old,h,id,number,context,size,threshold] := domain.splitOn " " | throw "bad domain"
  let num := DriverReplay.number
  let bytes := DriverReplay.hex
  let q ← num threshold
  let shares ← (tail.take q).mapM share
  let cert :: body :: prep :: retry :: append :: publish :: feedback :: applied :: store := tail.drop q
    | throw "missing joined operations"
  let ["qc",packet] := cert.splitOn " " | throw "expected QC"
  let ["body",hdr] := body.splitOn " " | throw "expected body"
  let ["prepare",ph,b,r] := prep.splitOn " " | throw "expected Prepare"
  let ["refused",refused] := retry.splitOn " " | throw "expected append refusal"
  let ["append",ah] := append.splitOn " " | throw "expected durable append"
  let ["publish",ch] := publish.splitOn " " | throw "expected publication"
  let ["feedback",fh,fb] := feedback.splitOn " " | throw "expected BlockApplied"
  let ["applied",finalH,finalB,finalR] := applied.splitOn " " | throw "expected applied parent"
  return ⟨← num old,← num h,← bytes id,← num number,← bytes context,← num size,q,shares,
    ← bytes packet,← bytes hdr,(← num ph,← bytes b,← bytes r),← num refused,← num ah,← num ch,
    (← num fh,← bytes fb),(← num finalH,← bytes finalB,← bytes finalR),← StoreReplay.parse ("\n".intercalate store)⟩

private def big (width n : Nat) : Bytes :=
  (List.range width).reverse.map fun i => (n >>> (8*i)).toUInt8

private def ascii (s : String) := s.toUTF8.data.toList

private def roundBytes (t : Capture) :=
  t.instanceId ++ big 8 t.epoch ++ t.context ++ big 8 t.height ++ big 8 0

/-- Extract the signer bytes immediately before the nested 96-byte signature
field in the compact QC frame. The caller checks the entire canonical frame
and its checksum. The outer field length is compact. The signature has an eight-byte sequence count. -/
def readBitmap (frame : Bytes) (width : Nat) : Option Bytes := do
  guard (width + 105 ≤ frame.length)
  let suffix := frame.drop (frame.length - (width + 105))
  guard ((suffix.drop width).take 9 == [104,96,0,0,0,0,0,0,0])
  return suffix.take width

theorem bitmapSuffix (before bitmap sig : Bytes) (size : sig.length = 96) :
    readBitmap (before ++ bitmap ++ ([104,96,0,0,0,0,0,0,0] ++ sig)) bitmap.length = some bitmap := by
  simp [readBitmap,List.append_assoc,size,guard]

/-- Reconstruct each full Norito packet and the tagged QC digest consumed by
Kura. The captured workload uses a view-zero header and empty control witness. -/
def verifies (t : Capture) : Bool := (do
  let .request h frame :: _ := t.storage | none
  guard (StoreReplay.check t.storage && h == t.height && h == t.genesis+1 && h < 2^64 &&
    t.epoch < 2^64 && t.instanceId.length == 32 && t.context.length == 32 &&
    4 ≤ t.size && t.size ≤ 31 && t.size % 3 == 1 && t.threshold == quorum t.size)
  let voters := t.shares.map Prod.fst
  guard (voters.length == t.threshold && voters == (List.range t.size).filter voters.contains)
  let value := (h,frame.block,frame.result)
  guard (t.prepared == value && t.applied == value && t.feedback == (h,frame.block) &&
    t.refused == h && t.appended == h && t.published == h)
  let domain := roundBytes t
  guard ((ascii "sumeragi/block" ++ domain).isPrefixOf t.header &&
    ApplyHeader.digest t.header == some frame.block)
  let width := (t.size+7)/8
  let packet := fun subject signature => VoteReplayWire.encodeIn t.instanceId t.epoch t.context
    width subject .commit h 0 frame.block frame.result signature
  let sigOf := fun (bytes : Bytes) => bytes.drop (bytes.length-96)
  let agg := sigOf t.certificate
  guard (agg.length == 96 && t.certificate == packet (.qc voters) agg)
  let bitmap ← readBitmap t.certificate width
  guard (CertificateBitmap.wellFormed t.size bitmap && CertificateBitmap.ones bitmap == voters &&
    CertificateBitmap.countOnes bitmap == t.threshold)
  let qcHash := ApplyHeader.digest (ascii "sumeragi/qc" ++ [3] ++ domain ++ frame.block ++ frame.result ++
    big 4 width ++ bitmap ++ big 4 agg.length ++ agg)
  guard (qcHash == some frame.qc)
  let identity := VoteAuthentication.byteIdentity
  let fields : Fields := ⟨.commit,identity t.instanceId,identity (big 8 t.epoch ++ t.context),
    .ofNat h,0,⟨identity frame.block,identity frame.result⟩⟩
  let votes ← t.shares.mapM fun (i,bytes) => do
    let sig := sigOf bytes
    guard (sig.length == 96 && bytes == packet (.vote i) sig)
    return (⟨fields,i,identity sig⟩ : Vote)
  guard ((votes.map Vote.sig).eraseDups.length == t.threshold)
  let aggregate := fun sigs => if sigs == votes.map Vote.sig then some (identity agg) else none
  let site : Site := ⟨.ofNat h,0,2,none,0,none,false,false⟩
  let mut pool := VotePool.empty
  let mut qc := none
  for vote in votes do
    guard qc.isNone
    let step := VotePool.insert t.size aggregate (fun p r => (p,r)) site pool vote
    pool := step.1
    qc := step.2
  guard (qc == some ⟨fields,voters,identity agg⟩)
  return true : Option Bool).getD false

end Sumeragi.JoinedReplay
