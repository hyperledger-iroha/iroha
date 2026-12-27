import FastpqLocalLayout

/-! Compare the destructor inputs with the compiled serial constructors.
Arc::weak_count reports explicit weak references only. -/
open Fastpq.Security
open LocalLayout (blocks)

#eval show IO Unit from do
  let [p,s,q,a,b,_] := LocalRecords.locals blocks 17 | throw (IO.userError "local records")
  let some strong := LocalRecords.counts blocks 17 0 | throw (IO.userError "strong")
  let some weak := LocalRecords.counts blocks 17 8 | throw (IO.userError "weak")
  let width := ReturnCleanup.arcSlot - (BodyArguments.boundSP + 0x360)
  let xs := [p.header.length,p.header.capacity,p.stride,s.header.length,s.stride,
    q.header.length,q.header.capacity,q.stride,a.header.length,a.header.capacity,a.stride,
    b.bytes,strong,weak-1,width,LocalRecords.phase]
  IO.println (String.intercalate " " (xs.map toString))
