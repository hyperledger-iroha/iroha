import FastpqBundleWindows
import FastpqBundleLimits
import FastpqBundleTrace

/-! Compare all eight retained caller blocks with the linked Mach-O
and exercise executable permissions at both ends of the slide range. -/
open Fastpq.Security
open IteratorMapping (Process Cell)
open BundleWindows (words blocks overlay)

namespace BundleWindowTests

def replaceAt (m : Process) (addr : Nat) (c : Option Cell) : Process :=
  fun p => if p == addr then c else m p

def checkBlock (image : Option ByteArray) (m : Process) (slide : UInt64)
    (b : BundleCall.Block) : IO Nat := do
  let w := BundleCall.window b
  let size := 4*w.live.length
  if let some file := image then
    unless w.base + size ≤ file.size do
      throw (IO.userError s!"missing image bytes for {repr b}")
  let some code := words m slide b
    | throw (IO.userError s!"mapping failed for {repr b}")
  unless code == w.live do
    throw (IO.userError s!"caller mismatch at {w.base}")
  let mut cells := #[]
  for i in [:size] do
    let off := w.base+i
    let some c := m (slide.toNat+off)
      | throw (IO.userError s!"absent mapped byte at file offset {off}")
    if let some file := image then
      unless c.value == file[off]! do
        throw (IO.userError s!"wrong file byte at offset {off}")
    unless c.perm == 5 && c.source == some off do
      throw (IO.userError s!"mapped byte or metadata mismatch at file offset {off}")
    cells := cells.push c
  -- Snapshot the actual cells once. Repeated permission tests use
  -- this exact block and no surrounding executable memory.
  let base := slide.toNat + w.base
  let copy : Process := fun p => if base ≤ p then cells[p-base]? else none
  unless words copy slide b == some code do
    throw (IO.userError s!"unexpected out-of-block fetch at {w.base}")
  for h : i in [:cells.size] do
    let c := cells[i]
    let p := base+i
    for mode in [none,some {c with perm := 1}] do
      unless (words (replaceAt copy p mode) slide b).isNone do
        throw (IO.userError s!"missing execution denial at {p}")
    let altered := some {c with value := c.value ^^^ 1}
    let expected := code.modify (i/4) (fun x => x ^^^ (1 <<< (8*(i%4))))
    unless words (replaceAt copy p altered) slide b == some expected do
      throw (IO.userError s!"wrong word after changing byte at {p}")
  return code.length

#eval show IO Unit from do
  let image ← (← IO.getEnv "FASTPQ_TEST_BUNDLE").mapM IO.FS.readBinFile
  for slide in [0,UInt64.ofNat (2^64-CaptureLoading.extent)] do
    let m := CaptureLoading.load (overlay (fun _ => 0x5a)) (fun _ => none) slide
    let mut count := 0
    for b in blocks do
      count := count + (← checkBlock image m slide b)
    unless blocks.length == 8 && count == 138 do
      throw (IO.userError "unexpected caller coverage")
    for r in [Native.Abi.Relation.effect,.transfer] do
      let x : BundleCall.Input UInt64 := ⟨7,0x23000,0x34000,32,0x4567⟩
      let read := words m slide
      let some a := BundleTrace.dispatch read x r | throw (IO.userError "missing call")
      unless a = BundleCall.expected x r do throw (IO.userError "wrong arguments")
      let short := fun b => if b = (BundleCall.path r).segment then none else read b
      let last := { x with frame := 0 }
      unless ((BundleTrace.start short last r).bind BundleTrace.branch) == some false &&
          (BundleTrace.dispatch short last r).isNone &&
          (BundleTrace.dispatch short x r).isNone do throw (IO.userError "invalid branch")
    let source := if image.isSome then "linked file" else "captured words"
    IO.println s!"At slide {slide}, 138 instructions in 8 blocks matched the {source}."
    IO.println "All 552 missing bytes, 552 execute denials and 552 single-bit changes detected."

/-- Copy alternating initialized and uninitialized bytes through both
relation slots. Exercise every limit byte independently. -/
private def testBundleLimits : IO Unit := do
  let limits : Codegen.Segment := ⟨256,262144,20000,5,77,256,77,16,301,5000000⟩
  let table := DecoderRefinement.bytesOf (BundleVerify.limits limits)
  let input : BundleCall.Input UInt64 := ⟨2,0x13000,0x20000,4,5000000⟩
  for r in [Native.Abi.Relation.effect,.transfer] do
    let a := BundleCall.expected input r
    let p := BundleCall.path r
    let m : IteratorMapping.Process := fun i =>
      if 0x11030 ≤ i ∧ i < 0x11030 + 72 then some ⟨table[i-0x11030]!,1,none⟩
      else if 0x20000 ≤ i ∧ i < 0x20004 then some ⟨i.toUInt8,1,none⟩
      else if p.relation ≤ i ∧ i < p.relation+p.size ∧ i%2 = 0 then some ⟨i.toUInt8,1,none⟩
      else none
    let some (proof,out) := BundleLimits.receive a m | throw (IO.userError "receipt failed")
    unless proof == [0,1,2,3] && BundleVerify.limits out == BundleVerify.limits limits &&
        limits.allocation == out.allocation do throw (IO.userError "receipt changed")
    let some z := BundleLimits.execute a m | throw (IO.userError "move failed")
    for i in [:p.size] do
      unless z (p.arg+i) == IteratorProcess.byte m (p.relation+i) do throw (IO.userError "padding")
    for i in [:72] do
      let absent : IteratorMapping.Process := fun q => if q == 0x11030+i then none else m q
      let denied : IteratorMapping.Process := fun q =>
        if q == 0x11030+i then some ⟨table[i]!,2,none⟩ else m q
      unless (BundleLimits.receive a absent).isNone && (BundleLimits.receive a denied).isNone do
        throw (IO.userError "access")
    for i in [:4] do
      let hole : IteratorMapping.Process := fun q => if q == 0x20000+i then none else m q
      unless (BundleLimits.receive a hole).isNone do throw (IO.userError "payload")
  IO.println "Both callers matched 704 bytes including padding and rejected 288 limit faults and 8 proof faults."
  let perm (_ : Nat) := 3
  let m : ReturnBytes.Memory := fun p => some p.toUInt8
  unless (BundleLimits.replay perm m [⟨31,32,2⟩]).isNone do throw (IO.userError "overlap")
  unless (BundleLimits.replay perm m [⟨2^64-1,32,2⟩]).isNone do throw (IO.userError "src overflow")
  unless (BundleLimits.replay perm m [⟨32,2^64-1,2⟩]).isNone do throw (IO.userError "dst overflow")
  for i in [:72] do
    let nop : Nat → Nat := fun p => if p == 1024+i then 1 else 3
    unless (BundleLimits.replay nop m [⟨32,1024,72⟩]).isNone do throw (IO.userError "readonly")
  IO.println "The copy loop rejected 72 denied writes, overlap and both address overflows."
#eval testBundleLimits

end BundleWindowTests
