import FastpqDeployPostSigned

/-! Reload the verifier's SHA-512 context at each update. The returned
buffer, byte cursor and block count are written to the frame before
the next invocation. No expected cursor is supplied to the runner. -/
namespace Fastpq.Security.DeployCaller
open NoritoProof (Bytes)
open WideStack (Stack get put outside)
open AffineFrame (read apart)
open DecoderRefinement (little writeLE)
open ContextFrame (initial update)
open ContextUpdate (Memory invoke text)
set_option maxRecDepth 20000
set_option maxHeartbeats 900000

private def context (s : Stack) : Memory :=
  ⟨get s 96 64,get s 160 128,little (get s 288 8),(little (get s 296 8)).toUInt64⟩

private def push (s : Stack) (chunk : Bytes) : Option Stack :=
  (invoke text (context s) chunk {} (fun _ => {})).map fun receipt =>
    let m := receipt.mem
    put (update s m.buf m.used) 296 (writeLE 8 m.count.toNat)

def updates (m : Stack) (r k msg : Bytes) : Option Stack := do
  let first ← push m r
  let second ← push first k
  push second msg

def «prefix» (s : Stack) (r k msg : Bytes) : Option Stack :=
  updates (initial s) r k msg

private def buffer (raw : Bytes) := raw ++ List.replicate (128-raw.length) 0

private def frame (s : Stack) (raw : Bytes) :=
  update (initial s) (buffer raw) raw.length

private theorem size {raw : Bytes} (n : raw.length ≤ 128) : (buffer raw).length = 128 := by
  simp only [buffer,List.length_append,List.length_replicate]
  omega

private theorem unchanged (s : Stack) (p n : Nat) (bs : Bytes) (h : get s p n = bs) :
    put s p bs = s := by
  rw [← h,ContextFrame.vector_store]
  funext i
  rw [ContextFrame.move_at]
  split
  · congr 1; omega
  · rfl

private theorem empty (s : Stack) : frame s [] = initial s := by
  have a : get (initial s) 160 128 = buffer [] := (ContextFrame.empty s).2.1
  have b : get (initial s) 288 8 = writeLE 8 0 := rfl
  rw [frame,update,unchanged _ _ _ _ a,List.length_nil,unchanged _ _ _ _ b]

private theorem high (s : Stack) (buf : Bytes) (n : Nat) (len : buf.length = 128) :
    get (update (initial s) buf n) 296 8 = writeLE 8 0 := by
  rw [update,apart _ _ _ _ _ (.inr (by rw [CompactFields.width];decide)),
    apart _ _ _ _ _ (.inr (by omega))]
  rfl

private theorem load (s : Stack) (raw : Bytes) (n : raw.length ≤ 128) :
    context (frame s raw) =
      ⟨ChallengeLink.ivBytes.map Nat.toUInt8,buffer raw,raw.length,0⟩ := by
  have top := high s _ raw.length (size n)
  rw [context,frame,top,update,
    apart _ 96 64 _ _ (.inl (by decide)),apart _ 96 64 _ _ (.inl (by decide)),
    (ContextFrame.empty s).1,apart _ 160 128 _ _ (.inl (by decide)),
    read _ _ _ _ (size n),read _ _ _ _ (CompactFields.width 8 raw.length),
    CompactFields.little_write _ _ (by omega)]
  rfl

private theorem inside (s t : Stack) (p i : Nat) (bs : Bytes) (bounds : p ≤ i ∧ i < p+bs.length) :
    put s p bs i = put t p bs i := by
  simp only [put,bounds.1,↓reduceIte,List.getElem?_eq_getElem (show i-p < bs.length by omega),
    Option.getD_some]

private theorem latest (s : Stack) (old new : Bytes) (n k : Nat)
    (a : old.length = 128) (b : new.length = 128) :
    update (update s old n) new k = update s new k := by
  funext i
  unfold update
  by_cases used : 288 ≤ i ∧ i < 296
  · exact inside _ _ _ _ _ (by rw [CompactFields.width];omega)
  rw [outside _ _ _ _ (by rw [CompactFields.width];omega),
    outside (put s 160 new) _ _ _ (by rw [CompactFields.width];omega)]
  by_cases buf : 160 ≤ i ∧ i < 288
  · exact inside _ _ _ _ _ (by omega)
  rw [outside _ _ _ _ (by omega),outside _ _ _ _ (by rw [CompactFields.width];omega),
    outside _ _ _ _ (by omega),outside _ _ _ _ (by omega)]

private theorem next (s : Stack) (raw chunk : Bytes)
    (pos : raw.length = 0 ∨ raw.length = 32 ∨ raw.length = 64) (width : chunk.length = 32) :
    push (frame s raw) chunk = some (frame s (raw ++ chunk)) := by
  have old : (buffer raw).length = 128 := size (by omega)
  have new : (buffer (raw ++ chunk)).length = 128 :=
    size (by rw [List.length_append];omega)
  have left : (buffer raw).take raw.length = raw := by simp [buffer]
  have right : (buffer raw).drop (raw.length+32) =
      List.replicate (128-(raw ++ chunk).length) 0 := by
    unfold buffer
    rw [← List.drop_drop,List.drop_left]
    simp [width]
    omega
  have buf : (buffer raw).take raw.length ++ chunk ++ (buffer raw).drop (raw.length+32) =
      buffer (raw ++ chunk) := by rw [left,right]; rfl
  rw [push,load _ _ (by omega),ContextUpdate.invoke_eq _ _ _ _ _ _ _ (by rfl) old pos width,
    Option.map_some]
  change some (put (update (frame s raw) _ (raw.length+32)) 296 (writeLE 8 0)) = _
  rw [buf,frame,frame,latest _ _ _ _ _ old new,
    unchanged _ _ _ _ (high s _ _ new),List.length_append,width]

theorem prefix_eq (s : Stack) (r k msg : Bytes) (hr : r.length = 32)
    (hk : k.length = 32) (hm : msg.length = 32) :
    «prefix» s r k msg =
      some (update (initial s) ((r ++ k ++ msg) ++ List.replicate 32 0) 96) := by
  have first := next s [] r (.inl rfl) hr
  rw [empty,List.nil_append] at first
  have second := next s r k (.inr (.inl hr)) hk
  have third := next s (r ++ k) msg (.inr (.inr (by simp [hr,hk]))) hm
  have len : (r ++ k ++ msg).length = 96 := by simp [hr,hk,hm]
  simp only [«prefix»,updates,first,second,third,Option.bind_eq_bind,Option.bind_some]
  rw [frame,buffer,len]

#print axioms prefix_eq
end Fastpq.Security.DeployCaller
