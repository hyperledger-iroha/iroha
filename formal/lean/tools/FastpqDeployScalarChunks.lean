import FastpqDeployScalarCode

/-! The 13 blocks of little_endian_to_u64x4. The interpreter projects
immutable slice views to their bytes and tracks the live iterator, option,
conversion result, pending write and initialized output across edges. -/
namespace Fastpq.Security.DeployScalar
open NoritoProof (Bytes)
open DeployMir (TryFromSliceError)
namespace Chunk

structure Zip where
  index : Nat
  stop : Nat
  width : Nat
  rest : Bytes

/-- Range.zip(ChunksExact) yields no partial final chunk. -/
def Zip.advance (z : Zip) : Zip × Option (Nat × Bytes) :=
  if z.index < z.stop ∧ z.width ≤ z.rest.length then
    ({z with index := z.index+1, rest := z.rest.drop z.width},
      some (z.index,z.rest.take z.width))
  else (z,none)

/-- Live values in addition to the output array. In particular, the
Some payload cannot be used until the discriminant switch executes. -/
inductive Phase where
  | input (bs : Bytes)
  | exactChunks (width : Nat) (bs : Bytes)
  | zipped (z : Zip)
  | ready (z : Zip)
  | option (value : Zip × Option (Nat × Bytes))
  | selected (z : Zip) (item : Option (Nat × Bytes))
  | slice (z : Zip) (i : Nat) (bs : Bytes)
  | result (z : Zip) (i : Nat) (r : Except TryFromSliceError Bytes)
  | array (z : Zip) (i : Nat) (bs : Bytes)
  | word (z : Zip) (i : Nat) (w : UInt64)

/-- The target's native byte order is little-endian. The cast and
successful unwrap produce exactly eight bytes before this operation. -/
def transmute (bs : Bytes) : UInt64 :=
  (bs.foldr (fun (b : UInt8) acc => b.toNat + 256 * acc) 0).toUInt64

/-- One fuel unit per MIR block. Invalid edges, failed unwraps, invalid
bounds and exhausted fuel have no normal return. -/
def run (code : List ChunkOp) : Nat → Nat → List UInt64 → Phase → Option (List UInt64)
  | 0,_,_,_ => none
  | fuel+1,pc,out,phase =>
    match code[pc]?, phase with
    | some (.init value count width n), .input bs =>
      if width = 0 then none else
        run code fuel n (List.replicate count value.toUInt64) (.exactChunks width bs)
    | some (.zip lo hi n), .exactChunks width bs =>
      run code fuel n out (.zipped ⟨lo,hi,width,bs⟩)
    | some (.enter n), .zipped z => run code fuel n out (.ready z)
    | some (.advance n), .ready z => run code fuel n out (.option z.advance)
    | some (.discr no absent yes present alt), .option (z,item) =>
      let tag := item.isSome.toNat
      let next := if tag = no then absent else if tag = yes then present else alt
      run code fuel next out (.selected z item)
    | some .impossible, _ => none
    | some .done, .selected _ none => some out
    | some (.size width yes no), .selected z (some (i,bs)) =>
      run code fuel (if bs.length = width then yes else no) out (.slice z i bs)
    | some (.copyArray len n), .slice z i bs =>
      if bs.length = len ∧ len = 8 then
        run code fuel n out (.result z i (.ok bs))
      else none
    | some (.fail n), .slice z i _ => run code fuel n out (.result z i (.error .wrongLength))
    | some (.unwrap n), .result z i (.ok bs) => run code fuel n out (.array z i bs)
    | some (.unwrap _), .result _ _ (.error _) => none
    | some (.transmute bound len n), .array z i bs =>
      if bs.length = 8 ∧ i < bound ∧ len = out.length then
        run code fuel n out (.word z i (transmute bs))
      else none
    | some (.store n), .word z i w =>
      if i < out.length then run code fuel n (out.set i w) (.ready z) else none
    | _,_ => none

theorem transmute_eq (bs : Bytes) : transmute bs = (DecoderRefinement.little bs).toUInt64 := by
  unfold transmute
  apply congrArg Nat.toUInt64
  induction bs with
  | nil => rfl
  | cons b bs ih => rw [List.foldr_cons,ih,DecoderRefinement.little]

theorem round (fuel i : Nat) (out : List UInt64) (bs : Bytes)
    (slot : i < 4) (count : out.length = 4) (wide : 8 ≤ bs.length) :
    run chunkCode (fuel+7) 3 out (.ready ⟨i,4,8,bs⟩) =
    run chunkCode fuel 3 (out.set i (DecoderRefinement.little (bs.take 8)).toUInt64)
      (.ready ⟨i+1,4,8,bs.drop 8⟩) := by
  have next : (Zip.mk i 4 8 bs).advance =
      (⟨i+1,4,8,bs.drop 8⟩,some (i,bs.take 8)) := by
    simp [Zip.advance,slot,wide]
  have size : (bs.take 8).length = 8 := by rw [List.length_take,Nat.min_eq_left wide]
  change run chunkCode (fuel+6) 9 out (.option (Zip.mk i 4 8 bs).advance) = _
  rw [next]
  let z : Zip := ⟨i+1,4,8,bs.drop 8⟩
  change run chunkCode (fuel+4) (if (bs.take 8).length = 8 then 10 else 11) out
    (.slice z i (bs.take 8)) = _
  simp only [size,↓reduceIte]
  change (if (bs.take 8).length = 8 ∧ 8 = (8 : Nat) then
    run chunkCode (fuel+3) 12 out (.result z i (.ok (bs.take 8))) else none) = _
  simp only [size, and_self,↓reduceIte]
  change (if (bs.take 8).length = 8 ∧ i < 4 ∧ 4 = out.length then
    run chunkCode (fuel+1) 8 out (.word z i (transmute (bs.take 8))) else none) = _
  simp only [size,count,slot,true_and,↓reduceIte,transmute_eq]
  change (if i < out.length then
    run chunkCode fuel 3 (out.set i (DecoderRefinement.little (bs.take 8)).toUInt64)
      (.ready z) else none) = _
  simp only [count,slot,↓reduceIte,z]

end Chunk

/-- Three setup blocks, four seven-block iterations and three exit blocks. -/
def chunks (bs : Bytes) : Option (List UInt64) :=
  if bs.length = chunkBytes then Chunk.run chunkCode 34 0 [] (.input bs) else none

theorem chunks_eq (bs : Bytes) (size : bs.length = 32) :
    chunks bs = some (ScalarWords.load 4 bs) := by
  simp only [chunks,show bs.length = chunkBytes from size,↓reduceIte]
  change Chunk.run chunkCode (24+7) 3 [0,0,0,0] (.ready ⟨0,4,8,bs⟩) = _
  rw [Chunk.round 24 0 _ _ (by decide) rfl (by omega)]
  rw [Chunk.round 17 1 _ _ (by decide) rfl (by rw [List.length_drop]; omega)]
  rw [Chunk.round 10 2 _ _ (by decide) rfl (by simp only [List.length_drop]; omega)]
  rw [Chunk.round 3 3 _ _ (by decide) rfl (by simp only [List.length_drop]; omega)]
  rfl

#print axioms Chunk.transmute_eq
#print axioms Chunk.round
#print axioms chunks_eq
end Fastpq.Security.DeployScalar
