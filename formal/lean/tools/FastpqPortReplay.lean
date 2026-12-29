import FastpqFundedRows

/-! Recompute the 20 typed transfers in FastpqPortOracle.rs. No Rust output
is input to this replay. FastpqDigest already defines a stdin main, so use
`lean --run FastpqPortReplay.lean </dev/null` or elaborate the file directly. -/
namespace Fastpq.Security.PortReplay
open FundedStatement (Census Input)
open PaymentDigest (hex)
open DecoderRefinement (writeLE)

def balance (n owner : UInt8) (s : Option UInt64) : GrantLookup.Key :=
  let a := ((Vector.replicate 50 owner).set 0 4).set 1 1
  let d := ((Vector.replicate 16 n).set 6 64).set 8 128
  ⟨a,d,s⟩

/-- In the high-balance cases a fractional credit sets the common scale.
The sender transfers one whole unit from a balance of 2^511 - 1. -/
def values (n : UInt8) (scale : Fin 29) : List Nat :=
  if n = 0 then [13,12,12,13]
  else if scale.val = 0 then [1,0,0,1]
  else
    let one := 10 ^ scale.val
    [(2^511 - 1)*one,(2^511 - 2)*one,1,1+one]

/-- The operation order swaps occurrences of two different repeated keys.
The count limit is checked on runs, not on the number of original rows. -/
private def repeats : Bool := Id.run do
  let tape : List NoritoProof.Bytes := [[3],[1],[3],[1],[2],[3]]
  let first := FundedSort.arrange tape (fun _ => 0)
  let second := FundedSort.arrange tape (fun i => ([3,2,3,0,1,0][i]?).getD 255)
  let some s := FundedRanks.run first 3 | return false
  return first.map Prod.fst == [1,3,4,0,2,5] &&
    second.map Prod.fst == [3,1,4,5,0,2] &&
    FundedRows.table second == [[1],[2],[3]] && s.count == 3 &&
    (List.range 6).map s.index == [some 2,some 0,some 2,some 0,some 1,some 2] &&
    (FundedRanks.run first 2).isNone

#guard repeats

def run : IO Unit := do
  for (n,s) in ([(0,0),(1,0),(7,8),(137,17),(255,28)] : List (UInt8 × Fin 29)) do
    let spaces : List (Option UInt64) := [none,some 0,some 7,some 0xffffffffffffffff]
    for (space,pos) in spaces.zipIdx do
      let a := balance n n space
      let b := balance n (if n == 0 then n else ~~~n) space
      let token := ((Vector.replicate 32 n).set 0 7).set 31 (n ||| 1)
      let c : Census := ⟨token,[],s,2,8⟩
      let [oldA,newA,oldB,newB] := values n s | throw (IO.userError "missing quantity")
      let factor := FundedUnits.factor s
      let input : Input := ⟨a,b,(oldA-newA)*factor,oldA*factor,newA*factor,oldB*factor,newB*factor⟩
      let some o := FundedStatement.prepare c input | throw (IO.userError "unexpected preparation refusal")
      -- A transfer has operation rank zero. Ties use the original leg.
      let tape := FundedStatement.keys c input
      let order := FundedSort.arrange tape (fun _ => 0)
      let some ranks := FundedRanks.run order c.maxKeys
        | throw (IO.userError "unexpected key count refusal")
      let sorted := FundedSort.arrange tape (fun _ => 0)
      let entry := o.entry
      unless EffectExecution.check entry do throw (IO.userError "unexpected arithmetic refusal")
      let quantities := [entry.first.before,entry.first.afterValue,entry.second.before,entry.second.afterValue]
      for (q,i) in quantities.zipIdx do
        let path := if i < 2 then entry.first.path else entry.second.path
        let some key := o.table.raw path.toNat | throw (IO.userError "unassigned path")
        unless key == PortKey.encode token (if i < 2 then a else b) do
          throw (IO.userError "wrong port")
        let leg := i / 2
        let some index := ranks.index leg | throw (IO.userError "missing key index")
        let some rowPos := sorted.findIdx? (fun row => row.1 == leg)
          | throw (IO.userError "missing sorted leg")
        unless FundedRows.resolve ranks sorted o.table.path leg == some (key,path.toNat) do
          throw (IO.userError "row index resolved to the wrong path")
        let kh := FundedLeaf.key key
        let vh := FundedLeaf.value q
        let leaf := (List.ofFn (FundedDictionary.commitment o.table path q)).flatMap fun w => writeLE 4 w.toNat
        IO.println (String.intercalate "\t" [
          toString n,toString pos,toString (i/2),toString (i%2),hex key,hex (FundedLeaf.quantity q),
          hex kh.toList,hex vh.toList,toString (FundedLeaf.base key),toString path,hex leaf,
          toString index,toString rowPos])

#eval run
end Fastpq.Security.PortReplay
