import FastpqFundedCharge

/-! The general interval projection on synthetic ordered bases. Each
deduplicated row gets its own one-byte ordinal. Long observations include
the committed prefix and both counters when the next key is refused.
The input file is optional so plain compilation does not run a replay.
FastpqDigest already supplies the root main. -/
namespace Fastpq.Security.IntervalReplay
open FundedIntervals (empty)
open FundedCharge (attempt)

def replay (line : String) : Option String := do
  let cap :: a :: b :: more := line.splitOn " " | none
  let limit ← cap.toNat?
  let keys := if b = "-" && more.isEmpty then [a] else a :: b :: more
  guard (limit < 2^64 && keys.length ≤ 256)
  let bases ← keys.mapM (fun s => do
    let n ← s.toNat?
    guard (n < 2^32)
    return n.toUInt32)
  let mut t := empty
  let mut paths := []
  for base in bases, i in [:bases.length] do
    let key := [i.toUInt8]
    match attempt t key base bases.length limit with
    | .error e =>
      return if more.isEmpty then "none"
        else String.intercalate " " (["stop", toString t.steps, toString e.steps] ++ paths.reverse)
    | .ok next =>
      let p ← next.path key
      guard (next.raw p = some key)
      paths := toString p :: paths
      t := next
  let label := if more.isEmpty then ["some"] else ["ok", toString t.steps]
  return String.intercalate " " (label ++ paths.reverse)

def run : IO Unit := do
  let some file ← IO.getEnv "FASTPQ_INTERVAL_ROWS" | return ()
  let lines ← IO.FS.lines file
  if lines.isEmpty then throw (IO.userError "empty funded interval inputs")
  for line in lines do
    let some answer := replay line | throw (IO.userError "invalid funded interval input")
    IO.println answer

#eval run
end Fastpq.Security.IntervalReplay
