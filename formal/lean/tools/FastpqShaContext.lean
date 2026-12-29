import FastpqShaBlock

/-! The Graviola 0.4.5 context used by ed25519_digest in src/mid/ed25519.rs.
The trace records calls to sha512_compress_blocks in src/mid/sha2.rs.
The cursor is a separate usize in src/low/generic/blockwise.rs, and the
entire block starts zeroed. All splits of one short input, including empty
updates, lead to a single call at finalization. The result is its argument.
TODO: refine the buffer copies and the compression calls to native memory. -/
namespace Fastpq.Security.ShaContext
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 4096

structure Blockwise where
  buffer : Bytes
  used : Nat

structure Context where
  block : Blockwise
  nblocks : UInt64
  calls : List Bytes

def empty : Context := ⟨⟨List.replicate 128 0,0⟩,0,[]⟩

/-- Only nonempty slices enter the compressor. Count full blocks with
the saturating u64 addition in update_blocks. -/
def blocks (c : Context) (xs : Bytes) : Context :=
  if xs.isEmpty then c else
    let count := min (c.nblocks.toNat + xs.length / 128) (2^64-1)
    {c with nblocks := count.toUInt64, calls := c.calls ++ [xs]}

def leading (b : Blockwise) (xs : Bytes) : Blockwise × Bytes :=
  if b.used = 0 then (b,xs) else
    let n := min xs.length (128 - b.used)
    let copy := b.buffer.take b.used ++ xs.take n ++ b.buffer.drop (b.used+n)
    (⟨copy,b.used+n⟩,xs.drop n)

def take (b : Blockwise) : Blockwise × Option Bytes :=
  if b.used = 128 then ({b with used := 0},some b.buffer) else (b,none)

def trailing (b : Blockwise) (xs : Bytes) : Blockwise :=
  ⟨xs ++ b.buffer.drop xs.length, b.used+xs.length⟩

def remainder (c : Context) (xs : Bytes) : Context :=
  let whole := xs.length - (xs.length &&& 127)
  let next := blocks c (xs.take whole)
  {next with block := trailing next.block (xs.drop whole)}

def update (c : Context) (xs : Bytes) : Context :=
  if c.block.used = 0 ∧ xs.length % 128 = 0 then blocks c xs else
    let (buf,rest) := leading c.block xs
    let (b,full) := take buf
    let c' := {c with block := b}
    remainder (match full with | some x => blocks c' x | none => c') rest

/-- An untouched zero tail, and no call to the compressor yet. -/
def pending (raw : Bytes) : Context :=
  ⟨⟨raw ++ List.replicate (128 - raw.length) 0,raw.length⟩,0,[]⟩

theorem capacity (raw : Bytes) (short : raw.length < 128) :
    (pending raw).block.buffer.length = 128 ∧
    (pending raw).block.used = raw.length ∧
    (pending raw).block.buffer.take raw.length = raw := by
  simp only [pending,List.length_append,List.length_replicate,List.take_left]
  exact ⟨by omega, trivial, trivial⟩

theorem mask (xs : Bytes) (short : xs.length < 128) :
    xs.length - (xs.length &&& 127) = 0 := by
  have lt : xs.length < 2^7 := short
  have h : xs.length &&& 127 = xs.length := Nat.and_two_pow_sub_one_of_lt_two_pow lt
  rw [h,Nat.sub_self]

private theorem from_empty (xs : Bytes) (short : xs.length < 128) :
    update empty xs = pending xs := by
  by_cases zero : xs.length = 0
  · rw [List.length_eq_zero_iff.mp zero]
    rfl
  · simp only [update,empty,Nat.mod_eq_of_lt short,zero,and_false,↓reduceIte,
      leading,take,show (0 : Nat) ≠ 128 by decide,remainder,mask xs short,
      List.take_zero,List.drop_zero,blocks,
      List.isEmpty_nil,trailing,List.drop_replicate,pending,Nat.zero_add]

private theorem from_partial (raw xs : Bytes) (live : raw.length ≠ 0)
    (short : raw.length + xs.length < 128) :
    leading (pending raw).block xs = ((pending (raw ++ xs)).block,[]) := by
  have fits : xs.length ≤ 128 - raw.length := by omega
  simp only [leading,pending,live,↓reduceIte,Nat.min_eq_left fits,List.take_left,
    List.take_length,List.drop_length,List.length_append]
  rw [List.drop_append,List.drop_eq_nil_of_le (by omega),List.nil_append,
    List.drop_replicate]
  rw [show 128 - raw.length - (raw.length + xs.length - raw.length) =
    128 - (raw.length + xs.length) by omega]

/-- No truncating list operation hides an out-of-range split or copy.
When the cursor is nonzero, add_leading consumes the whole slice and the
trailing copy is empty. Otherwise the first copy begins at offset zero. -/
theorem ranges (raw xs : Bytes) (short : raw.length + xs.length < 128) :
    let b := (pending raw).block
    let (buf,rest) := leading b xs
    b.used + xs.length < b.buffer.length ∧ buf.used < 128 ∧
    rest.length - (rest.length &&& 127) = 0 ∧
    (buf.used = 0 ∨ rest = []) ∧
    buf.used + rest.length = raw.length + xs.length := by
  have cap := (capacity raw (by omega)).1
  have used : (pending raw).block.used = raw.length := rfl
  by_cases zero : raw.length = 0
  · have first : leading (pending raw).block xs = ((pending raw).block,xs) := by
      simp only [leading,used,zero,↓reduceIte]
    simp only [first,cap,used]
    exact ⟨short,by omega,mask xs (by omega),Or.inl zero,trivial⟩
  · simp only [from_partial raw xs zero short,cap,used]
    refine ⟨short,?_,mask [] (by decide),Or.inr trivial,?_⟩
    · simpa only [pending,List.length_append] using short
    · simp only [pending,List.length_append,List.length_nil,Nat.add_zero]

theorem write (raw xs : Bytes) (short : raw.length + xs.length < 128) :
    update (pending raw) xs = pending (raw ++ xs) := by
  by_cases zero : raw.length = 0
  · rw [List.length_eq_zero_iff.mp zero,List.nil_append]
    exact from_empty xs (by omega)
  · have active : (pending raw).block.used ≠ 0 := zero
    have stillOpen : (pending (raw ++ xs)).block.used ≠ 128 := by
      simp only [pending,List.length_append]; omega
    simp only [update,active,false_and,↓reduceIte,from_partial raw xs zero short,
      take,stillOpen]
    rfl

theorem stream (raw : Bytes) (chunks : List Bytes)
    (short : raw.length + chunks.flatten.length < 128) :
    chunks.foldl update (pending raw) = pending (raw ++ chunks.flatten) := by
  induction chunks generalizing raw with
  | nil => simp
  | cons x xs ih =>
    rw [List.flatten_cons,List.length_append] at short
    rw [List.foldl_cons,write raw x (by omega),ih (raw ++ x) (by rw [List.length_append]; omega),
      List.flatten_cons,List.append_assoc]

def bits (c : Context) := c.nblocks.toNat * (128*8) + c.block.used*8

theorem fits_u128 (c : Context) (short : c.block.used < 128) :
    bits c < 2^75 ∧ bits c < 2^128 := by
  have bound := c.nblocks.toNat_lt
  unfold bits
  omega

/-- The cursor is reset by take in the two-block branch and explicitly
in the single-block branch. The returned slice is FinalBlocks::as_ref. -/
def mdPad (b : Blockwise) (suffix : Bytes) : Option (Blockwise × Bytes) :=
  let space := 128 - b.used
  if 1 + suffix.length > space then do
    let (b',_) := leading b [128]
    let (b'',_) := leading b' (List.replicate 128 0)
    let (reset,full) := take b''
    let first ← full
    let second := List.replicate (128 - suffix.length) 0 ++ suffix
    return (reset,first ++ second)
  else
    let trailer := b.buffer.drop b.used
    let padSize := trailer.length - suffix.length
    let out := b.buffer.take b.used ++ [128] ++ List.replicate (padSize-1) 0 ++ suffix
    some (⟨out,0⟩,out)

def finish (c : Context) : Option Context := do
  let (reset,last) ← mdPad c.block (writeLE 16 (bits c)).reverse
  return blocks {c with block := reset} last

theorem single (raw : Bytes) (n : raw.length = 96) :
    mdPad (pending raw).block (writeLE 16 (bits (pending raw))).reverse =
      some (⟨SignatureInput.Sha.pad raw,0⟩,SignatureInput.Sha.pad raw) := by
  have period : bits (pending raw) = 768 := by
    simp only [bits,pending,n]; rfl
  have room : ¬ 1 + (writeLE 16 768).reverse.length > 128 - (pending raw).block.used := by
    simp [pending,CompactFields.width,n]
  rw [period]
  simp only [mdPad,room,↓reduceIte]
  obtain ⟨len,used,saved⟩ := capacity raw (by omega)
  rw [List.length_drop,len,used,saved,n,List.length_reverse,CompactFields.width]
  simp only [SignatureInput.Sha.pad,List.append_assoc]
  rfl

theorem once (raw : Bytes) (n : raw.length = 96) :
    finish (pending raw) =
      some ⟨⟨SignatureInput.Sha.pad raw,0⟩,1,[SignatureInput.Sha.pad raw]⟩ := by
  have len := (SignatureInput.Sha.padded raw n).1
  have live : (SignatureInput.Sha.pad raw).isEmpty = false := by
    cases h : SignatureInput.Sha.pad raw with
    | nil => rw [h] at len; contradiction
    | cons => rfl
  simp only [finish,single raw n,bind,Option.bind,blocks,live,len,Bool.false_eq_true,↓reduceIte]
  rfl

def run (chunks : List Bytes) : Option Bytes := do
  let done ← finish (chunks.foldl update empty)
  match done.calls with
  | [block] => some block
  | _ => none

theorem exact_block (chunks : List Bytes) (n : chunks.flatten.length = 96) :
    run chunks = some (SignatureInput.Sha.pad chunks.flatten) := by
  have fed := stream [] chunks (by simp [n])
  rw [List.nil_append] at fed
  rw [run,show empty = pending [] by rfl,fed,once chunks.flatten n]
  rfl

theorem same_input (chunks : List Bytes) (n : chunks.flatten.length = 96) :
    run chunks = (ShaBlock.run chunks).map Prod.fst := by
  obtain ⟨_,ok,_⟩ := ShaBlock.exact_block chunks n
  rw [exact_block chunks n,ok]
  rfl

end Fastpq.Security.ShaContext
