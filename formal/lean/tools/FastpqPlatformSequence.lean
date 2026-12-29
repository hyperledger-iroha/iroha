import FastpqImportMemory
import FastpqContextFrame

/-! The five update calls and the two padding calls for a signed challenge.
A single logical buffer describes the bytes. The physical frame copies the
208-byte context before the tag, clear and last copy. -/
namespace Fastpq.Security.PlatformSequence
open ImportMemory (Memory copy zero read Outside)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
set_option maxRecDepth 16384
set_option maxHeartbeats 300000

structure Layout (s : Memory) (d a b c tail : Nat) (r key msg : Bytes) : Prop where
  dst : d+128 < 2^64
  first : a+32 < 2^64
  second : b+32 < 2^64
  third : c+32 < 2^64
  suffix : tail+16 < 2^64
  firstSep : a+32 ≤ d ∨ d+128 ≤ a
  secondSep : b+32 ≤ d ∨ d+128 ≤ b
  thirdSep : c+32 ≤ d ∨ d+128 ≤ c
  suffixSep : tail+16 ≤ d ∨ d+128 ≤ tail
  firstRead : read s a 32 = r
  secondRead : read s b 32 = key
  thirdRead : read s c 32 = msg
  suffixRead : read s tail 16 = (writeLE 16 768).reverse

def tag (s : Memory) (addr : Nat) : Memory := fun i => if i = addr then 128 else s i

def updates (s : Memory) (d a b c : Nat) :=
  let s := copy s d a 32
  let s := copy s (d+32) b 32
  let s := copy s d (b+32) 0
  let s := copy s (d+64) c 32
  copy s d (c+32) 0

def finish (s : Memory) (d tail : Nat) :=
  let s := tag s (d+96)
  let s := zero s (d+97) 15
  copy s (d+112) tail 16

def run (s : Memory) (d a b c tail : Nat) := finish (updates s d a b c) d tail

variable {s t u : Memory} {d a b c tail k n : Nat} {r key msg : Bytes}

private theorem kept (h : Outside s t d n) (p m : Nat) (sep : p+m ≤ d ∨ d+n ≤ p) :
    read t p m = read s p m := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact h _ (by omega)

private theorem join (m : Memory) (p i j : Nat) :
    read m p (i+j) = read m p i ++ read m (p+i) j := by
  simp only [ImportMemory.read,List.range_add,List.map_append,List.map_map,Function.comp_def,Nat.add_assoc]

private def Built (s t : Memory) (d n : Nat) (xs : Bytes) :=
  read t d n = xs ∧ Outside s t d n

private theorem grow {xs ys : Bytes} (h : Built s t d k xs) (g : Built t u (d+k) n ys) :
    Built s u d (k+n) (xs++ys) := by
  constructor
  · rw [join,kept g.2 _ _ (Or.inl (Nat.le_refl _)),h.1,g.1]
  · intro i hi
    exact (g.2 i (by omega)).trans (h.2 i (by omega))

private theorem appendCopy {p : Nat} {xs ys : Bytes} (h : Built s t d k xs)
    (sep : p+n ≤ d ∨ d+(k+n) ≤ p) (src : read s p n = ys) :
    Built s (copy t (d+k) p n) d (k+n) (xs++ys) := by
  apply grow h
  refine ⟨?_,ImportMemory.outside _ _ _ _⟩
  rw [ImportMemory.copied _ _ _ _ (by omega),kept h.2 p n (by omega),src]

theorem updated (h : Layout s d a b c tail r key msg) :
    read (updates s d a b c) d 96 = r ++ key ++ msg ∧ Outside s (updates s d a b c) d 96 := by
  have first : Built s (copy s d a 32) d 32 r :=
    ⟨(ImportMemory.copied _ _ _ _ (by have := h.firstSep; omega)).trans h.firstRead,
      ImportMemory.outside _ _ _ _⟩
  have second := appendCopy first (by have := h.secondSep; omega) h.secondRead
  have third := appendCopy second (by have := h.thirdSep; omega) h.thirdRead
  exact third

private theorem tagged (s : Memory) (p : Nat) : Built s (tag s p) p 1 [128] := by
  refine ⟨?_,?_⟩
  · change [tag s p (p+0)] = [128]
    simp [tag]
  · intro i hi
    simp only [tag,show i ≠ p by omega,↓reduceIte]

theorem finished {xs : Bytes} (body : read s d 96 = xs)
    (sep : tail+16 ≤ d ∨ d+128 ≤ tail)
    (suffix : read s tail 16 = (writeLE 16 768).reverse) :
    read (finish s d tail) d 128 = xs ++ [128] ++ List.replicate 29 0 ++ [3,0] ∧
    Outside s (finish s d tail) d 128 := by
  have first : Built s s d 96 xs := ⟨body,fun _ _ => rfl⟩
  have mark := grow first (tagged s (d+96))
  have clear := grow mark
    (show Built _ _ _ _ _ from ⟨ImportMemory.zeroed _ _ 15,ImportMemory.outside _ _ _ _⟩)
  have last := appendCopy clear sep suffix
  have pad : List.replicate 15 (0 : UInt8) ++ (writeLE 16 768).reverse =
      List.replicate 29 0 ++ [3,0] := by rfl
  refine ⟨?_,last.2⟩
  rw [show read (finish s d tail) d 128 = _ from last.1,
    List.append_assoc (xs ++ [128]),pad,← List.append_assoc (xs ++ [128])]

theorem padded (h : Layout s d a b c tail r key msg) :
    read (run s d a b c tail) d 128 =
      r ++ key ++ msg ++ [128] ++ List.replicate 29 0 ++ [3,0] ∧
    Outside s (run s d a b c tail) d 128 := by
  have data := updated h
  have trailer := (kept data.2 tail 16 (by have := h.suffixSep; omega)).trans h.suffixRead
  have out := finished data.1 h.suffixSep trailer
  exact ⟨out.1,fun i hi => (out.2 i hi).trans (data.2 i (by omega))⟩

/-- The update calls operate on SP+160. ContextFrame.copy advances the
entire context by 208 bytes before the padding calls operate on SP+368. -/
def relocate (s : Memory) (base : Nat) : Memory :=
  let moved := ContextFrame.move s (base+96) (base+304) 208
  WideStack.put moved (base+32) (ContextFrame.suffix 96 0)

theorem relocated (s : Memory) (base i : Nat) :
    ContextFrame.move s (base+96) (base+304) 208 (base+i) =
      ContextFrame.copy (fun j => s (base+j)) i := by
  rw [ContextFrame.move_at,ContextFrame.transfer]
  split <;> split <;> first | rfl | omega | congr 1; omega

theorem preserved (s : Memory) (base : Nat) :
    read (relocate s base) (base+368) 96 = read s (base+160) 96 ∧
    read (relocate s base) (base+32) 16 = (writeLE 16 768).reverse := by
  unfold relocate
  rw [ContextFrame.length_field]
  constructor
  · change WideStack.get _ (base+368) 96 = _
    rw [AffineFrame.apart _ _ _ _ _ (Or.inr (by
      change base+32+16 ≤ base+368
      omega))]
    apply List.map_congr_left
    intro i hi
    have := List.mem_range.mp hi
    rw [Nat.add_assoc,relocated,ContextFrame.transfer]
    split
    · congr 1; omega
    · omega
  · exact AffineFrame.read _ _ _ _ rfl

theorem physical {base : Nat} (h : Layout s (base+160) a b c (base+32) r key msg) :
    let moved := relocate (updates s (base+160) a b c) base
    let out := finish moved (base+368) (base+32)
    read out (base+368) 128 = r ++ key ++ msg ++ [128] ++ List.replicate 29 0 ++ [3,0] ∧
    Outside moved out (base+368) 128 := by
  obtain ⟨bytes,len⟩ := preserved (updates s (base+160) a b c) base
  exact finished (bytes.trans (updated h).1) (Or.inl (by omega)) len

/-- Normalized outer SP 65536 gives verifier SP 64384. The key here is
the encoding in the completed key object at outer SP - 272 + 112 + 64. -/
def place (s : Memory) (r key msg : Bytes) : Memory :=
  let s := WideStack.put s 8192 r
  let s := WideStack.put s 12288 msg
  let s := WideStack.put s 64416 (writeLE 16 768).reverse
  WideStack.put s 65440 key

theorem placed (s : Memory) (r key msg : Bytes)
    (hr : r.length = 32) (hk : key.length = 32) (hm : msg.length = 32) :
    Layout (place s r key msg) 64544 8192 65440 12288 64416 r key msg := by
  refine ⟨by decide,by decide,by decide,by decide,by decide,
    by decide,by decide,by decide,by decide,?_,?_,?_,?_⟩
  · change WideStack.get _ 8192 32 = r
    rw [place,AffineFrame.apart _ _ _ _ _ (Or.inl (by decide)),
      AffineFrame.apart _ _ _ _ _ (Or.inl (by decide)),
      AffineFrame.apart _ _ _ _ _ (Or.inl (by decide)),AffineFrame.read _ _ _ _ hr]
  · exact AffineFrame.read _ _ _ _ hk
  · change WideStack.get _ 12288 32 = msg
    rw [place,AffineFrame.apart _ _ _ _ _ (Or.inl (by decide)),
      AffineFrame.apart _ _ _ _ _ (Or.inl (by decide)),AffineFrame.read _ _ _ _ hm]
  · change WideStack.get _ 64416 16 = _
    rw [place,AffineFrame.apart _ _ _ _ _ (Or.inl (by decide))]
    exact AffineFrame.read _ _ _ _ rfl

end Fastpq.Security.PlatformSequence
