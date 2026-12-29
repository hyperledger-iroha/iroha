import FastpqPlatformSequence
import FastpqChallengeInputs

/-! The register inputs of VerifyingKey::verify supply the three slices.
The context moves before padding. The decoder's full block and the block
read after the library calls coincide for every borrowed frame. -/
namespace Fastpq.Security.PlatformBorrow
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open WideStack (sp)
open ImportMemory (Memory Outside copy read)
open PlatformSequence (Layout updates finish relocate)
open ChallengeInputs (Borrow)
open IteratorMapping (Process)
set_option maxRecDepth 16384
set_option maxHeartbeats 350000

def sigPtr (a : Caller) := (a.reg 1).toNat
def keyPtr (a : Caller) := (a.reg 0).toNat+64
def msgPtr (a : Caller) := (a.reg 2).toNat

/-- For the logical projection only, supply the 768-bit length in the
unused trailer slot. The physical route below generates it after the move. -/
def seed (a : Caller) (s : Memory) : Memory :=
  WideStack.put s (sp a+32) (ContextFrame.suffix 96 0)

def moved (a : Caller) (s : Memory) : Memory :=
  relocate (updates s (sp a+160) (sigPtr a) (keyPtr a) (msgPtr a)) (sp a)

def output (a : Caller) (s : Memory) : Memory :=
  finish (moved a s) (sp a+368) (sp a+32)

def block (a : Caller) (s : Memory) : Bytes := read (output a s) (sp a+368) 128

variable {a : Caller} {s : Memory} {sig key msg : Bytes}

def Apart (a : Caller) (p : Nat) := p+32 ≤ sp a ∨ sp a+512 ≤ p

structure Regions (a : Caller) : Prop where
  frame : sp a+512 < 2^64
  first : sigPtr a+32 < 2^64
  second : keyPtr a+32 ≤ 2^64
  third : msgPtr a+32 ≤ 2^64
  sigSep : Apart a (sigPtr a)
  keySep : Apart a (keyPtr a)
  msgSep : Apart a (msgPtr a)

private theorem region (top p n : Nat) (lo : 1344 ≤ top) (hi : top < 2^64)
    (h : p+n ≤ top-1344 ∨ top ≤ p ∧ p+n ≤ 2^64) :
    p+n ≤ 2^64 ∧ (p+n ≤ top-80-784 ∨ top-80-784+512 ≤ p) := by
  omega

theorem regions (h : Borrow a s sig key msg) : Regions a := by
  have lo : 1344 ≤ a.sp := h.room
  have sa := region _ (sigPtr a) 64 lo a.high h.signatureRegion
  have sb := region _ (a.reg 0).toNat 96 lo a.high h.keyRegion
  have sc := region _ (msgPtr a) 32 lo a.high h.messageRegion
  refine ⟨?_,?_,?_,sc.1,?_,?_,sc.2⟩
  · have := a.high
    unfold WideStack.sp
    omega
  · omega
  · unfold keyPtr
    omega
  · unfold Apart WideStack.sp
    omega
  · unfold Apart WideStack.sp keyPtr
    omega

private theorem join (m : Memory) (p i j : Nat) :
    read m p (i+j) = read m p i ++ read m (p+i) j := by
  simp only [ImportMemory.read,List.range_add,List.map_append,List.map_map,Function.comp_def,Nat.add_assoc]

theorem prefixBytes (h : Borrow a s sig key msg) : read s (sigPtr a) 32 = sig.take 32 := by
  have size : (read s (sigPtr a) 32).length = 32 := by simp [ImportMemory.read]
  have eq : read s (sigPtr a) (32+32) = sig := h.signature
  rw [← eq,join,List.take_left' size]

private theorem unchanged (p : Nat) (away : Apart a p) :
    read (seed a s) p 32 = read s p 32 := by
  have sz : (ContextFrame.suffix 96 0).length = 16 := rfl
  unfold Apart at away
  exact AffineFrame.apart s p 32 (sp a+32) (ContextFrame.suffix 96 0) (by omega)

/-- The logical layout uses strict bounds for one-past pointers.
The physical result admits slices ending exactly at the address limit. -/
theorem layout (h : Borrow a s sig key msg) (k : keyPtr a+32 < 2^64) (m : msgPtr a+32 < 2^64) :
    Layout (seed a s) (sp a+160) (sigPtr a) (keyPtr a) (msgPtr a) (sp a+32)
      (sig.take 32) key msg := by
  obtain ⟨frame,first,_,_,pa,pb,pc⟩ := regions h
  refine ⟨by omega,first,k,m,by omega,?_,?_,?_,by omega,
    (unchanged _ pa).trans (prefixBytes h),(unchanged _ pb).trans h.encoded,
    (unchanged _ pc).trans h.message,?_⟩
  · unfold Apart at pa; omega
  · unfold Apart at pb; omega
  · unfold Apart at pc; omega
  · rw [seed,ContextFrame.length_field]
    exact AffineFrame.read _ _ _ _ rfl

private theorem keep {v w : Memory} {d p : Nat} (prev : Outside v w d 32)
    (away : p+32 ≤ d ∨ d+32 ≤ p) :
    read w p 32 = read v p 32 := by
  apply List.map_congr_left
  intro i hi
  have := List.mem_range.mp hi
  exact prev _ (by omega)

private theorem fill (s : Memory) (d p q r : Nat)
    (ap : p+32 ≤ d ∨ d+96 ≤ p) (aq : q+32 ≤ d ∨ d+96 ≤ q)
    (ar : r+32 ≤ d ∨ d+96 ≤ r) :
    read (updates s d p q r) d 96 = read s p 32 ++ read s q 32 ++ read s r 32 := by
  let t := copy s d p 32
  let u := copy t (d+32) q 32
  let v := copy u (d+64) r 32
  have a : Outside s t d 32 := ImportMemory.outside _ _ _ _
  have b : Outside t u (d+32) 32 := ImportMemory.outside _ _ _ _
  have c : Outside u v (d+64) 32 := ImportMemory.outside _ _ _ _
  change read v d (32+32+32) = _
  rw [join,join v d,keep c (by omega),keep c (by omega),keep b (by omega)]
  rw [show read v (d+(32+32)) 32 = read u r 32 from ImportMemory.copied _ _ _ _ (by omega),
    show read u (d+32) 32 = read t q 32 from ImportMemory.copied _ _ _ _ (by omega),
    show read t d 32 = read s p 32 from ImportMemory.copied _ _ _ _ (by omega),
    keep b (p := r) (by omega),keep a (p := r) (by omega),keep a (p := q) (by omega)]

theorem physical (h : Borrow a s sig key msg) :
    block a s = SignatureInput.Sha.pad (sig.take 32 ++ key ++ msg) ∧
    Outside (moved a s) (output a s) (sp a+368) 128 := by
  obtain ⟨_,_,_,_,pa,pb,pc⟩ := regions h
  unfold Apart at pa pb pc
  have body := fill s (sp a+160) (sigPtr a) (keyPtr a) (msgPtr a)
    (by omega) (by omega) (by omega)
  have enc : read s (keyPtr a) 32 = key := h.encoded
  have bytes : read s (msgPtr a) 32 = msg := h.message
  rw [prefixBytes h,enc,bytes] at body
  obtain ⟨same,len⟩ := PlatformSequence.preserved
    (updates s (sp a+160) (sigPtr a) (keyPtr a) (msgPtr a)) (sp a)
  exact PlatformSequence.finished (same.trans body) (Or.inl (by omega)) len

theorem entered {m : Process} {slide : Nat} (image : ContextLink.Mapped m slide)
    (v : ScalarLink.Valid slide) (h : Borrow a s sig key msg) :
    ∃ t, ChallengeInputs.entered m slide a s = some (block a s,t) ∧
      ChallengeInputs.Receipt a s sig key msg (block a s) t := by
  obtain ⟨b,t,ok,recpt⟩ := ChallengeInputs.borrowed image v h
  rw [show block a s = b from (physical h).1.trans recpt.padded.symm]
  exact ⟨t,ok,recpt⟩

end Fastpq.Security.PlatformBorrow
