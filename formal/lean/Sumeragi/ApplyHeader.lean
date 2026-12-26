/-! Canonical fixture header from `block_hash_preimage` and the native chain
hash (unkeyed BLAKE2b with digest length 32 and Iroha's final-byte marker).
Only the short message lengths required by the application replay are used. -/
namespace Sumeragi.ApplyHeader
abbrev Bytes := List UInt8

private def iv : Array UInt64 := #[
  0x6a09e667f3bcc908,0xbb67ae8584caa73b,0x3c6ef372fe94f82b,0xa54ff53a5f1d36f1,
  0x510e527fade682d1,0x9b05688c2b3e6c1f,0x1f83d9abfb41bd6b,0x5be0cd19137e2179]

private def sigma : Array (Array Nat) := #[
  #[0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15], #[14,10,4,8,9,15,13,6,1,12,0,2,11,7,5,3],
  #[11,8,12,0,5,2,15,13,10,14,3,6,7,1,9,4], #[7,9,3,1,13,12,11,14,2,6,5,10,4,0,15,8],
  #[9,0,5,7,2,4,10,15,14,1,11,12,6,8,3,13], #[2,12,6,10,0,11,8,3,4,13,7,5,15,14,1,9],
  #[12,5,1,15,14,13,4,10,0,7,6,3,9,2,8,11], #[13,11,7,14,12,1,3,9,5,0,15,4,8,6,2,10],
  #[6,15,14,9,11,3,0,8,12,2,13,7,1,4,10,5], #[10,2,8,4,7,6,1,5,15,11,9,14,3,12,13,0]]

private def rotate (x byBits : UInt64) := (x >>> byBits) ||| (x <<< (64 - byBits))

private def mix (v : Array UInt64) (a b c d : Nat) (x y : UInt64) :=
  let va := v[a]! + v[b]! + x
  let vd := rotate (v[d]! ^^^ va) 32
  let vc := v[c]! + vd
  let vb := rotate (v[b]! ^^^ vc) 24
  let va := va + vb + y
  let vd := rotate (vd ^^^ va) 16
  let vc := vc + vd
  let vb := rotate (vb ^^^ vc) 63
  (((v.set! a va).set! b vb).set! c vc).set! d vd

private def round (message : Array UInt64) (index : Nat) (v : Array UInt64) :=
  let s := sigma[index % 10]!
  let g := fun v a b c d i => mix v a b c d message[s[i]!]! message[s[i+1]!]!
  let v := g v 0 4 8 12 0
  let v := g v 1 5 9 13 2
  let v := g v 2 6 10 14 4
  let v := g v 3 7 11 15 6
  let v := g v 0 5 10 15 8
  let v := g v 1 6 11 12 10
  let v := g v 2 7 8 13 12
  g v 3 4 9 14 14

private def compress (h : Array UInt64) (bytes : Bytes) (count : Nat) (last : Bool) :=
  let data := bytes.toArray
  let word := fun (i : Nat) => (List.range 8).foldl (fun (w : UInt64) j =>
    w ||| ((data[i*8+j]?.getD 0).toUInt64 <<< (8*j).toUInt64)) 0
  let m := ((List.range 16).map word).toArray
  let v := (h ++ iv).set! 12 (iv[4]! ^^^ count.toUInt64)
  let v := if last then v.set! 14 (~~~iv[6]!) else v
  let final := (List.range 12).foldl (fun state i => round m i state) v
  ((List.range 8).map (fun i => h[i]! ^^^ final[i]! ^^^ final[i+8]!)).toArray

-- Bound replay inputs and process the final block even for an empty or exactly
-- block-aligned preimage. The counter is the cumulative number of input bytes.
def digest (bytes : Bytes) : Option Bytes := do
  guard (bytes.length ≤ 4096)
  let h := iv.set! 0 (iv[0]! ^^^ 0x01010020)
  let blocks := (bytes.length - 1) / 128 + 1
  let h := (List.range blocks).foldl (fun state i =>
    compress state ((bytes.drop (128*i)).take 128) (min (128*(i+1)) bytes.length) (i+1 == blocks)) h
  return (List.range 32).map fun i =>
    let b := (h[i/8]! >>> (8*(i%8)).toUInt64).toUInt8
    if i == 31 then b ||| 1 else b

#guard digest (List.replicate 265 0) == some [189, 35, 147, 61, 63, 84, 37, 133, 45, 160, 74, 235, 42, 102, 41, 132, 210, 162, 250, 215, 165, 137, 160, 217, 169, 183, 219, 8, 142, 128, 132, 21]

private def big (width n : Nat) : Bytes :=
  (List.range width).reverse.map fun i => (n >>> (8*i)).toUInt8
private def ascii (s : String) := s.toUTF8.data.toList

/-- Header context shared with the Rust fixture. The availability digest
and the proposer are read from the preimage; reconstruction fixes every byte
outside those fields, including both counted empty lists. -/
def preimage (height : Nat) (parent parentResult payloadHash availability : Bytes) (proposer : Nat) : Bytes :=
  ascii "sumeragi/block" ++ List.replicate 32 5 ++ big 8 0 ++ List.replicate 32 0xe0 ++
    big 8 height ++ big 8 0 ++ parent ++ parentResult ++ payloadHash ++ availability ++
    big 4 12 ++ big 4 proposer ++ big 4 0 ++ big 4 0


private def payloadHash : Bytes :=
  [0xae,0x7d,0xc9,0x3a,0xaa,0xab,0x4f,0x6b,0x68,0x6a,0x10,0x3c,0x78,0x08,0xaf,0x65,0xba,0x9f,0xcc,0xa5,0x1d,0x7d,0x52,0x76,0xe8,0xf7,0x5a,0xdb,0xc5,0x9b,0x15,0xf1]

-- Independent Blake2b-256 vectors, including the Iroha final-byte marker.
#guard digest [] == some [0x0e,0x57,0x51,0xc0,0x26,0xe5,0x43,0xb2,0xe8,0xab,0x2e,0xb0,0x60,0x99,0xda,0xa1,0xd1,0xe5,0xdf,0x47,0x77,0x8f,0x77,0x87,0xfa,0xab,0x45,0xcd,0xf1,0x2f,0xe3,0xa9]
set_option maxRecDepth 8192 in
set_option maxHeartbeats 4000000 in
theorem payloadHash_checked : digest (ascii "sumeragi/payload" ++ ascii "apply-replay") = some payloadHash := by
  decide +kernel

def check (height : Nat) (block parent parentResult native : Bytes) : Bool :=
  let availability := (native.drop 198).take 32
  let proposer := (native[237]?.getD 255).toNat
  height == 1 && parent.length == 32 && parentResult.length == 32 && native.length == 246 &&
    proposer < 7 && native == preimage height parent parentResult payloadHash availability proposer &&
    digest native == some block

theorem bound {height block parent result native} (accepted : check height block parent result native = true) :
    digest native = some block ∧ ∃ availability proposer, proposer < 7 ∧
      native = preimage height parent result payloadHash availability proposer := by
  simp only [check,Bool.and_eq_true,beq_iff_eq,decide_eq_true_eq] at accepted
  exact ⟨accepted.2,_,_,accepted.1.1.2,accepted.1.2⟩

private def sampleParent : Bytes := List.replicate 32 0xa0
private def sampleResult : Bytes := List.replicate 32 0xa1
private def sampleHeader := preimage 1 sampleParent sampleResult payloadHash (List.replicate 32 0x55) 2
private def sampleHash : Bytes := [0x1e,0xe5,0x28,0x70,0x24,0xd1,0xac,0xc7,0x86,0xe1,0x7c,0x00,0x62,0x7e,0xff,0xce,0x96,0x60,0x41,0x4d,0xeb,0xc5,0x13,0x58,0x88,0x20,0x14,0xc9,0xcf,0x9f,0xcf,0x6b]
#guard check 1 sampleHash sampleParent sampleResult sampleHeader
example : check 1 sampleHash sampleParent (List.replicate 32 0xa2) sampleHeader = false := by decide +kernel
end Sumeragi.ApplyHeader
