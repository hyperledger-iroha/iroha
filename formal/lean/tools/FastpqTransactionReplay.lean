import Fastpq.Security.TransactionAuth

/-! Offline observation points for the typed Rust fixtures. The digest
functions expose the selected bytes or a fixed marker test pattern. No
keys are decoded and no signatures or transactions can pass this fixture. -/

open Fastpq.Security.TransactionAuth

def probe : Environment where
  encode _ := none
  decode _ := none
  frameSize _ := none
  readU64 _ := none
  depth _ := none
  blake256 _ := Vector.replicate 32 42
  blake384 person preimage := Vector.ofFn fun i =>
    if person = "iroha:acct:id:v1".toUTF8.data.toList then preimage[i.val]?.getD 0 else 255
  decodeEd _ := none
  verifyEd _ _ _ := false
  allowedEd := false
  implementedEd := false
  maxTxBytes := 0
  maxSignatures := 0
  maxInstructions := 0
  maxDepth := 0
  nowNanos := 0
  driftNanos := 500000
  maxTtlMs := 100
  height := 0
  requireHeight := false
  requireSequence := false
  previous _ := none
  seen _ := false
  registered _ := false
  contract _ := false
  multisigState _ := false

def timed (ttl : Option UInt64) : Payload :=
  ⟨none,Vector.replicate 50 0,10,[],ttl,none,[],none,[],none⟩

def main (args : List String) : IO Unit := do
  if args = ["frames"] then
    for n in [1,127,128,255,256,2042,2043,16383,16384] do
      let body := (List.range n).map Nat.toUInt8
      IO.println body
      IO.println (external body)
    return
  IO.println (accountBytes probe ((List.range 32).map Nat.toUInt8))
  IO.println (hash probe []).toList
  for ttl in [none,some 1,some 100,some 101] do
    for now in [9499999,9500000,10000000,11000000,11000001,110000000,110000001] do
      IO.println (time {probe with nowNanos := now} (timed ttl))
  let values : List (Option UInt64) := [none,some 0,some 1,some 2,some 18446744073709551615]
  for required in [false,true] do
    for prev in values do
      for seq in values do
        match sequence required prev seq with
        | none => IO.println "reject"
        | some none => IO.println "retain"
        | some (some n) => IO.println s!"write {n}"
