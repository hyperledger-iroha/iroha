import FastpqIteratorWire
import FastpqIteratorMemory

/-! Differential replay of both production DTOs. Exercise the length
boundaries, the policy caps and the argument registers at the caller. -/
open Fastpq.Security
open Fastpq.Security.IteratorWire
open Fastpq.Security.Native.Abi (Relation)

private def fixture (n : Nat) : Bundle :=
  let rs := (List.range (n-1)).map fun i => Vector.replicate 32 (2*i+1).toUInt8
  let fs := (List.range n).map fun i =>
    let len := if n = 128 then i+1 else [1,119,120,16375,16376][i]!
    (List.range len).map fun j => (j+3*i).toUInt8
  ⟨rs,fs⟩

private def insist (b : Bool) (msg : String) : IO Unit :=
  unless b do throw (IO.userError msg)

private def compareFrame (path : System.FilePath) (r other : Relation) (name : String)
    (n : Nat) : IO Unit := do
  let tag := s!"{name}-{n}"
  let bs := (← IO.FS.readBinFile (path / s!"{tag}.bin")).data.toList
  let w := fixture n
  let l : Codegen.Segment := ⟨256,262144,20000,5,77,256,77,16,301,5000000⟩
  let p : Limits := ⟨128,bs.length,(w.frames.map List.length).sum,77*n⟩
  insist (bs == encode r w) s!"{tag} changed bytes"
  insist (preflight r p l n bs == some w) s!"{tag} failed to recover bundle"
  insist (decode other bs).isNone "cross-schema decode"
  insist (decode r (bs ++ [0])).isNone "trailing byte"
  insist (decode r (bs.set 31 (bs[31]! ^^^ 1))).isNone "bad CRC"
  insist (preflight r {p with total := p.total-1} l n bs).isNone "short total"
  insist (preflight r {p with queries := p.queries-1} l n bs).isNone "short queries"
  insist (preflight r {p with wire := p.wire-1} l n bs).isNone "short wire"
  insist (preflight r p {l with queries := 76} n bs).isNone "short per-child queries"
  insist (preflight r p l (n+1) bs).isNone "wrong count"
  if n = 2 then
    let bad := encode r {w with roots := [Vector.replicate 32 2]}
    insist (preflight r p l n bad).isNone "bad root marker"
    let empty := encode r {w with frames := [[],[1]]}
    insist (preflight r p l n empty).isNone "empty frame"
  if n ≤ 2 then
    let a : IteratorMemory.Layout := ⟨0x13000,0x14000,n,fun i => 0x20000+i*65536,fun _ => 65536⟩
    let m := IteratorMemory.install (fun _ => none) a w.frames l
    for i in [:n] do
      let some x := IteratorFrames.registers m a.outer i | throw (IO.userError "missing call")
      insist (x.ordinal.toNat == i && x.frame.toNat == a.base+24*i) "wrong ordinal or pointer"
      let some (bytes,limits) := BundleVerify.enter r 0 x m | throw (IO.userError "bad entry")
      insist (some bytes == w.frames[i]? && BundleVerify.limits limits == BundleVerify.limits l &&
        limits.allocation == l.allocation) "entry received different frame or limits"
      let missing : ReturnBytes.Memory := fun k => if k = a.buffer i then none else m k
      insist (BundleVerify.enter r 0 x missing).isNone "hole in payload"
    insist (IteratorFrames.registers m a.outer n).isNone "iterator passed the end"
  IO.println s!"Matched {tag}, {bs.length} bytes."

private def replay : IO Unit := do
  let some path ← IO.getEnv "FASTPQ_ITERATOR_FIXTURES" | throw (IO.userError "expected the fixture directory")
  for n in [1,2,5,128] do
    compareFrame path .effect .transfer "effect" n
    compareFrame path .transfer .effect "axt" n

#eval replay
