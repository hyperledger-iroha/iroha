import Fastpq.Security.BlockReader

/-! Kernel reductions for the block reader. The small field fixtures exercise
framing and clock projection only. The digest lookup labels the two distinct
signed inputs. No signature acceptance or cryptographic property is assumed. -/

namespace Fastpq.Security.BlockReader.Tests
open NoritoProof (Bytes)
open SourceAdmission (Entry Hash)
open AuthenticatedExecution (Evidence)
set_option maxRecDepth 8192
set_option maxHeartbeats 1000000

-- Hand-encoded compact frames with a nine-field payload in outer field 1.
def payload (t : UInt8) : Bytes := [0,0,8,t,0,0,0,0,0,0,0,0,0,0,0,0,0]
def wire (t : UInt8) : Bytes := [1,1,33,17] ++ payload t ++ [1,42,1,43]

example : payloadTime (wire 0) = some (payload 0,0) := by decide
example : payloadTime (wire 7) = some (payload 7,7) := by decide
example : (payloadTime ([1,0,17,0,0,8,8,7,6,5,4,3,2,1,0,0,0,0,0,0,0,0])).map Prod.snd =
    some 0x0102030405060708 := by decide
example : (payloadTime ([1,0,17,0,0,8,255,255,255,255,255,255,255,255,0,0,0,0,0,0,0,0])).map
    Prod.snd = some 18446744073709551615 := by decide

-- Version, overlong compact lengths in either layer, wrong clock width,
-- missing fields at both levels and a trailing byte.
example : payloadTime (2 :: (wire 7).tail) = none := by decide
example : payloadTime ([1,129,0] ++ (wire 7).drop 2) = none := by decide
example : payloadTime ([1,0,18,128,0] ++ (payload 7).tail ++ [0,0]) = none := by decide
example : payloadTime [1,0,16,0,0,7,7,0,0,0,0,0,0,0,0,0,0,0,0,0,0] = none := by decide
example : payloadTime ((wire 7).take 23) = none := by decide
example : payloadTime ([1,0,16] ++ (payload 7).take 16 ++ [0,0]) = none := by decide
example : payloadTime (wire 7 ++ [0]) = none := by decide

def tag (n : UInt8) : Hash := Vector.replicate 32 n

/-- Two non-signed carriers surround a reveal. The ordinary transfer at
network position 3 therefore has prepared owner 1. Both frames have 25
versioned bytes and are measured as 40 + 24. -/
def block : Block :=
  ⟨[⟨.other (tag 1),2,40⟩, ⟨.reveal (tag 3) 100 (wire 7),2,40⟩,
    ⟨.other (tag 5),4,50⟩, ⟨.external 200 (wire 9),4,50⟩],
   [(100,some 64),(200,some 64)], [some 100,some 200],
   [(2,some (tag 11)),(4,some (tag 13))]⟩

example : covered block = true := by decide
example : covered {block with owners := [some 200,some 100]} = false := by decide
example : covered {block with owners := [some 100]} = false := by decide
example : covered {block with owners := [some 100,none]} = false := by decide
example : covered {block with gates := [(100,some 64),(200,some 65)]} = false := by decide
example : covered {block with gates := [(100,some 64),(200,none)]} = false := by decide
example : covered {block with gates := [(100,some 64),(201,some 64)]} = false := by decide
example : (decode {block with lanes := [(2,some (tag 11))]}).isNone = true := by decide
example : (decode {block with lanes := [(2,some (tag 11)),(4,none)]}).isNone = true := by decide

example : ([0,1,2,3,4].map (ordinal block)) = [0,0,1,1,2] := by decide
example : block.owners[ordinal block 3]? = some (some 200) := by decide
example : block.gates[ordinal block 3]? = some (200,some 64) := by decide
example : block.owners[3]? = none := by decide
example : (decode block).bind (fun xs => xs[3]?.map Frozen.row) =
    some (.ordinary (wire 9) (payload 9) 9) := by decide
example : (decode block).bind (fun xs => xs[1]?.map Frozen.row) =
    some (.reveal (tag 3) (payload 7) 7) := by decide
example : (decode block).bind (fun xs => xs[4]?.map Frozen.row) = none := by decide

def first : Entry := ⟨tag 1,.executionCall,some (2,tag 11),40⟩
def revealed : Entry := ⟨tag 7,.executionCall,some (2,tag 11),40⟩
def third : Entry := ⟨tag 5,.executionCall,some (4,tag 13),50⟩
def fourth : Entry := ⟨tag 9,.executionCall,some (4,tag 13),50⟩
def extra : Entry := ⟨tag 15,.protocolPurpose,none,40⟩
def inventory := [first,revealed,third,fourth]

/-- Supply every input that binding consumes. Unused fields of the
larger transaction and account models remain universally quantified. -/
def context (o : PaymentOrigin.Context) : Context :=
  ⟨o,fun k => if k = tag 17 then some block else none⟩

def labels : TransactionAuth.Environment :=
  ⟨fun _ => none,fun _ => none,fun _ => none,fun _ => none,fun _ => none,
   fun b => tag (b[8]?.getD 0),fun _ _ => Vector.replicate 48 0,
   fun _ => none,fun _ _ _ => false,false,false,0,0,0,0,0,0,0,0,false,false,
   fun _ => none,fun _ => false,fun _ => false,fun _ => false,fun _ => false⟩

def evidence (d : Evidence) (xs : List Entry) (key : UInt8 := 17) : Evidence :=
  { d with
    block := {d.block with hash := tag key}
    archive := {d.archive with inventory := xs}
    env := labels }

variable (o : PaymentOrigin.Context) (d : Evidence)

-- Compute the common prefix once in the kernel. The expected entries above
-- were written independently of the executable projection.
theorem fixture (xs : List Entry) :
    binding (context o) (evidence d xs) =
      (decide (xs.take 4 = inventory) && PaymentOrigin.distinct (xs.map Entry.hash)) := by
  have mapped : (decode block).map (List.map (entry labels)) = some inventory := by decide +kernel
  obtain ⟨rows,read,same⟩ := Option.map_eq_some_iff.mp mapped
  have len : rows.length = 4 := (List.length_map (f := entry labels) (as := rows)).symm.trans
    (congrArg List.length same)
  simp only [binding,context,evidence,↓reduceIte,Option.bind_some,read,Option.any_some,same,len]

example : binding (context o) (evidence d inventory) = true := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d (inventory ++ [extra])) = true := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d inventory 19) = false := by rfl
example : binding (context o) (evidence d (inventory.take 3)) = false := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d [first,third,revealed,fourth]) = false := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d (inventory ++ [extra,first])) = false := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d (inventory ++ [extra,extra])) = false := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d (inventory.set 1 {revealed with hash := tag 3})) =
    false := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d (inventory.set 3 {fourth with route := some (4,tag 11)})) =
    false := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d (inventory.set 3 {fourth with dataSpace := 40})) =
    false := by rw [fixture]; decide +kernel
example : binding (context o) (evidence d (inventory.set 3 {fourth with kind := .protocolPurpose})) =
    false := by rw [fixture]; decide +kernel

example : Bound (context o) (evidence d inventory) := by
  rw [← binding_iff,fixture]
  decide +kernel

example : ¬ Bound (context o) (evidence d (inventory ++ [fourth])) := by
  rw [← binding_iff,fixture]
  decide +kernel

-- One lookup for all keys: an external carrier shares the key of its signed row,
-- a reveal adds its outer key, and a row without a signed place is looked up alone.
def carriers : List Row :=
  [.other (tag 1),.reveal (tag 3) (tag 7),.other (tag 5),.external (tag 9)]

example : place carriers [0,1] [tag 7,tag 9] =
    ([2,3,4,1],[tag 7,tag 9,tag 1,tag 3,tag 5]) := by decide +kernel
example : place [.external (tag 9)] [] [] = ([0],[tag 9]) := by decide +kernel
example : batched (fun keys => keys.map fun k => if k = tag 9 then some 4 else none) carriers =
    ([some none,some (some 4)],[some none,some none,some none,some (some 4)]) := by decide +kernel
-- An answer list that lost its last key leaves a place without an answer.
example : (batched (fun keys => keys.dropLast.map fun _ => none) carriers).2 =
    [some none,some none,none,some none] := by decide +kernel

-- The newest run decides, then the cut below the tip, then the keys of the tip.
def runs : List (List (Hash × UInt64)) := [[(tag 1,2),(tag 2,3)],[(tag 2,1),(tag 4,1)]]
example : atCut ⟨4,[tag 1]⟩ runs (tag 1) = some 4 := by decide +kernel
example : atCut ⟨4,[tag 1]⟩ runs (tag 2) = some 3 := by decide +kernel
example : atCut ⟨4,[tag 1]⟩ runs (tag 4) = some 1 := by decide +kernel
example : atCut ⟨3,[tag 1]⟩ runs (tag 2) = none := by decide +kernel
example : atCut ⟨4,[tag 1]⟩ runs (tag 5) = none := by decide +kernel

end Fastpq.Security.BlockReader.Tests
