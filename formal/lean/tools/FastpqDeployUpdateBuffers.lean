import FastpqDeployArgsTypes

/-! Read the entire SHA-512 context at the address supplied by the caller.
A short copy updates the pending input and cursor while the chaining
state and full-block count remain unchanged. -/
namespace Fastpq.Security.DeployUpdate
open WideStack (Stack get)
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 24000
set_option maxHeartbeats 700000

def buf (raw : Bytes) := raw ++ List.replicate (128-raw.length) 0

def read (d : Stack) (ctx : Nat) : ContextUpdate.Memory :=
  ⟨get d ctx 64,get d (ctx+64) 128,little (get d (ctx+192) 8),
   (little (get d (ctx+200) 8)).toUInt64⟩

private theorem appendChunk (raw chunk : Bytes) (size : chunk.length = 32) :
    ContextPad.put (buf raw) raw.length 32 chunk = buf (raw ++ chunk) := by
  unfold ContextPad.put buf
  rw [List.take_left,← List.drop_drop,List.drop_left,List.drop_replicate,
    List.length_append,size,Nat.sub_sub]

private theorem unchanged {d t : Stack} {p n : Nat} (h : ImportMemory.Outside d t p n)
    (q k : Nat) (sep : q+k ≤ p ∨ p+n ≤ q) : get t q k = get d q k := by
  apply List.map_congr_left
  intro i mem
  have := List.mem_range.mp mem
  exact h _ (by omega)

theorem copied {d : Stack} {ctx ptr : Nat} {raw chunk iv : Bytes} {count : UInt64}
    (h : read d ctx = ⟨iv,buf raw,raw.length,count⟩) (hsrc : get d ptr 32 = chunk)
    (pos : raw.length ≤ 64) (sep : ptr+32 ≤ ctx ∨ ctx+208 ≤ ptr) :
    read (WideStack.put (ImportMemory.copy d (ctx+64+raw.length) ptr 32)
      (ctx+192) (writeLE 8 (raw.length+32))) ctx =
        ⟨iv,buf (raw++chunk),(raw++chunk).length,count⟩ := by
  have width : chunk.length = 32 := by rw [← hsrc]; simp [WideStack.get]
  simp only [read,ContextUpdate.Memory.mk.injEq] at h
  let t := ImportMemory.copy d (ctx+64+raw.length) ptr 32
  have kept : ImportMemory.Outside d t (ctx+64+raw.length) 32 := ImportMemory.outside _ _ _ _
  have written : ImportMemory.read t (ctx+64+raw.length) 32 = chunk :=
    (ImportMemory.copied d (ctx+64+raw.length) ptr 32 (by omega)).trans hsrc
  have data : get t (ctx+64) 128 = buf (raw++chunk) :=
    (ImportMemory.patch d t (ctx+64) raw.length 32 (buf raw) chunk
      (by omega) h.2.1 written kept).trans (appendChunk raw chunk width)
  have writtenSize := CompactFields.width 8 (raw.length+32)
  have cursor : little (writeLE 8 (raw.length+32)) = raw.length+32 :=
    CompactFields.little_write 8 _ (by omega)
  unfold read
  rw [AffineFrame.apart _ ctx 64 _ _ (.inl (by omega)),
    AffineFrame.apart _ (ctx+64) 128 _ _ (.inl (by omega)),
    AffineFrame.read _ _ _ _ writtenSize,
    AffineFrame.apart _ (ctx+200) 8 _ _ (.inr (by omega)),
    unchanged kept ctx 64 (.inl (by omega)),unchanged kept (ctx+200) 8 (.inr (by omega)),
    data,h.1,h.2.2.2,cursor,List.length_append,width]

private theorem staged (d localStack : Stack) (ctx off n : Nat) (fit : off+n ≤ 208) :
    get (WideStack.put d ctx (get localStack 96 208)) (ctx+off) n =
      get localStack (96+off) n := by
  apply List.map_congr_left
  intro i mem
  have := List.mem_range.mp mem
  have lt : ctx+off+i-ctx < (get localStack 96 208).length := by
    simp only [WideStack.get,List.length_map,List.length_range]
    omega
  rw [WideStack.put]
  split
  case isFalse => omega
  rw [List.getElem?_eq_getElem lt,Option.getD_some]
  simp only [WideStack.get,List.getElem_map,List.getElem_range]
  congr 1
  omega

theorem initialized (d localStack : Stack) (ctx : Nat) :
    read (WideStack.put d ctx (get (ContextFrame.initial localStack) 96 208)) ctx =
      ⟨ChallengeLink.ivBytes.map Nat.toUInt8,buf [],0,0⟩ := by
  have start := staged d (ContextFrame.initial localStack) ctx
  unfold read
  have first := start 0 64 (by decide)
  rw [Nat.add_zero,Nat.add_zero] at first
  rw [first,start 64 128 (by decide),
    start 192 8 (by decide),start 200 8 (by decide)]
  obtain ⟨iv,data,_⟩ := ContextFrame.empty localStack
  rw [iv,show 96+64 = 160 by rfl,data]
  rfl

#print axioms copied
#print axioms initialized
end Fastpq.Security.DeployUpdate
