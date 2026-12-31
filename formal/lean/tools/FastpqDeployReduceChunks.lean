import FastpqDeployReduceCode

/-! Run the eight-limb helper's generated block graph with the same
chunk interpreter as the four-limb scalar gate. Each successful round
replaces the first unfilled word and advances both iterators. -/
namespace Fastpq.Security.DeployReduce
open NoritoProof (Bytes)
open DeployScalar.Chunk (Zip run transmute transmute_eq)

namespace Chunk

theorem round (fuel i : Nat) (out : List UInt64) (bs : Bytes)
    (slot : i < 8) (count : out.length = 8) (wide : 8 ≤ bs.length) :
    run chunkCode (fuel+7) 3 out (.ready ⟨i,8,8,bs⟩) =
    run chunkCode fuel 3 (out.set i (DecoderRefinement.little (bs.take 8)).toUInt64)
      (.ready ⟨i+1,8,8,bs.drop 8⟩) := by
  have next : (Zip.mk i 8 8 bs).advance =
      (⟨i+1,8,8,bs.drop 8⟩,some (i,bs.take 8)) := by
    simp [Zip.advance,slot,wide]
  have size : (bs.take 8).length = 8 := by rw [List.length_take,Nat.min_eq_left wide]
  change run chunkCode (fuel+6) 9 out (.option (Zip.mk i 8 8 bs).advance) = _
  rw [next]
  let z : Zip := ⟨i+1,8,8,bs.drop 8⟩
  change run chunkCode (fuel+4) (if (bs.take 8).length = 8 then 10 else 11) out
    (.slice z i (bs.take 8)) = _
  simp only [size,↓reduceIte]
  change (if (bs.take 8).length = 8 ∧ 8 = (8 : Nat) then
    run chunkCode (fuel+3) 12 out (.result z i (.ok (bs.take 8))) else none) = _
  simp only [size,and_self,↓reduceIte]
  change (if (bs.take 8).length = 8 ∧ i < 8 ∧ 8 = out.length then
    run chunkCode (fuel+1) 8 out (.word z i (transmute (bs.take 8))) else none) = _
  simp only [size,count,slot,true_and,↓reduceIte,transmute_eq]
  change (if i < out.length then
    run chunkCode fuel 3 (out.set i (DecoderRefinement.little (bs.take 8)).toUInt64)
      (.ready z) else none) = _
  simp only [count,slot,↓reduceIte,z]

/-- Any already written prefix survives the remaining loop and exit. -/
theorem remaining (n : Nat) (done : List UInt64) (bs : Bytes)
    (count : done.length+n = 8) (size : bs.length = 8*n) :
    run chunkCode (7*n+3) 3 (done ++ List.replicate n 0) (.ready ⟨done.length,8,8,bs⟩) =
      some (done ++ ScalarWords.load n bs) := by
  induction n generalizing done bs with
  | zero =>
    rw [Nat.add_zero] at count
    rw [count,List.replicate_zero,ScalarWords.load]
    rfl
  | succ n ih =>
    let w := (DecoderRefinement.little (bs.take 8)).toUInt64
    have rest := ih (done ++ [w]) (bs.drop 8)
      (by simp only [List.length_append,List.length_cons,List.length_nil]; omega)
      (by rw [List.length_drop]; omega)
    simp only [List.length_append,List.length_cons,List.length_nil,List.append_assoc,
      List.cons_append,List.nil_append] at rest
    rw [show 7*(n+1)+3 = 7*n+3+7 by omega,
      round _ _ _ _ (by omega) (by rw [List.length_append,List.length_replicate]; exact count)
        (by omega),
      List.set_append_right _ _ (Nat.le_refl _),Nat.sub_self,List.replicate_succ,
      List.set_cons_zero,ScalarWords.load]
    exact rest

end Chunk

/-- Three setup blocks, eight seven-block iterations and three exit blocks. -/
def chunks (bs : Bytes) : Option (List UInt64) :=
  if bs.length = chunkBytes then run chunkCode 62 0 [] (.input bs) else none

theorem chunks_eq (bs : Bytes) (size : bs.length = 64) :
    chunks bs = some (ScalarWords.load 8 bs) := by
  simp only [chunks,show bs.length = chunkBytes from size,↓reduceIte]
  exact Chunk.remaining 8 [] bs rfl size

#print axioms Chunk.round
#print axioms Chunk.remaining
#print axioms chunks_eq
end Fastpq.Security.DeployReduce
