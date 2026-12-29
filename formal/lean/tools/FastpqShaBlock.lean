import FastpqSignatureInput

/-! The block-buffer 0.12.1 eager path used by sha2 0.11.1 for Ed25519.
The last byte of a 128-byte allocation stores the position until padding
temporarily takes over the entire block. Untouched bytes may be uninitialized.
The short path is total for every split of the 96-byte transcript. -/
namespace Fastpq.Security.ShaBlock
open NoritoProof (Bytes)
open DecoderRefinement (little writeLE)
set_option maxRecDepth 4096
set_option maxHeartbeats 1200000

abbrev Cells := List (Option UInt8)

structure Buffer where
  data : Cells
  last : UInt8

def empty : Buffer := ⟨List.replicate 127 none, 0⟩

def Stores (b : Buffer) (raw : Bytes) : Prop :=
  b.data.length = 127 ∧ b.last.toNat = raw.length ∧ b.data.take b.last.toNat = raw.map some

theorem start : Stores empty [] := by
  simp [Stores, empty]

/-- Eager::invariant checks space before the nonoverlapping copy.
A full block would leave this path and call update_blocks. -/
def update (b : Buffer) (chunk : Bytes) : Option Buffer :=
  let pos := b.last.toNat
  if chunk.length < 128 - pos then
    let n := pos + chunk.length
    some ⟨b.data.take pos ++ chunk.map some ++ b.data.drop n, n.toUInt8⟩
  else none

theorem write {b raw} (ok : Stores b raw) (chunk : Bytes)
    (size : raw.length + chunk.length < 128) :
    ∃ b', update b chunk = some b' ∧ Stores b' (raw ++ chunk) := by
  obtain ⟨length, cursor, copy⟩ := ok
  unfold update
  dsimp only
  have fits : chunk.length < 128 - b.last.toNat := by omega
  simp only [fits,↓reduceIte]
  rw [copy,cursor]
  refine ⟨_,rfl,?_,?_,?_⟩
  · simp only [List.length_append,List.length_drop,List.length_map,length]; omega
  · simp; omega
  · have len : (raw.map some ++ chunk.map some).length =
        (raw.length + chunk.length).toUInt8.toNat := by
      simp; omega
    rw [List.map_append,← len,List.take_left]

def feed (b : Buffer) : List Bytes → Option Buffer
  | [] => some b
  | x :: xs => (update b x).bind (fun next => feed next xs)

theorem stream {b raw} (ok : Stores b raw) (chunks : List Bytes)
    (size : raw.length + chunks.flatten.length < 128) :
    ∃ b', feed b chunks = some b' ∧ Stores b' (raw ++ chunks.flatten) := by
  induction chunks generalizing b raw with
  | nil => exact ⟨b,rfl,by simpa using ok⟩
  | cons x xs ih =>
    rw [List.flatten_cons, List.length_append] at size
    obtain ⟨u,copy,step⟩ := write ok x (by omega)
    obtain ⟨v,run,last⟩ := ih step (by rw [List.length_append]; omega)
    rw [feed,copy,Option.bind_some,List.flatten_cons,← List.append_assoc]
    exact ⟨v,run,last⟩

/-- The delimiter and zero fill overwrite all remaining cells including
the old cursor. The suffix copy occupies the last sixteen positions. -/
def padded (b : Buffer) : Cells :=
  let n := b.last.toNat
  let suffix := (writeLE 16 (8 * (n + 128 * 0))).reverse
  let zeroed := b.data.take n ++ [some 128] ++ List.replicate (128 - n - 1) (some 0)
  zeroed.take (128 - suffix.length) ++ suffix.map some

theorem initialized {b raw} (ok : Stores b raw) (size : raw.length = 96) :
    128 - b.last.toNat - 1 ≥ 16 ∧ padded b = (SignatureInput.Sha.pad raw).map some := by
  obtain ⟨_,cursor,copied⟩ := ok
  refine ⟨by omega,?_⟩
  rw [cursor,size] at copied
  simp only [padded,copied,cursor,size,List.length_reverse,CompactFields.width]
  rw [show 128 - 16 = (raw.map some ++ [some (128 : UInt8)]).length + 15 by simp [size]]
  rw [List.take_add,List.take_left,List.drop_left,List.take_replicate]
  simp only [SignatureInput.Sha.pad,List.map_append,List.append_assoc]
  rfl

/-- ResetGuard restores the cursor without clearing the first 127 cells. -/
def reset (block : Cells) : Buffer := ⟨block.take 127,0⟩

theorem reset_empty (block : Cells) (n : block.length = 128) : Stores (reset block) [] := by
  simp [Stores, reset, n]

def finish (b : Buffer) : Option (Bytes × Buffer) := do
  guard (128 - b.last.toNat - 1 ≥ 16)
  let cells := padded b
  let block ← cells.mapM id
  return (block,reset cells)

private theorem read_all (raw : Bytes) : (raw.map some).mapM id = some raw := by
  induction raw with
  | nil => rfl
  | cons x xs ih => simp [List.mapM_cons,ih]

def run (chunks : List Bytes) := (feed empty chunks).bind finish

theorem exact_block (chunks : List Bytes) (n : chunks.flatten.length = 96) :
    ∃ b, run chunks = some (SignatureInput.Sha.pad chunks.flatten,b) ∧ Stores b [] := by
  obtain ⟨b,copy,stored⟩ := stream start chunks (by simp [n])
  rw [List.nil_append] at stored
  obtain ⟨space,full⟩ := initialized stored n
  have count := (SignatureInput.Sha.padded _ n).1
  refine ⟨reset (padded b),?_,reset_empty _ (by rw [full,List.length_map,count])⟩
  simp only [run,copy,Option.bind_some,finish,guard,space,↓reduceIte,full,read_all]
  rfl

/-- A 16-byte NEON load reverses bytes independently within each 64-bit
lane. Reinterpreting each lane on little-endian arm64 reads two big-endian
words in the original order. -/
def word (bs : Bytes) := (little bs.reverse).toUInt64

def load (block : Bytes) (i : Nat) :=
  let chunk := (block.drop (16*i)).take 16
  [word (chunk.take 8),word (chunk.drop 8)]

theorem lanes (block : Bytes) (i : Nat) :
    load block i = [word ((block.drop (8*(2*i))).take 8),
      word ((block.drop (8*(2*i+1))).take 8)] := by
  rw [load,List.take_take,List.drop_take,List.drop_drop,
    show 8*(2*i) = 16*i by omega,show 8*(2*i+1) = 16*i+8 by omega]
  rfl

theorem bounds {block : Bytes} (h : block.length = 128) {i : Nat} (hi : i < 8) :
    ((block.drop (16*i)).take 16).length = 16 ∧
    ((block.drop (8*(2*i))).take 8).length = 8 ∧
    ((block.drop (8*(2*i+1))).take 8).length = 8 := by
  simp only [List.length_take,List.length_drop,h]; omega

def words (block : Bytes) := (List.range 8).flatMap (load block)

theorem partition (block : Bytes) (n : Nat) :
    (List.range n).flatMap (load block) =
      (List.range (2*n)).map (fun i => word ((block.drop (8*i)).take 8)) := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [List.range_succ,List.flatMap_append,ih,List.flatMap_singleton,lanes,
      show 2*n.succ = (2*n).succ.succ by omega,List.range_succ,List.range_succ,
      List.map_append,List.map_append,List.append_assoc]
    rfl

theorem loaded (raw : Bytes) :
    (words (SignatureInput.Sha.pad raw)).toArray = SignatureInput.Sha.initial raw := by
  rw [words,partition]
  rfl

end Fastpq.Security.ShaBlock
