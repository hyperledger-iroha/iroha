import FastpqChallengeProgram

/-! Address the SHA frame from the SP of VerifyingKey::verify after the
scalar copy. The compressor's final STPs write native-endian words at
SP+304. The next LDPs read those words before SP+304 and the tagged
block at SP+512 are reused for reduction. -/
namespace Fastpq.Security.ChallengeStack
open NoritoProof (Bytes)
open ScalarMachine (Caller)
open WideStack (Stack put get sp dst src)
open SignatureInput.Sha (State)
open DecoderRefinement (little writeLE)
open AffineFrame (apart read)
set_option maxRecDepth 8192
set_option maxHeartbeats 1200000

/-- 864 bytes in the verifier, 464 in the largest of the three callees,
and 16 for STP X16,X17 in the lazy-binding helper. The dynamic binder
and the imported routines have their own stack contracts. -/
def Room (a : Caller) := 1344 ≤ a.sp

theorem room (a : Caller) (h : Room a) :
    let p := sp a
    (p-464-16)+16 = p-464 ∧ p-464+464 = p ∧ p-224+224 = p ∧ p-192+192 = p ∧
    (p-464-16)%16 = 0 ∧ (p-464)%16 = 0 ∧ (p-224)%16 = 0 ∧ (p-192)%16 = 0 ∧
    p%16 = 0 ∧ p+641 ≤ p+784 ∧ p+784+80 = a.sp ∧ a.sp < 2^64 := by
  have aligned := a.aligned
  have high := a.high
  unfold Room at h
  dsimp only [sp]
  omega

def view (a : Caller) (s : Stack) (sig : Bytes) : Stack :=
  fun i => AffineFrame.copyS a s sig (sp a+i)

theorem viewed (a : Caller) (s : Stack) (sig : Bytes) (p n : Nat) :
    get (view a s sig) p n = get (AffineFrame.copyS a s sig) (sp a+p) n := by
  simp only [WideStack.get,view,Nat.add_assoc]

/-- The pending buffer is the live 96-byte prefix and its untouched
zero tail. The count comes from the same two words used by finishFrame. -/
def copied (localStack : Stack) (block : Bytes) : Stack :=
  let buf := block.take 96 ++ List.replicate 32 0
  ContextFrame.copy (ContextFrame.update (ContextFrame.initial localStack) buf 96)

def padded (localStack : Stack) (block : Bytes) : Stack :=
  let t := copied localStack block
  let (used,count) := ContextFrame.counters t
  let t := put t 32 (ContextFrame.suffix used count)
  let t := put t 368 block
  let t := put t 496 (writeLE 8 0)
  put t 512 (0 :: block)

/-- Rebase the callee's live caller-frame result. Only bytes of the
784-byte local allocation are taken from this SP-relative view. -/
def prepared (a : Caller) (s : Stack) (sig block : Bytes) : Stack := fun i =>
  if sp a ≤ i ∧ i < sp a+784 then padded (view a s sig) block (i-sp a) else s i

theorem region (a : Caller) (s : Stack) (sig block : Bytes) (p n : Nat) (fits : p+n ≤ 784) :
    get (prepared a s sig block) (sp a+p) n = get (padded (view a s sig) block) p n := by
  apply List.map_congr_left
  intro i mem
  have hi := List.mem_range.mp mem
  rw [prepared]
  split
  · rw [show sp a+p+i-sp a = p+i by omega]
  · omega

theorem fields (a : Caller) (s : Stack) (sig block : Bytes) (len : block.length = 128) :
    let m := prepared a s sig block
    get m (sp a+32) 16 = (writeLE 16 768).reverse ∧
    ScalarWords.load 8 (get m (dst a) 64) = ChallengeProgram.ivWords ∧
    get m (sp a+368) 128 = block ∧ get m (sp a+496) 8 = writeLE 8 0 ∧
    get m (src a) 129 = 0 :: block := by
  have sz : (block.take 96 ++ List.replicate 32 0).length = 128 := by simp [len]
  obtain ⟨iv,_,count⟩ := ContextFrame.fields (view a s sig) _ sz
  change ContextFrame.counters (copied (view a s sig) block) = _ at count
  dsimp only [dst,src]
  rw [region _ _ _ _ 32 16 (by decide),region _ _ _ _ 304 64 (by decide),
    region _ _ _ _ 368 128 (by decide),region _ _ _ _ 496 8 (by decide),
    region _ _ _ _ 512 129 (by decide)]
  simp only [padded,count,ContextFrame.length_field]
  refine ⟨?_,?_,?_,?_,?_⟩
  · repeat rw [apart _ _ _ _ _ (Or.inl (by decide))]
    exact read _ _ _ _ rfl
  · repeat rw [apart _ _ _ _ _ (Or.inl (by decide))]
    rw [apart _ _ _ _ _ (Or.inr (by decide))]
    exact iv
  · repeat rw [apart _ _ _ _ _ (Or.inl (by decide))]
    exact read _ _ _ _ len
  · rw [apart _ _ _ _ _ (Or.inl (by decide))]
    exact read _ _ _ _ (CompactFields.width ..)
  · exact read _ _ _ _ (by simp [len])

/-- The same frame supplies the chaining state and the block reached
by LDRB, CSEL and the one-byte pointer advance before the call. -/
theorem selected (a : Caller) (s : Stack) (sig block : Bytes) (len : block.length = 128) :
    let m := prepared a s sig block
    ChallengeProgram.state (ScalarWords.load 8 (get m (dst a) 64)) = some SignatureInput.Sha.iv ∧
    ChallengeProgram.select (get m (src a) 129) = some block := by
  obtain ⟨_,iv,_,_,out⟩ := fields a s sig block len
  dsimp only
  rw [iv,out,ChallengeProgram.initial_state]
  simp [ChallengeProgram.select,len,List.take_of_length_le (Nat.le_of_eq len)]
  rfl

/-- Offset zero holds S throughout initialization, the 208-byte copy,
the length store and both writes to the padding result. -/
theorem retained (a : Caller) (s : Stack) (sig block : Bytes) (size : sig.length = 64) :
    get (prepared a s sig block) (sp a) 32 = sig.drop 32 := by
  have unchanged (m : Stack) : get (ContextFrame.copy m) 0 32 = get m 0 32 := by
    apply List.map_congr_left
    intro i mem
    have hi := List.mem_range.mp mem
    rw [ContextFrame.transfer]
    split
    · omega
    · rfl
  change get (prepared a s sig block) (sp a+0) 32 = _
  rw [region a s sig block 0 32 (by decide)]
  unfold padded
  dsimp only
  repeat rw [apart _ _ _ _ _ (Or.inl (by decide))]
  rw [copied,unchanged]
  unfold ContextFrame.update ContextFrame.initial ContextFrame.init
  repeat rw [apart _ _ _ _ _ (Or.inl (by decide))]
  rw [viewed]
  exact AffineFrame.copied _ _ _ size

/-- STP X11,X12 at +16, X13,X14 at +32, X16,X15 at +48 and
X8,X9 at +0. No following load reads the destination until all four
pairs have been stored. -/
def pair (m : Stack) (p : Nat) (x y : UInt64) : Stack :=
  put (put m p (writeLE 8 x.toNat)) (p+8) (writeLE 8 y.toNat)

def store (m : Stack) (p : Nat) (t : State) : Stack :=
  let m := pair m (p+16) t.c t.d
  let m := pair m (p+32) t.e t.f
  let m := pair m (p+48) t.g t.h
  pair m p t.a t.b

def word (m : Stack) (p : Nat) := (little (get m p 8)).toUInt64

private theorem stored (m : Stack) (p : Nat) (x : UInt64) :
    word (put m p (writeLE 8 x.toNat)) p = x := by
  rw [word,read _ _ _ _ (CompactFields.width ..),CompactFields.little_write 8 _ x.toNat_lt]
  simp

private theorem other (m : Stack) (p q : Nat) (x : UInt64) (sep : p+8 ≤ q ∨ q+8 ≤ p) :
    word (put m q (writeLE 8 x.toNat)) p = word m p := by
  rw [word,apart _ _ _ _ _ (by rwa [CompactFields.width])]
  rfl

def reload (m : Stack) (p : Nat) : State :=
  ⟨word m p,word m (p+8),word m (p+16),word m (p+24),
    word m (p+32),word m (p+40),word m (p+48),word m (p+56)⟩

theorem roundtrip (m : Stack) (p : Nat) (t : State) :
    reload (store m p t) p = t := by
  cases t
  simp (disch := omega) only [reload,store,pair,stored,other]

def compressed (a : Caller) (s : Stack) (sig block : Bytes) (t : State) :=
  store (prepared a s sig block) (dst a) t

def recover (a : Caller) (s : Stack) (sig block : Bytes) (t : State) :=
  reload (compressed a s sig block t) (dst a)

theorem recovered (a : Caller) (s : Stack) (sig block : Bytes) (t : State) :
    recover a s sig block t = t := roundtrip (prepared a s sig block) (dst a) t

def serialized (a : Caller) (s : Stack) (sig block : Bytes) (t : State) :=
  WideStack.write a (compressed a s sig block t) (recover a s sig block t)

theorem preserved (a : Caller) (s : Stack) (sig block : Bytes) (t : State) (size : sig.length = 64) :
    get (serialized a s sig block t) (sp a) 32 = sig.drop 32 := by
  unfold serialized WideStack.write compressed store pair
  repeat rw [apart _ _ _ _ _ (Or.inl (by simp only [dst,src]; omega))]
  exact retained a s sig block size

theorem ready (a : Caller) (s : Stack) (sig block : Bytes) (t : State) :
    get (serialized a s sig block t) (src a) 64 = WideStack.lanes t ∧
    get (serialized a s sig block t) (dst a) 32 = List.replicate 32 0 := by
  rw [serialized,recovered]
  exact WideStack.ready a (compressed a s sig block t) t

end Fastpq.Security.ChallengeStack
