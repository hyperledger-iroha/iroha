import FastpqDeployMachBytes

/-! Walk the pinned daemon's arm64 Mach-O commands from the contiguous
prefix. The command sizes determine every slice. Segment names select
the VM and file ranges, and only sections of __TEXT can supply the
validator's instructions and literals. -/
namespace Fastpq.Security.DeployMach
set_option maxRecDepth 24000
set_option maxHeartbeats 2400000

structure Segment where
  vm : Nat
  span : Nat
  off : Nat
  size : Nat
  maxProt : Nat
  initProt : Nat
  deriving DecidableEq

structure Section where
  vm : Nat
  size : Nat
  off : Nat
  deriving DecidableEq

structure Image where
  count : Nat
  pageZero : Segment
  text : Segment
  dataConst : Segment
  data : Segment
  linkEdit : Segment
  code : Section
  constants : Section
  rebase : Nat × Nat
  bind : Nat × Nat
  weakBind : Nat × Nat
  lazyBind : Nat × Nat
  exports : Nat × Nat
  entry : Nat
  deriving DecidableEq

private abbrev Bytes := List UInt8

private def field (b : Bytes) (p : Nat) (n : Nat := 4) : Nat :=
  ((b.drop p).take n).foldr (fun x y => x.toNat + 256*y) 0

private def named (b : Bytes) (p : Nat) (s : String) : Bool :=
  let xs := s.toList.map (fun c => c.toNat.toUInt8)
  ((b.drop p).take 16) == xs ++ List.replicate (16-xs.length) 0

/-- Every command is aligned and complete. The last one consumes the
remaining bytes, so there are no implicit gaps or extra commands. -/
def scan : Nat → List UInt8 → Option (List (List UInt8))
  | 0, b => if b.isEmpty then some [] else none
  | n+1, b => do
    let len := field b 4
    guard (8 ≤ len ∧ len % 8 = 0)
    let (cmd,rest) := b.splitAt len
    guard (cmd.length = len)
    return cmd :: (← scan n rest)

private def segment (cmd : Bytes) (name : String) : Option Segment := do
  guard (field cmd 0 = 25 ∧ cmd.length = 72 + 80 * field cmd 64)
  guard (named cmd 8 name)
  let s : Segment := ⟨field cmd 24 8, field cmd 32 8, field cmd 40 8, field cmd 48 8,
    field cmd 56, field cmd 60⟩
  guard (s.size ≤ s.span ∧ s.off+s.size ≤ fileSize ∧ s.vm+s.span ≤ 2^64)
  return s

private def selected (t : Segment) (rows : List Bytes) (name : String) : Option Section := do
  let [x] := rows.filter (fun r => named r 0 name) | none
  guard (named x 16 "__TEXT")
  let s : Section := ⟨field x 32 8, field x 40 8, field x 48⟩
  guard (field x 60 = 0 ∧ field x 64 % 256 = 0)
  guard (t.vm ≤ s.vm ∧ s.vm+s.size ≤ t.vm+t.span ∧ t.off ≤ s.off ∧
    s.off+s.size ≤ t.off+t.size ∧ s.off-t.off = s.vm-t.vm)
  return s

private def extent (s : Segment) (cmd : Bytes) (p : Nat) : Option (Nat × Nat) := do
  let off := field cmd p
  let len := field cmd (p+4)
  guard ((off = 0 ∧ len = 0) ∨ (s.off ≤ off ∧ off+len ≤ s.off+s.size))
  return (off,len)

/-- Parse the arm64 executable layout used here. Check command identifiers
in order, including the commands skipped after checking their framing.
No part of the symbol, library or code-signature payload is interpreted. -/
def parse (b : List UInt8) : Option Image := do
  guard (field b 0 = 0xfeedfacf ∧ field b 4 = 0x100000c ∧ field b 8 = 0 ∧ field b 12 = 2)
  let count := field b 16
  guard (b.length = 32 + field b 20 ∧ field b 24 = 0xa00085 ∧ field b 28 = 0)
  let cs ← scan count (b.drop 32)
  guard (cs.map (fun c => field c 0) =
    [25,25,25,25,25,0x80000022,2,11,14,27,50,42,0x80000028,12,12,12,12,12,12,12,12,38,41,29])
  let z :: t :: c :: d :: l :: dyld :: _ := cs | none
  let zp ← segment z "__PAGEZERO"
  let tx ← segment t "__TEXT"
  let dc ← segment c "__DATA_CONST"
  let da ← segment d "__DATA"
  let le ← segment l "__LINKEDIT"
  guard (zp.vm+zp.span ≤ tx.vm ∧ tx.vm+tx.span ≤ dc.vm ∧ dc.vm+dc.span ≤ da.vm ∧
    da.vm+da.span ≤ le.vm)
  guard (tx.initProt = 5 ∧ tx.maxProt = 5 ∧ tx.size = tx.span ∧ tx.off = 0)
  let rows := (List.range (field t 64)).map (fun i => (t.drop (72+80*i)).take 80)
  let code ← selected tx rows "__text"
  let constants ← selected tx rows "__const"
  guard (b.length ≤ code.off ∧ code.off+code.size ≤ constants.off)
  guard (dyld.length = 48)
  let some main := cs[12]? | none
  guard (main.length = 24)
  let entry := field main 8 8
  guard (code.off ≤ entry ∧ entry+4 ≤ code.off+code.size ∧ entry%4 = 0)
  return ⟨count,zp,tx,dc,da,le,code,constants,← extent le dyld 8,← extent le dyld 16,
    ← extent le dyld 24,← extent le dyld 32,← extent le dyld 40,entry⟩

def image : Image :=
  ⟨24,⟨0,0x100000000,0,0,0,0⟩,
    ⟨0x100000000,0x17980000,0,395837440,5,5⟩,
    ⟨0x117980000,0x50c000,395837440,5292032,3,3⟩,
    ⟨0x117e8c000,0x124000,401129472,344064,3,3⟩,
    ⟨0x117fb0000,0xd58000,401473536,13978864,1,1⟩,
    ⟨0x100000c00,0x1209cb74,3072⟩,⟨0x11362c000,0x1710ef0,325238784⟩,
    (401473536,180000),(401653536,344),(0,0),(401653880,6216),(401660096,9467256),3977368⟩

def endVM : Nat := image.linkEdit.vm + image.linkEdit.span

theorem parsed : parse header = some image := rfl

theorem ordered :
    image.pageZero.vm + image.pageZero.span ≤ image.text.vm ∧
    image.text.vm + image.text.span ≤ image.dataConst.vm ∧
    image.dataConst.vm + image.dataConst.span ≤ image.data.vm ∧
    image.data.vm + image.data.span ≤ image.linkEdit.vm ∧ endVM ≤ 2^64 ∧
    image.text.off + image.text.size ≤ image.dataConst.off ∧
    image.dataConst.off + image.dataConst.size ≤ image.data.off ∧
    image.data.off + image.data.size ≤ image.linkEdit.off ∧
    image.linkEdit.off + image.linkEdit.size = fileSize := by decide

#print axioms parsed
#print axioms ordered
end Fastpq.Security.DeployMach
