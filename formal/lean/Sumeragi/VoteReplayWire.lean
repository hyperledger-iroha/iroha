import Sumeragi.VotePool
import Sumeragi.NoritoChecksum

/-! The canonical `WireMessage` layout for the seven-validator native vote
replay. Every scalar, field length, byte-array wrapper and header byte is
checked. The fixture fixes the instance and both epoch fields. The application
capture supplies the full block and result digests.
The 96 bytes at the end are a signature authenticated by the native BLS
verifier. This module covers the uncompressed v0.0, COMPACT_LEN layout. -/
namespace Sumeragi.VoteReplayWire
open VotePool
abbrev Bytes := List UInt8

inductive Subject where
  | vote (index : Nat)
  | qc (signers : List Nat)
  deriving DecidableEq

private def little (width : Nat) (n : Nat) : Bytes :=
  (List.range width).map fun i => (n >>> (8*i)).toUInt8

-- All fixture fields fit in two shortest-form unsigned LEB128 bytes.
private def field (bs : Bytes) : Bytes :=
  let n := bs.length
  let len := if n < 128 then [n.toUInt8] else [(n%128+128).toUInt8, (n/128).toUInt8]
  len ++ bs

private def subjectFields (bitmapBytes : Nat) : Subject → Bytes
  | .vote i => field (little 4 i)
  | .qc ss =>
    let mask := ss.foldl (fun bits i => bits ||| (1 <<< i)) (0 : Nat)
    -- Bitmap(Vec<u8>) wraps an eight-byte sequence count and LSB-first mask bytes.
    field (field (little 8 bitmapBytes ++ little bitmapBytes mask))

private def payloadIn (instanceId : Bytes) (number : Nat) (context : Bytes) (bitmapBytes : Nat) (s : Subject) (k : Kind) (h v : Nat) (block result sig : Bytes) : Bytes :=
  let tag := match s with | .vote _ => 1 | .qc _ => 2
  let kind := match k with | .prepare => 0 | .commit => 1
  let epoch := field (little 8 number) ++ field (field context)
  let body := field (little 4 kind) ++ field (field instanceId) ++ field epoch ++
    field (little 8 h) ++ field (little 8 v) ++ field (field block) ++ field (field result) ++
    subjectFields bitmapBytes s ++ field (little 8 sig.length ++ sig)
  little 4 tag ++ field body

-- frame_hash::<WireMessage> from the native schema identity. These 16 bytes
-- are checked on every input and output packet, including saved captures.
private def schema : Bytes :=
  [0xfe,0x7b,0x9c,0x43,0x90,0xac,0x67,0xf4,0xaa,0x50,0x2b,0xf0,0x70,0xfb,0x06,0xff]

def encodeIn (instanceId : Bytes) (number : Nat) (context : Bytes) (bitmapBytes : Nat) (s : Subject) (k : Kind) (h v : Nat) (block result sig : Bytes) : Bytes :=
  let data := payloadIn instanceId number context bitmapBytes s k h v block result sig
  [0x4e,0x52,0x54,0x30,0,0] ++ schema ++ [0] ++ little 8 data.length ++
    little 8 (NoritoChecksum.crc64 data).toNat ++ [0x02] ++ data

private def payload := payloadIn (List.replicate 32 5) 0 (List.replicate 32 0xe0) 1
def encodeValue := encodeIn (List.replicate 32 5) 0 (List.replicate 32 0xe0) 1

/-- Read the signature only when the entire advertised frame re-encodes
exactly with the claimed fields. Lengths are fixed by the two Rust types. -/
def readValue (s : Subject) (k : Kind) (h v : Nat) (block result packet : Bytes) : Option Bytes :=
  let (valid,length) := match s with
    | .vote i => (decide (i < 7),325)
    | .qc ss => (ss == (List.range 7).filter (fun j => ss.contains j),331)
  let sig := packet.drop (length - 96)
  if valid && h < 2^64 && v < 2^64 && block.length == 32 && result.length == 32 && packet.length == length &&
      packet.drop 40 == payload s k h v block result sig &&
      packet == encodeValue s k h v block result sig then some sig else none

theorem exactValue {s k h v b r packet sig} (ok : readValue s k h v b r packet = some sig) :
    packet = encodeValue s k h v b r sig := by
  cases s <;> simp only [readValue] at ok <;> split at ok <;> try contradiction
  all_goals
    rename_i yes
    cases Option.some.inj ok
    simp only [Bool.and_eq_true,beq_iff_eq] at yes
    exact yes.2

def encode (s : Subject) (k : Kind) (h v r : Nat) (sig : Bytes) :=
  encodeValue s k h v (List.replicate 32 0x42) (List.replicate 32 r.toUInt8) sig

def read (s : Subject) (k : Kind) (h v r : Nat) (packet : Bytes) :=
  if r < 256 then readValue s k h v (List.replicate 32 0x42) (List.replicate 32 r.toUInt8) packet else none

theorem exact {s k h v r packet sig} (ok : read s k h v r packet = some sig) :
    packet = encode s k h v r sig := by
  unfold read at ok
  split at ok
  · exact exactValue ok
  · contradiction

-- Each changed claim below has a well-framed packet with a correct checksum
-- for its original contents. The typed field comparison rejects the change.
private def sampleSig : Bytes := List.replicate 96 0x80
private def vote := encode (.vote 2) .prepare 1 0 1 sampleSig
private def cert := encode (.qc [0,1,2,3,4]) .commit 1 0 1 sampleSig
set_option maxRecDepth 4096 in
example : read (.vote 3) .prepare 1 0 1 vote = none ∧ read (.vote 2) .prepare 1 0 2 vote = none ∧
    read (.qc [0,1,2,3,5]) .commit 1 0 1 cert = none := by decide +kernel

end Sumeragi.VoteReplayWire
