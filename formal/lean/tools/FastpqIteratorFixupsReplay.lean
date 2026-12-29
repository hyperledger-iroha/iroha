import FastpqIteratorFixups

/-! Run the image checker on the retained arm64 provider, then change one
byte at a time in every checked range. The test includes padding in the
lazy bind stream and both original little-endian pointer addends. -/
open Fastpq.Security.IteratorFixups

private def checkProvider : IO Unit := do
  let some path ← IO.getEnv "FASTPQ_ITERATOR_PROVIDER"
    | throw (IO.userError "set FASTPQ_ITERATOR_PROVIDER to the linked arm64 provider")
  replay path
  let data := (← IO.FS.readBinFile path).data
  let mut count := 0
  for (start,bytes) in Fastpq.Security.IteratorExports.file ++ extra do
    for i in [0:bytes.length] do
      let p := start+i
      let changed := data.set! p (data[p]! ^^^ 1)
      if accepts changed then throw (IO.userError s!"accepted changed byte at {p}")
      count := count + 1
  if accepts (data.push 0) || accepts data.pop then
    throw (IO.userError "accepted changed provider length")
  let outside := data.set! 2100 (data[2100]! ^^^ 1)
  unless accepts outside do throw (IO.userError "unexpected dependency on unrecorded bytes")
  IO.println s!"Refused {count} single-byte mutations and both file length changes."

#eval checkProvider
