import FastpqDeployDalekWords
import FastpqDeployGuardWords
import FastpqGuardControl

/-! Decoder for the linked validator diagnostics. The operands stay in
their original bit positions. Check every instruction and each local
transfer before using straight-line blocks in the execution model. -/
namespace Fastpq.Security.DeployDalekDecode
open DeployDalekWords
open DeployWords (blackBox blackBoxEntry step1 step1Entry decompress decompressEntry
  smallOrder smallOrderEntry)
set_option maxRecDepth 32000
set_option maxHeartbeats 5000000

inductive Op where
  | loadStore (bytes : Nat) (unscaled : Bool)
  | pair (bytes : Nat)
  | addr | plus | minus | literal | insert | invert | bias
  | mask51 | mask8 | mask1 | bitfield | narrow | bfi
  | timesAdd | timesHi | wide | extract | add | adds | sub | adc | inc
  | andX | andW | orX | orW | cmp | testByte | eq | ne | countdown
  | low | high | fromX | dup | zero | zip | ext | acc
  | vsub | vadd | vand | vor | sel | keep | replace
  | bl | tail | cbz | skip | again | ret | bad
  deriving BEq, Repr

def reg (w shift : Nat) := (w >>> shift) % 32

def alu (w : Nat) : Op :=
  match w &&& 0xffe0fc00 with
  | 0x9bc07c00 => .timesHi
  | 0x8b000000 | 0x8b40cc00 => .add
  | 0xab000000 | 0xab000400 => .adds
  | 0xcb000000 => .sub
  | 0x9a000000 => .adc
  | 0x9a803400 => if reg w 5 == reg w 16 then .inc else .bad
  | 0x8a000000 => .andX
  | 0x0a000000 => .andW
  | 0xaa000000 => .orX
  | 0x2a000000 | 0x2a000400 | 0x2a001000 | 0x2a001800 => .orW
  | 0x6b000000 => if w%32 == 31 then .cmp else .bad
  | 0x4ee08400 => .vadd
  | 0x6ee08400 => .vsub
  | 0x4e201c00 => .vand
  | 0x4ea01c00 => .vor
  | 0x4ec03800 => .zip
  | 0x6e004000 => .ext
  | 0x6e601c00 => .sel
  | 0x6ee01c00 => .keep
  | 0x6ea01c00 => .replace
  | _ => .bad

def unary (w : Nat) : Op :=
  match w &&& 0xfffffc00 with
  | 0x9240c800 => .mask51
  | 0x92401c00 => .mask8
  | 0x12000000 => .mask1
  | 0x53077c00 => .narrow
  | 0x331d7000 => .bfi
  | 0x9e660000 => .low
  | 0x4e183c00 => .high
  | 0x9e670000 => .fromX
  | 0x4e080c00 => .dup
  | 0x6f4d1400 => .acc
  | _ => match w &&& 0xffffffe0 with
    | 0x1a9f17e0 => .eq
    | 0x1a9f07e0 => .ne
    | 0x6f00e400 => .zero
    | 0xb27ccbe0 => .bias
    | _ => alu w

def decode (w : Nat) : Op :=
  match w &&& 0xffc00000 with
  | 0xa8c00000 | 0xa9000000 | 0xa9400000 | 0xa9800000 => .pair 8
  | 0xad000000 | 0xad400000 => .pair 16
  | 0x39000000 | 0x39400000 => .loadStore 1 false
  | 0xb9000000 | 0xb9400000 => .loadStore 4 false
  | 0xf9000000 | 0xf9400000 => .loadStore 8 false
  | 0x3d800000 | 0x3dc00000 => .loadStore 16 false
  | 0x38400000 | 0xf8000000 | 0xf8400000 | 0x3c800000 | 0x3cc00000 =>
    if (w &&& 0xc00) != 0 then .bad
    else .loadStore (if w >>> 26 == 14 then 1 else if w >>> 26 == 15 then 16 else 8) true
  | 0x91000000 => .plus
  | 0xd1000000 => .minus
  | 0x52800000 | 0xd2800000 => .literal
  | 0x92800000 | 0x92c00000 => .invert
  | 0xf2c00000 => .insert
  | 0xd3400000 => .bitfield
  | 0x93c00000 => .extract
  | _ =>
    if w >>> 26 == 37 then .bl
    else if w &&& 0x9f000000 == 0x90000000 then .addr
    else if w &&& 0xffe08000 == 0x9b000000 then .timesAdd
    else if w &&& 0xffe08000 == 0x9ba00000 then .wide
    else match w with
    | 0x71000421 => .countdown
    | 0x72001c1f => .testByte
    | 0xd65f03c0 => .ret
    | 0x140018d3 => .tail
    | 0x34000828 => .cbz
    | 0x14000002 => .skip
    | 0x54fff621 => .again
    | _ => unary w

def tables : List (Nat × List Nat) := [
  (timesEntry,times),(packEntry,pack),(blackBoxEntry,blackBox),(twiceEntry,twice),
  (powLastEntry,powLast),(powEntry,pow),(ctEqEntry,ctEq),(sqrtRatioEntry,sqrtRatio),
  (step1Entry,step1),(decompressEntry,decompress),(smallOrderEntry,smallOrder)]

def localSites (xs : List Nat) := xs.zipIdx.filterMap fun (w,i) =>
  match decode w with
  | .bad | .ret | .again | .tail | .cbz | .skip | .countdown => some (i,w)
  | _ => none

def sites : List (List (Nat × Nat)) :=
  let done (n : Nat) := [(n,0xd65f03c0)]
  [done 127,done 93,done 4,done 444,[(83,0x71000421),(84,0x54fff621)] ++ done 89,
   done 420,[(213,0x140018d3)],done 444,done 164,
   [(11,0x34000828),(75,0x14000002)] ++ done 82,done 158]

theorem covered : tables.map (fun row => localSites row.2) = sites ∧
    (tables.map (fun row => row.2.length)).sum = 2249 := by decide +kernel

#print axioms covered
end Fastpq.Security.DeployDalekDecode
