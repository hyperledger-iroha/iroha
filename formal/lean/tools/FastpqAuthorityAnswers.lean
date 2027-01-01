import FastpqAuthorityAllocation
import FastpqAuthorityReplies

/-! Concrete memory and register choices for the three open responses.
These are witnesses of the response contracts only. No execution of
the fee, binding or parsing routines is claimed. -/
namespace Fastpq.Security.AuthorityNative.Answers
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open DecoderRefinement (writeLE)
set_option maxHeartbeats 820000
set_option maxRecDepth 16000

def reply (a : CPU) (m : Stack) : CPU := {a with pc := (a.reg 30).toNat,mem := m}

def fee (a : CPU) := reply a (put a.mem (a.reg 8).toNat [255])

def triple (m : Stack) (q x y z : Nat) : Stack :=
  let t := put m q (writeLE 8 x)
  let t := put t (q+8) (writeLE 8 y)
  put t (q+16) (writeLE 8 z)

def witness (b : CPU) (p : Nat) (k : Bytes) : CPU :=
  let q := (b.reg 8).toNat
  let t := triple (put b.mem p k) q 2 p 32
  reply b (put t (q+24) [0])

def parser (b : CPU) (p : Nat) (k : Bytes) : CPU :=
  let t := put b.mem (p+64) (0::k)
  reply b (triple t (b.reg 8).toNat 0xfffffffffffffffe (p+64) 33)

variable {disk m : Stack} {s cache f p : Nat} {sigp tx : UInt64} {sig k : Bytes} {a b c : CPU}

private theorem roundtrip (m : Stack) (q x : Nat) :
    load (put m q (writeLE 8 x)) q = x.toUInt64 := by
  rw [load,AffineFrame.read _ _ _ _ (CompactFields.width ..),DeployDalekMemory.littleWord]
  apply UInt64.toNat_inj.mp
  simp only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_mod]

theorem triples (m : Stack) (q x y z : Nat) :
    let t := triple m q x y z
    load t q = x.toUInt64 ∧ load t (q+8) = y.toUInt64 ∧ load t (q+16) = z.toUInt64 := by
  dsimp only [triple]
  refine ⟨?_,?_,roundtrip ..⟩
  · unfold load
    rw [AffineFrame.apart _ _ _ _ _ (Or.inl (by omega)),AffineFrame.apart _ _ _ _ _ (Or.inl (by omega))]
    exact roundtrip _ _ _
  · unfold load
    rw [AffineFrame.apart _ _ _ _ _ (Or.inl (by omega))]
    exact roundtrip _ _ _

theorem triple_out (m : Stack) (q x y z i : Nat) (sep : i < q ∨ q+24 ≤ i) :
    triple m q x y z i = m i := by
  simp (disch := simp only [CompactFields.width];omega) only [triple,WideStack.outside]

theorem keep {t : Stack} (x : Initial disk s cache f a sigp tx sig)
    (room : Reservation s cache f sigp tx p)
    (outside : ∀ i, (i < f ∨ f+1056 ≤ i) → (i < p ∨ p+128 ≤ i) → t i = m i) :
    Prefix.Borrow s f sigp tx m t :=
  ⟨fun i lo hi => outside i (by have := x.away;omega) (by have := room.code;omega),
   fun i lo hi => outside i (by have := x.descApart;omega) (by have := room.desc;omega),
   fun i lo hi => outside i (by have := x.sigApart;omega) (by have := room.signature;omega)⟩

theorem fee_ok (x : Initial disk s cache f a sigp tx sig)
    (arg : Entry.Called s (f+560) a b) : Prefix.Fee s f sigp tx b (fee b) := by
  refine ⟨rfl,rfl,fun _ _ _ => rfl,x.borrow ?_,?_⟩
  · intro i h
    exact WideStack.outside _ _ _ _ (by rw [arg.slot];change _ ∨ _+1 ≤ _;omega)
  · simp [fee,reply,WideStack.put]

theorem witness_ok (x : Initial disk s cache f a sigp tx sig)
    (room : Reservation s cache f sigp tx p) (size : k.length = 32)
    (arg : Prefix.Called s f sigp tx a b) :
    Witness s f sigp tx b (witness b p k) p.toUInt64 k := by
  have atSlot : (b.reg 8).toNat = f+816 := by
    have := x.fits
    rw [arg.x8,GuardPowerBytes.repr (by omega)]
  have sep := room.stack
  have fit := room.fits
  have addr : p.toUInt64.toNat = p := GuardPowerBytes.repr (by omega)
  let q := (b.reg 8).toNat
  let t := triple (put b.mem p k) q 2 p 32
  have words := triples (put b.mem p k) q 2 p 32
  have prior (u : Nat) (hi : u+8 ≤ q+24) :
      load (witness b p k).mem u = load t u := by
    change load (put t (q+24) [0]) u = _
    rw [load,AffineFrame.apart _ _ _ _ _ (Or.inl hi)]
    rfl
  have far (i : Nat) (h : i < q ∨ q+25 ≤ i) :
      (witness b p k).mem i = put b.mem p k i := by
    change put t (q+24) [0] i = _
    rw [WideStack.outside _ _ _ _ (by change _ ∨ _+1 ≤ _;omega)]
    exact triple_out _ _ _ _ _ _ (by omega)
  refine ⟨⟨rfl,rfl,fun _ _ _ => rfl,keep x room ?_⟩,
    (prior q (by omega)).trans words.1,(prior (q+8) (by omega)).trans words.2.1,
    (prior (q+16) (by omega)).trans words.2.2,?_,by omega,by omega,?_⟩
  · intro i h j
    exact (far i (by dsimp only [q];omega)).trans
      (WideStack.outside _ _ _ _ (by rw [size];omega))
  · simp [witness,reply,WideStack.put]
  · rw [addr]
    exact (PayloadNative.read (fun i lo hi => far i (by dsimp only [q];omega))).trans
      (AffineFrame.read _ _ _ _ size)

#print axioms triples
#print axioms triple_out
#print axioms keep
#print axioms fee_ok
#print axioms witness_ok
end Fastpq.Security.AuthorityNative.Answers
