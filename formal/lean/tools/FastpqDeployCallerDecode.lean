import FastpqDeployPostSigned

/-! Decode the straight-line arm64 caller from the last short update
through the call to padding. Offsets and the forward BL displacement
are in bytes. The memory forms have an SP base and no writeback. -/
namespace Fastpq.Security.DeployCaller
set_option maxRecDepth 32000
set_option maxHeartbeats 1600000

inductive Op where
  | ldrQ (d off : Nat)
  | strQ (d off : Nat)
  | ldpQ (d e off : Nat)
  | stpQ (d e off : Nat)
  | ldpX (d e off : Nat)
  | stpX (d e off : Nat)
  | add (d n imm : Nat)
  | lsr (d n shift : Nat)
  | lsl (d n shift : Nat)
  | adds (d n m shift : Nat)
  | adc (d n m : Nat)
  | rev (d n : Nat)
  | mov (d imm : Nat)
  | bl (delta : Nat)
  deriving DecidableEq, Repr

/-- The signed seven-bit offset must be positive. Paired loads
require distinct destination registers. -/
private def pair (op : Nat → Nat → Nat → Op) (width regs : Nat) (load : Bool)
    (w : Nat) : Option Op := do
  let d := w%32
  let e := w/2^10%32
  let k := w/2^15%128
  guard (w/32%32 = 31 ∧ 0 < k ∧ k < 64)
  guard (d < regs ∧ e < regs ∧ (load = false ∨ d ≠ e))
  return op d e (width*k)

/-- Q0 through Q2 hold the vector lanes. X31 denotes SP only as a
memory base or as the source of ADD immediate. The two shifts are
the LSR and LSL aliases of 64-bit UBFM. -/
def decode (w : Nat) : Option Op := do
  guard (w < 2^32)
  let d := w%32
  let n := w/32%32
  let m := w/2^16%32
  let imm := w/2^10%4096
  let shift := w/2^10%64
  match w &&& 0xffc00000 with
  | 0x3dc00000 =>
    guard (n = 31 ∧ d < 3 ∧ 0 < imm)
    return .ldrQ d (16*imm)
  | 0x3d800000 =>
    guard (n = 31 ∧ d < 3 ∧ 0 < imm)
    return .strQ d (16*imm)
  | 0xad400000 => pair .ldpQ 16 3 true w
  | 0xad000000 => pair .stpQ 16 3 false w
  | 0xa9400000 => pair .ldpX 8 31 true w
  | 0xa9000000 => pair .stpX 8 31 false w
  | 0x91000000 =>
    guard (d < 31)
    return .add d n imm
  | 0xd3400000 =>
    guard (d < 31 ∧ n < 31)
    let rot := w/2^16%64
    if shift = 63 then return .lsr d n rot
    guard (rot = shift+1)
    return .lsl d n (64-rot)
  | _ =>
    if w &&& 0xffe00000 = 0xab000000 then
      guard (d < 31 ∧ n < 31 ∧ m < 31)
      return .adds d n m shift
    if w &&& 0xffe0fc00 = 0x9a000000 then
      guard (d < 31 ∧ n < 31 ∧ m < 31)
      return .adc d n m
    if w &&& 0xfffffc00 = 0xdac00c00 then
      guard (d < 31 ∧ n < 31)
      return .rev d n
    if w &&& 0xffe00000 = 0x52800000 then
      guard (d < 31)
      return .mov d (w/32%2^16)
    let k := w%2^26
    guard (w/2^26 = 37 ∧ 0 < k ∧ k < 2^25)
    return .bl (4*k)

def program : List Op := [
  .ldrQ 2 288, .ldpQ 0 1 224, .stpQ 0 1 432,
  .ldpQ 0 1 256, .strQ 0 464, .stpQ 1 2 480,
  .ldpQ 0 1 160, .stpQ 0 1 368, .ldpQ 0 1 192, .stpQ 0 1 400,
  .ldpQ 0 1 96, .stpQ 0 1 304, .ldpQ 0 1 128,
  .add 9 31 304, .ldpX 10 8 496, .lsr 11 8 54, .lsr 12 10 61,
  .lsl 10 10 3, .stpQ 0 1 336, .adds 8 10 8 10, .adc 10 12 11,
  .rev 10 10, .rev 8 8, .stpX 10 8 32,
  .add 21 31 512, .add 8 31 512, .add 0 9 64, .add 1 31 32,
  .mov 2 16, .bl 22844]

theorem decoded : ((DeployReloc.body.drop 82).take 30).mapM decode = some program := by
  decide +kernel

theorem link (slide : Nat) :
    let pc := slide+DeployReloc.entry+4*111
    DeployReloc.body[111]? = some 0x9400164f ∧ decode 0x9400164f = some (.bl 22844) ∧
    GuardControl.target pc 0x9400164f = pc+22844 ∧
    pc+22844 = slide+DeployHash.padEntry ∧ pc+4 = slide+DeployReloc.entry+4*112 := by
  refine ⟨by decide +kernel,by decide,rfl,?_,?_⟩
  · unfold DeployReloc.entry DeployHash.padEntry
    omega
  · omega

#print axioms decoded
#print axioms link
end Fastpq.Security.DeployCaller
