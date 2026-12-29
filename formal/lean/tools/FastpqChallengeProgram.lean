import FastpqContextFrame
import FastpqCompressMachine
import FastpqContextStubs

/-! The 66-word call sequence in Graviola's Ed25519 verifier.
The model specializes the ABI to the three borrowed slices: X19 points
to the signature, X20+64 to the stored encoding of the public key,
and X22 to the message of length X21. All stack indices are relative
to the caller's SP. -/
namespace Fastpq.Security.ChallengeProgram
open NoritoProof (Bytes)
open WideStack (Stack get put)
open SignatureInput
open ChallengeLink (entry text iv)
set_option maxRecDepth 32768
set_option maxHeartbeats 1800000

structure Calls where
  seed : Nat
  first : Nat
  second : Nat
  third : Nat
  pad : Nat
  compress : Nat

def targets (slide : Nat) : Calls :=
  ⟨slide+iv,slide+ChallengeLink.update,slide+ChallengeLink.update,
    slide+ChallengeLink.update,slide+ChallengeLink.pad,slide+ChallengeLink.compressor⟩

/-- Check the straight-line blocks, including register transfers. Resolve
the four IV loads and each of the five calls from its own PC. -/
def decode (slide : Nat) (ws : List Nat) : Option Calls := do
  guard (ws = text)
  let [p,q,r,s] := [5,7,10,12].map (ChallengeLink.literal slide) | none
  guard (q = p+16 ∧ r = p+32 ∧ s = p+48)
  let [a,b,c,d,e] := [19,23,27,57,65].map (ChallengeLink.destination slide) | none
  return ⟨p,a,b,c,d,e⟩

theorem decoded {slide : Nat} (v : ScalarLink.Valid slide) :
    decode slide text = some (targets slide) := by
  rw [decode,ChallengeLink.literals v,ChallengeLink.destinations]
  simp only [guard,↓reduceIte,bind,Option.bind_some,pure]
  rfl

/-- ADDs at 16, 20, 24 set X0 to the same context. The fourth
argument is the ABI length of the final borrowed slice. -/
def beginFrame (s : Stack) (seed : List Nat) :=
  let m := ContextFrame.init s (seed.map Nat.toUInt8)
  (WideStack.get m 160 128,DecoderRefinement.little (WideStack.get m 288 8))

theorem begin_eq (s : Stack) :
    beginFrame s ChallengeLink.ivBytes = (List.replicate 128 0,0) := by
  change (WideStack.get (ContextFrame.initial s) 160 128,_) = _
  rw [(ContextFrame.empty s).2.1]
  rfl

structure Pending where
  chaining : List UInt64
  buf : Bytes
  used : Nat
  trailer : Bytes

def finishFrame (s : Stack) (seed : List Nat) (buf : Bytes) (used : Nat) : Pending :=
  let m := ContextFrame.init s (seed.map Nat.toUInt8)
  let t := ContextFrame.copy (ContextFrame.update m buf used)
  let (x10,x8) := ContextFrame.counters t
  let bytes := ContextFrame.suffix x10 x8
  let u := put t 32 bytes
  ⟨ContextFrame.words t,get t 368 128,x10,get u 32 16⟩

def ivWords := let t := Sha.iv; [t.a,t.b,t.c,t.d,t.e,t.f,t.g,t.h]

theorem finish_eq (s : Stack) (buf : Bytes) (n : buf.length = 128) :
    finishFrame s ChallengeLink.ivBytes buf 96 =
      ⟨ivWords,buf,96,(DecoderRefinement.writeLE 16 768).reverse⟩ := by
  obtain ⟨a,b,c⟩ := ContextFrame.fields s buf n
  unfold finishFrame
  simp only [ContextFrame.initial] at a b c
  simp only [a,b,c,ContextFrame.length_field]
  rw [AffineFrame.read _ _ _ _ (by rfl)]
  rfl

/-- The tag is loaded at SP+512. CSEL sets X2 from the tag and ADD
advances X1 past the tag. X0 points to the copied chaining state. -/
def select (out : Bytes) : Option Bytes := do
  let tag ← out.head?
  let n := if tag ≠ 0 then 256 else 128
  guard (1+n ≤ out.length)
  return (out.drop 1).take n

theorem selected (raw : Bytes) (len : raw.length = 96) :
    select (0 :: (raw ++ [128] ++ List.replicate 15 0 ++ (DecoderRefinement.writeLE 16 768).reverse)) =
      some (Sha.pad raw) := by
  have eq : raw ++ [128] ++ List.replicate 15 0 ++ (DecoderRefinement.writeLE 16 768).reverse =
      Sha.pad raw := by
    simp only [Sha.pad,List.append_assoc]
    rfl
  rw [eq]
  have sz := (Sha.padded raw len).1
  simp [select,sz,List.take_of_length_le (Nat.le_of_eq sz)]
  rfl

def state : List UInt64 → Option Sha.State
  | [a,b,c,d,e,f,g,h] => some ⟨a,b,c,d,e,f,g,h⟩
  | _ => none

theorem initial_state : state ivWords = some Sha.iv := by rfl

end Fastpq.Security.ChallengeProgram
