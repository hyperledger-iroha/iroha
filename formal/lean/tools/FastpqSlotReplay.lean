import FastpqFundedCell

/-! The 64-bit arena replay for `FastpqFundedPaths.rs --slots`.
Each seed gives eight operations, least significant bit first. A set bit
releases the newest live index when one exists. All other steps acquire a
fresh or recycled slot. Print every initialized interval in physical order,
including links in released slots and all 25 initialized field bytes. -/
namespace Fastpq.Security.SlotReplay
open FundedArena

def run : IO Unit := do
  for seed in [0:256] do
    let .ready empty 0 := reserve 1 1 8 256 (some 4096)
      | throw (IO.userError "unexpected arena reservation failure")
    let mut a := empty
    let mut live : List Nat := []
    for step in [0:8] do
      if live.isEmpty || (seed / 2^step) % 2 == 0 then
        let some (i,b) := acquire a step.toUInt32 (step + 11).toUInt32
          | throw (IO.userError "unexpected arena slot refusal")
        if live.contains i then throw (IO.userError "acquired a live slot")
        a := b
        live := i :: live
      else
        let i :: rest := live | throw (IO.userError "empty release")
        a := release a i
        live := rest
      unless a.live == live.length && a.backing == empty.backing do
        throw (IO.userError "slot count or backing changed unexpectedly")
      let mut xs := [seed,step,a.free]
      for n in a.nodes do
        xs := xs ++ [n.start.toNat,n.stop.toNat,n.left,n.right,n.height.toNat]
        let bytes := (List.range 25).map fun k => (FundedCell.byte n k).toNat
        let loaded := FundedCell.decode (fun k => (bytes[k]?.getD 0).toUInt8)
        if loaded != n then throw (IO.userError "slot byte reconstruction failed")
        xs := xs ++ bytes
      IO.println (String.intercalate " " ((xs ++ [a.live]).map toString))

#eval run
end Fastpq.Security.SlotReplay
