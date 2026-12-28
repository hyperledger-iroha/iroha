import FastpqTapeInput

/-! Read only the typed inputs emitted by FastpqTapeOracle. Recreate both
orders, the normalized entries, the reverse dictionary and the two hashes
of each row. The Rust results are compared outside the interpreter. -/
namespace Fastpq.Security.TapeReplay
open FundedTape
open PaymentDigest (hex)
open FundedKey (Port)
open DecoderRefinement (writeLE)

def run : IO Unit := do
  let t ← TapeInput.load
  let some fixture ← IO.getEnv "FASTPQ_TAPE_CASE" | throw (IO.userError "missing tape name")
  if fixture = "core" then
    let some first := t[0]? | throw (IO.userError "empty capture")
    let .transfer _ left _ _ _ := first.op | throw (IO.userError "first effect is not a transfer")
    unless t.all (fun e => e.authority == FundedAuthority.digest left.account) do
      throw (IO.userError "unexpected Core fixture authority")
  let ks := keys t
  let lim : Limits := ⟨ks.length,4*ks.length⟩
  let some o := FundedDecimal.prepare t lim | throw (IO.userError "invalid execution effects")
  let some _ := FundedHistory.chronology (FundedTrace.trace o)
    | throw (IO.userError "invalid chronology")
  let some states := ScaleCursor.run ((ScaleAssets.arrange t).map Effect.item)
    | throw (IO.userError "scale cursor refused")
  for e in t do
    let name := FundedKey.name e.asset
    let some (.ok i) := ScaleSearch.run ScaleAssets.compareName states name
      | throw (IO.userError "missing asset")
    unless states[i]? == some (name,common t e.asset) do
      throw (IO.userError "asset scale disagrees")
  let first := FundedSort.arrange ks (fun _ => 0)
  let second := FundedSort.arrange ks (rank t)
  let some ranks := FundedRanks.run first lim.maxKeys | throw (IO.userError "rank refused")
  for ((index,key),pos) in second.zipIdx do
    let ord := index / 2
    let leg := index % 2
    let some e := o.rows[ord]? | throw (IO.userError "missing entry")
    let row := if leg = 0 then e.first else e.second
    let some k := ranks.index index | throw (IO.userError "missing rank")
    unless FundedRows.resolve ranks second o.table.path index == some (key,row.path.toNat) &&
      o.table.raw row.path.toNat == some key && row.before.scale == row.afterValue.scale do
      throw (IO.userError "row lookup disagrees")
    let leaf := fun q => hex ((List.ofFn (FundedDictionary.commitment o.table row.path q)).flatMap
      fun w => writeLE 4 w.toNat)
    IO.println (String.intercalate "\t" [toString ord,toString leg,toString pos,toString k,
      hex key,toString (FundedLeaf.base key),toString row.path,toString row.before.scale.val,
      toString (QuantityWords.units row.before),toString (QuantityWords.units row.afterValue),
      leaf row.before,leaf row.afterValue])

#guard !FundedBinding.canonical ⟨10,1⟩
#guard !FundedBinding.canonical ⟨0,28⟩
#guard FundedBinding.canonical ⟨0,0⟩
#guard !FundedBinding.live ((Vector.replicate 32 0).set 31 1)
#guard !FundedBinding.live (Vector.replicate 32 2)
#guard FundedBinding.live ((Vector.replicate 32 0).set 31 3)

#eval run
end Fastpq.Security.TapeReplay
