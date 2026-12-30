import FastpqDeployMachStreams
import FastpqImportProvider

/-! Identify the library and symbols behind the two lazy calls and their
shared binder. The offset loaded by a stub helper must be the start of
a record in the retained lazy stream. Ordinary binds instead carry the
current library, symbol and address across opcodes. -/
namespace Fastpq.Security.DeployBind
open DeployMachFix (lazyBytes eagerBytes delayed advance operand payload width ordinal)
open ImportProvider (Bytes ascii stringZ)
set_option maxRecDepth 32768
set_option maxHeartbeats 4000000

structure Request where
  slot : Nat
  library : Nat
  name : Bytes
  deriving DecidableEq

/-- The image parser checks the complete command sequence. Its only
library dependencies are the eight LC_LOAD_DYLIB commands. Ordinals
count these commands in order starting at one. -/
def libraryAt (ord : Nat) (header : List UInt8) : Option Bytes := do
  guard (0 < ord)
  let image ← DeployMach.parse header
  let rows ← DeployMach.scan image.count (header.drop 32)
  let libs := rows.filter fun cmd => cmd.take 4 == [12,0,0,0]
  let row ← libs[ord-1]?
  ImportProvider.dependency (row.map UInt8.toNat) 12

private def readName (x : Nat) : Option Bytes := do
  let (sym,_) ← stringZ ((payload x).map UInt8.toNat)
  guard (!sym.isEmpty)
  return sym

/-- Reuse the segment, canonical offset, name and terminator checks
of the lazy fixup decoder. Retain its ordinal and name as well. -/
def lazyAt : Nat → List Nat → Option Request
  | _, [] => none
  | offset, x::rest => do
    if offset = 0 then
      let slot ← delayed rest.isEmpty x
      let (_,tail) ← operand 4 (x/256)
      return ⟨slot,tail%16,← readName (tail/65536)⟩
    let n ← width x
    guard (n ≤ offset)
    lazyAt (offset-n) rest

structure Write where
  symbolOffset : Nat
  bindOffset : Nat
  request : Request
  deriving DecidableEq

/-- Keep the actual SET_SYMBOL and store offsets. The address cursor
advances for every opcode, including the repeated strided stores. -/
private def walk (size : Nat) : Nat → Nat → DeployMachFix.Cursor → Nat → Nat → Bytes →
    Option (List Write)
  | 0, _, _, _, _, _ => none
  | fuel+1, x, c, lib, mark, name => do
    let op := x%256
    if op = 0 then
      guard ((List.range 8).any fun i => x == 256^(i+1))
      return []
    let (rest,next,targets) ← advance x c
    let pos := size - (← width x)
    let lib' := if ordinal op then op%16 else lib
    let mark' := if op = 0x40 then pos else mark
    let name' ← if op = 0x40 then readName (x/256) else some name
    let more ← walk size fuel rest next lib' mark' name'
    return targets.map (fun slot => ⟨mark',pos,⟨slot,lib',name'⟩⟩) ++ more

/-- Require a unique write to the selected slot in the entire stream. -/
def eagerAt (slot x : Nat) : Option Write := do
  let writes ← walk (← width x) 64 x {} 0 0 []
  let [w] := writes.filter (fun w => w.request.slot == slot) | none
  return w

structure Records : Prop where
  library : libraryAt 2 DeployMach.header = some (ascii "/usr/lib/libSystem.B.dylib")
  bzero : lazyAt 0x83e lazyBytes = some ⟨0x117e8c288,2,ascii "_bzero"⟩
  memcpy : lazyAt 0xddc lazyBytes = some ⟨0x117e8c4f0,2,ascii "_memcpy"⟩
  memset : lazyAt 0xdfb lazyBytes = some ⟨0x117e8c500,2,ascii "_memset"⟩
  binder : eagerAt 0x117e88b88 eagerBytes =
    some ⟨213,231,⟨0x117e88b88,2,ascii "dyld_stub_binder"⟩⟩
  slots : DeployMachFix.pinned.later[81]? = some 0x117e8c288 ∧
    DeployMachFix.pinned.later[158]? = some 0x117e8c4f0 ∧
    DeployMachFix.pinned.later[160]? = some 0x117e8c500 ∧
    DeployMachFix.pinned.binds[119]? = some 0x117e88b88

theorem records : Records := by
  constructor <;> decide +kernel

#print axioms records
end Fastpq.Security.DeployBind
