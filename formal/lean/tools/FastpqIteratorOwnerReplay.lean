import FastpqIteratorOwner

/-! Check mixed address order, minimum capacities, denial at each grant,
an overlap in unused capacity and cleanup after partial construction. -/
namespace Fastpq.Security.IteratorOwnerReplay
open IteratorOwner
open NoritoProof (Bytes)

private def fs : List Bytes := [[29],List.replicate 8 31,List.replicate 9 37]

private def p : Addresses := ⟨0x14000,fun i =>
  if i = 0 then 0x13000 else if i = 1 then 0x14060 else 0x14068⟩

private def limits : Codegen.Segment :=
  ⟨256,262144,20000,5,77,256,77,16,301,5000000⟩

private def background : ReturnBytes.Memory := fun _ => some 0xa5

private def expect (ok : Bool) (name : String) : IO Unit :=
  unless ok do throw (IO.userError name)

private def runPrefix (owners : ReportDrop.Owners) (n : Nat) : IO Unit := do
  let a := plan p fs
  let initialized := fs.take n
  let mem := IteratorMemory.install background a initialized limits
  expect (owners.live p.base == some (.allocation 96 8)) "bad outer grant"
  expect (DecodedHeap.header mem a.outer == some ⟨p.base,n,4⟩) "length or capacity"
  for i in [:n] do
    let some x := IteratorFrames.registers mem a.outer i | throw (IO.userError "missing borrow")
    expect (x.frame.toNat == p.base+24*i && x.ordinal.toNat == i) "wrong descriptor"
    expect (x.bytes.toNat == p.buffer i && x.length.toNat == fs[i]!.length) "wrong slice"
    expect (ReturnBytes.load mem (p.buffer i) x.length.toNat == some fs[i]!) "wrong bytes"
    expect (owners.live (p.buffer i) == some (.allocation (if i = 2 then 9 else 8) 1))
      "wrong child grant"
  expect (IteratorFrames.registers mem a.outer n).isNone "read past prefix"
  expect (mem (a.base+24*n) == some 0xa5) "unused slot was written"
  let some (after,freed) := release owners background a initialized limits
    | throw (IO.userError "failed retirement")
  expect ((after.live a.base).isNone && (freed a.base).isNone &&
    (freed (a.base + 95)).isNone) "outer backing retained"
  for i in [:3] do
    let start := p.buffer i
    expect (after.live start).isNone "leaked nested backing"
    for j in [:a.reserved i] do
      expect (freed (start+j) == if i < n then none else some 0xa5) "wrong released interval"
  expect (freed 0x14071 == some 0xa5) "changed byte past final allocation"

private def replay : IO Unit := do
  let a := plan p fs
  let .ready owners := reserve (fun _ => true) p fs | throw (IO.userError "valid placement")
  runPrefix owners fs.length
  let .stopped empty q := reserve (fun _ => false) p fs | throw (IO.userError "outer denial")
  expect (q == backing a 0 && (empty.live p.base).isNone) "incorrect initial state"
  for i in [:fs.length] do
    let .stopped prior request := reserve (fun q => q.header.pointer != p.buffer i) p fs
      | throw (IO.userError "ignored nested denial")
    expect (request == child a (fs[i]!,i)) "wrong failure site"
    runPrefix prior i
  for invalid in [{ p with base := p.base+1 },
      { p with buffer := fun i => if i = 0 then p.base + 72 else p.buffer i },
      { p with buffer := fun i => if i = 1 then p.buffer 0 + 1 else p.buffer i },
      { p with buffer := fun _ => 0x1201f },{ p with buffer := fun _ => 2^64 - 8 }] do
    let .stopped _ _ := reserve (fun _ => true) invalid fs
      | throw (IO.userError "invalid allocation accepted")
  IO.println "Mixed placements, four denial sites, five invalid layouts and all prefix drops passed."

#eval replay

end Fastpq.Security.IteratorOwnerReplay
