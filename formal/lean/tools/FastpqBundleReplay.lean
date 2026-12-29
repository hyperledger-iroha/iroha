import FastpqBundleSelection

/-! Exercise both call windows at the first and last permitted slide
and at an interior placement. Leave holes at both ends of each region
to check that the caller cannot fabricate unreadable argument bytes. -/
namespace Fastpq.Security.BundleReplay
open BundleVerify (enter limits)
open Native.Abi (Relation)
open NoritoProof (Bytes)

private def policy : List Nat :=
  [1, 257, 65539, 0x1020304050607080, 2^32+5, 2^40+6, 2^48+7, 2^56+8, 2^64-1]

private def payload : Bytes := [0, 0x7f, 0x80, 0xff, 0x42]

private def memory (p : Nat) : Option UInt8 :=
  if p ≥ 0x20000 then payload[p-0x20000]?
  else if p ≥ 0x11030 then (DecoderRefinement.bytesOf policy)[p-0x11030]?
  else none

private def input : BundleCall.Input UInt64 := ⟨23,0x30000,0x20000,5,0x84567890abcdef01⟩

private def selection : IO Unit := do
  let h : SourceAdmission.Hash := Vector.replicate 32 17
  let l : SourceAdmission.Leaf :=
    ⟨⟨h,7⟩,1,5,2,⟨h,.executionCall,some (8,h),12⟩,h,11,h,h⟩
  let data : EffectFrame.Payload := ⟨[7],h,[[0],[1],[2],[3]],[11]⟩
  let b := BundleSelection.batch l data [h]
  unless b.leaf.length == 259 && b.leaf == (ManifestCodec.leaf l).drop 40 do
    throw (IO.userError "incorrect nested leaf payload")
  for n in ([0,1] : List UInt64) do
    let x := {input with ordinal := n}
    let expected := EffectFrame.segment b n.toNat.toUInt32
    unless BundleSelection.dispatch 0 x b == some expected do
      throw (IO.userError "wrong segment context")
    unless (BundleSelection.dispatch 0 {x with frame := 0} b).isNone do
      throw (IO.userError "exhausted iterator supplied a context")
    unless (BundleSelection.dispatch 0 x {b with roots := []}).isNone do
      throw (IO.userError "accepted a short root chain")
  for n in ([2,0x100000000,0x100000001] : List UInt64) do
    unless (BundleSelection.dispatch 0 {input with ordinal := n} b).isNone do
      throw (IO.userError "truncated or out-of-range segment ordinal")
  IO.println "Effect ordinals, leaf payload and root chain passed."

private def validate : IO Unit := do
  selection
  for r in ([.transfer,.effect] : List Relation) do
    for slide in ([0,0x100000000,0xffffffffffae0000] : List UInt64) do
      let some (bs,s) := enter r slide input memory
        | throw (IO.userError s!"failed to enter at {slide}")
      unless bs == payload && limits s == policy && s.allocation == input.verifier.toNat do
        throw (IO.userError "wrong proof, limits or allocation ceiling")
      for p in ([0x11030,0x11077,0x20000,0x20004] : List Nat) do
        let hole := fun q => if q = p then none else memory q
        unless (enter r slide input hole).isNone do
          throw (IO.userError s!"read through a hole at {p}")
      unless (enter r slide {input with frame := 0} memory).isNone do
        throw (IO.userError "entered after iterator exhaustion")
      unless (enter r slide {input with length := 6} memory).isNone do
        throw (IO.userError "read past the supplied slice")
      let some (empty,_) := enter r slide {input with length := 0} memory
        | throw (IO.userError "failed to pass a zero-length slice")
      unless empty.isEmpty do throw (IO.userError "extended an empty slice")
  IO.println "Both bundle callers passed at three placements with full, empty and missing inputs."

#eval validate

end Fastpq.Security.BundleReplay
