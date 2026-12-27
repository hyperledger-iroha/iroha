import FastpqHashWriter
import FastpqBlakeCore
import Fastpq.Security.BlockReader

/-! Instantiate the payment hashes with the two sequential BLAKE2b
parameter blocks. The public key decoder and Ed25519 verifier are supplied
by the transaction environment. The CLI reads lowercase hexadecimal
strings and prints the exact marked hashes and account bytes. -/

namespace Fastpq.Security.PaymentDigest
open NoritoProof (Bytes)
open TransactionAuth (external)
open AuthenticatedExecution (Evidence)
open BlakeCore (Digest)
set_option maxRecDepth 16384
set_option maxHeartbeats 640000

def core (size : UInt64) (personal : Bytes) : HashWriter.Core Digest where
  initial := BlakeCore.initial size personal
  compress := BlakeCore.compress
  output := BlakeCore.output

def account (personal bs : Bytes) : Vector UInt8 48 :=
  let c := core 48 personal
  let h := HashWriter.whole c c.initial 0 bs
  Vector.ofFn fun i => BlakeCore.byte h i.val

theorem single (personal key : Bytes) (size : key.length = 32) :
    account personal ([4,0,1,32] ++ key) = BlakeCore.controller personal key := by
  have width : ([4,0,1,32] ++ key).length = 36 := by simp [size]
  dsimp only [account]
  rewrite [HashWriter.whole.eq_def]
  simp only [HashWriter.pad, width, show ¬ 128 < 36 by decide, ↓reduceDIte]
  rfl

def payment := core 32 []

def parameters (d : Evidence) (short : Bytes → SourceAdmission.Hash)
    (long : Bytes → Bytes → Vector UInt8 48) : Evidence :=
  {d with env := {d.env with blake256 := short, blake384 := long}}

def install (d : Evidence) := parameters d (HashWriter.oneShot payment) account

def personal := "iroha:acct:id:v1".toUTF8.data.toList

def identity (key : Bytes) : Bytes :=
  [4,1] ++ (BlakeCore.controller personal key).toList

def Checks (raw : Bytes) (d : Evidence) (actor : Bytes → Bytes)
    (digest : Bytes → SourceAdmission.Hash) : Prop :=
  ∃ e, SignedWire.decode raw = some e ∧
    actor e.key = d.tx.payload.authority.toList ∧
    d.env.decodeEd e.key = some e.key ∧
    d.env.verifyEd e.key (digest e.payload) e.signature = true ∧
    digest (external e.payload) = d.origin.tape.entry.hash ∧
    d.tx.payload.instructions = [.transfer d.action]

def Calls (raw : Bytes) (d : Evidence) := Checks raw d identity (HashWriter.new payment)

theorem project (d : Evidence) (short : Bytes → SourceAdmission.Hash)
    (long : Bytes → Bytes → Vector UInt8 48) (actor : Bytes → Bytes)
    (commit : ∀ k : Bytes, k.length = 32 → [4,1] ++ (long personal ([4,0,1,32] ++ k)).toList = actor k)
    {c text raw x s} (g : BlockReader.admitted c text raw (parameters d short long) x s) :
    Checks raw d actor (fun b => HashWriter.mark (short b)) := by
  let z := Payment.specialize raw
    (PaymentOrigin.specialize (BlockReader.specialize c) (parameters d short long))
  have signed : SignedWire.admitted raw z x s := g.2.2.1.1
  have prep := (Bool.and_eq_true ..).mp signed.2
  obtain ⟨e,ok,bytes,_,p,w,sig,_⟩ := SignedWire.read_iff.mp signed.1
  obtain ⟨key,k,dec,id,verified,_,_,_,_,ins,entry,_⟩ :=
    AuthenticatedExecution.authenticated prep.1
  rewrite [w] at k
  obtain rfl := TransactionAuth.Witness.ed25519.inj k
  rewrite [p,sig] at verified
  rewrite [p] at entry
  exact ⟨e,SignedWire.decode_iff.mpr ⟨ok,bytes⟩,(commit e.key ok.2.2).symm.trans id,
    dec,verified,entry,ins⟩

theorem identity_eq (k : Bytes) (size : k.length = 32) :
    [4,1] ++ (account personal ([4,0,1,32] ++ k)).toList = identity k :=
  congrArg (fun v : Vector UInt8 48 => [4,1] ++ v.toList) (single personal k size)

theorem calls {c text raw d x s}
    (g : BlockReader.admitted c text raw (install d) x s) : Calls raw d :=
  project d (HashWriter.oneShot payment) account identity identity_eq g

open FieldRealization FixedAirInputs

theorem every_witness {v : Verifier.Profile Base Extension} {prog : AirEvaluator.Program n}
    {sheet : ConcreteAir.Sheet} {c text raw d x s cols}
    (g : BlockReader.admitted c text raw (install d) x s)
    (w : LedgerRows.Witness v prog sheet s.fixed.statement cols) :
    Calls raw d ∧ BlockReader.Position c raw (install d) ∧
    BlockReader.Corresponds c text raw (install d) x v prog sheet s cols :=
  ⟨calls g,BlockReader.position g,BlockReader.every_witness.mp ⟨g,w⟩⟩

def hex (bs : Bytes) : String :=
  let digits := "0123456789abcdef".toList.toArray
  String.ofList (bs.flatMap fun b => [digits[b.toNat / 16]!,digits[b.toNat % 16]!])

def parse : List Char → Option Bytes
  | [] => some []
  | [_] => none
  | a::b::cs => do
    let digits := "0123456789abcdef".toList
    let x := digits.idxOf a
    let y := digits.idxOf b
    guard (x < 16 && y < 16)
    return (16*x+y).toUInt8 :: (← parse cs)

def trace (line : String) : Option String := do
  let [mode,encoded] := line.splitOn "\t" | none
  let bs ← parse encoded.toList
  if mode = "message" then
    let n := bs.length / 2
    let chunks := [bs.take n,[],bs.drop n]
    let direct := HashWriter.new payment bs
    guard (HashWriter.newFromChunks payment chunks == direct)
    return hex direct.toList
  guard (mode = "payment")
  let e ← SignedWire.decode bs
  return String.intercalate "\t" [hex (HashWriter.new payment e.payload).toList,
    hex (HashWriter.new payment (external e.payload)).toList,hex (identity e.key)]

end Fastpq.Security.PaymentDigest

def main : IO Unit := do
  let input ← IO.getStdin
  repeat
    let s ← input.getLine
    if s.isEmpty then break
    let line := (s.dropEndWhile (· == '\n')).toString
    IO.println ((Fastpq.Security.PaymentDigest.trace line).getD "reject")
