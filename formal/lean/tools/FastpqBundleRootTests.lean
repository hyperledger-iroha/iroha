import FastpqBundleRootImage
import FastpqBundleRootVector
import FastpqBundleRootStore

/-! Replay the root vector at the empty, singleton and largest frame counts.
Each case begins with mixed initialized and absent bytes. Change unrelated
bytes in the iterator process between pushes. -/
open Fastpq.Security

namespace BundleRootTests

private def process (epoch : Nat) : IteratorMapping.Process := fun p =>
  if (p+epoch)%3 = 0 then none else some ⟨(p+epoch).toUInt8,3,none⟩

private def commitment (i : Nat) : List UInt8 :=
  if i = 0 then List.replicate 32 0
  else if i = 1 then List.replicate 32 255
  else (List.range 32).map fun j =>
    if i%2 = 0 ∧ j = 31 then 0 else (193*i+29*j).toUInt8

private def checkHeader (m : ReturnBytes.Memory) (slot ptr len cap : Nat) : IO Unit := do
  let raw := [cap,ptr,len].flatMap (DecoderRefinement.writeLE 8)
  unless ReturnBytes.load m slot 24 == some raw &&
      DecodedHeap.header m slot == some ⟨ptr,len,cap⟩ do
    throw (IO.userError s!"wrong root vector header at {len}/{cap}")

private def run (sp cap : Nat) : IO Unit := do
  let slot := BundleRootVector.slot sp
  let ptr := BundleRootVector.data sp
  unless slot == sp+112+0xd08 && ptr == sp+16384 do
    throw (IO.userError "unexpected header or allocation placement")
  let mut m := BundleRootVector.start (process 0) sp cap
  checkHeader m slot ptr 0 cap
  for j in [:32*cap] do
    unless m (ptr+j) == IteratorProcess.byte (process 0) (ptr+j) do
      throw (IO.userError "initialization touched unused capacity")
  for i in [:cap] do
    let current := process (i+1)
    let before := BundleRootVector.merge sp cap m current
    let bytes := commitment i
    let field := List.replicate 40 (0x27 : UInt8) ++ [32] ++ bytes ++ [0x57]
    let digest := BundleRootVector.digest field
    unless digest == bytes do throw (IO.userError "root byte offset")
    let some after := BundleRootStore.push before slot (DecoderRefinement.little digest)
      | throw (IO.userError "premature capacity growth")
    unless ReportDrop.word after (slot+16) == some (i+1) do
      throw (IO.userError s!"length after push {i}")
    let last := ptr+32*(i+1)
    if i+1 < cap then
      unless after last == IteratorProcess.byte (process 0) last do
        throw (IO.userError "next element touched")
    m := after
  let out := BundleRootVector.merge sp cap m (process 251)
  checkHeader out slot ptr cap cap
  unless (BundleRootStore.push out slot 1).isNone do
    throw (IO.userError "full vector used the no-growth branch")
  for i in [:cap] do
    unless ReturnBytes.load out (ptr+32*i) 32 == some (commitment i) do
      throw (IO.userError s!"wrong commitment at {i}/{cap}")
  for p in [slot-1,slot+24,ptr-1,ptr+32*cap] do
    unless out p == IteratorProcess.byte (process 251) p do
      throw (IO.userError "unrelated byte restored from stale memory")

#eval show IO Unit from do
  for cap in [0,1,128] do run 0x40000 cap
  IO.println "Verified 129 roots, 3 full-capacity boundaries and 6 vector headers."
  IO.println "Matched 4128 returned bytes and preserved unused capacity and surrounding memory."

/- Exercise the caller, both 16-byte moves and the stub arguments.
Changing a mapped instruction must be visible to the interpreter. -/
#eval show IO Unit from do
  let image ← (← IO.getEnv "FASTPQ_TEST_BUNDLE").mapM IO.FS.readBinFile
  let sp := 0x40000
  let root := DecoderRefinement.little (commitment 3)
  let slot := BundleRootVector.slot sp
  for slide in [0,UInt64.ofNat (2^64-CaptureLoading.extent)] do
    let m := CaptureLoading.load (BundleRootImage.overlay (fun _ => 0x5a)) (fun _ => none) slide
    let before := BundleRootVector.start m sp 1
    let some after := BundleRootImage.append m slide sp root before
      | throw (IO.userError "push was not reached")
    checkHeader after slot (BundleRootVector.data sp) 1 1
    unless ReturnBytes.load after (BundleRootVector.data sp) 32 == some (commitment 3) do
      throw (IO.userError "getter spill or push changed the commitment")
    for site in [BundleRootImage.Site.call,.body] do
      let offset := BundleRootImage.addr site
      let xs := BundleRootImage.code site
      unless BundleRootImage.words m slide site == some xs do
        throw (IO.userError "wrong row-root instruction sequence")
      for i in [:4*xs.length] do
        let p := slide.toNat+offset+i
        let some c := m p | throw (IO.userError "missing text")
        if let some raw := image then
          unless raw[offset+i]? == some c.value do throw (IO.userError "wrong file byte")
        let denied := fun q => if q == p then some {c with perm := 1} else m q
        unless (BundleRootImage.append denied slide sp root before).isNone do
          throw (IO.userError "execute denial ignored")
    for i in [:32] do
      let src := sp+112+0x1340
      let bytes := ReportMemory.overlay before src (commitment 3)
      let missing := fun q => if q == src+i then none else bytes q
      unless (BundleRootCall.run BundleRootCall.caller BundleRootCall.getter (sp+112) missing).isNone do
        throw (IO.userError "incomplete getter input accepted")
    IO.println s!"At slide {slide}, 60 execute denials and 32 incomplete getter inputs rejected."
  if image.isSome then IO.println "All 15 row-root instructions matched the linked image."

end BundleRootTests
