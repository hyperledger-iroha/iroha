import FastpqChallengeMachine
import FastpqChallengeStack

/-! Relate the verifier's borrowed byte arguments to the register moves
and the derived hash. The compressed key starts 64 bytes into the key
object. Its two affine coordinates precede the encoding. The caller
owns the three input regions for the duration of verification. -/
namespace Fastpq.Security.ChallengeInputs
open SignatureInput
open ScalarMachine (Caller)
open WideStack (Stack get put)
open AffineFrame (apart read)
open NoritoProof (Bytes)
open IteratorMapping (Process)
open DecoderRefinement (writeLE)
set_option maxRecDepth 8192
set_option maxHeartbeats 1250000

def below (a : Caller) (r off len : Nat) :=
  (a.reg r).toNat+off+len ≤ a.sp-1344 ∨ a.sp ≤ (a.reg r).toNat ∧ (a.reg r).toNat+off+len ≤ 2^64

structure Borrow (a : Caller) (s : Stack) (sig key msg : Bytes) : Prop where
  room : ChallengeStack.Room a
  keyRegion : below a 0 0 96
  signatureRegion : below a 1 0 64
  messageRegion : below a 2 0 32
  length : (a.reg 3).toNat = 32
  signature : get s (a.reg 1).toNat 64 = sig
  encoded : get s ((a.reg 0).toNat+64) 32 = key
  message : get s (a.reg 2).toNat 32 = msg

def caller : Caller := ⟨65536,by decide,by decide,by decide,fun i =>
  match i with
  | 0 => 4096
  | 1 => 8192
  | 2 => 12288
  | 3 => 32
  | _ => 0⟩

def place (s : Stack) (sig key msg : Bytes) := put (put (put s 4160 key) 8192 sig) 12288 msg

theorem available (s : Stack) (sig key msg : Bytes) (n : sig.length = 64)
    (k : key.length = 32) (m : msg.length = 32) :
    Borrow caller (place s sig key msg) sig key msg := by
  refine ⟨by unfold ChallengeStack.Room caller; simp,
    Or.inl (by decide),Or.inl (by decide),Or.inl (by decide),rfl,?_,?_,?_⟩
  · change get (place s sig key msg) 8192 64 = _
    rw [place,apart _ _ _ _ _ (Or.inl (by decide)),read _ _ _ _ n]
  · change get (place s sig key msg) 4160 32 = _
    rw [place,apart _ _ _ _ _ (Or.inl (by decide)),apart _ _ _ _ _ (Or.inl (by decide)),read _ _ _ _ k]
  · exact read _ 12288 _ _ m

def load (a : Caller) (s : Stack) : Bytes × Bytes × Bytes :=
  let x19 := (a.reg 1).toNat
  let x20 := (a.reg 0).toNat
  let x21 := (a.reg 3).toNat
  let x22 := (a.reg 2).toNat
  (get s x19 64,get s (x20+64) 32,get s x22 x21)

theorem loaded {a s sig key msg} (h : Borrow a s sig key msg) :
    load a s = (sig,key,msg) := by
  simp only [load,h.length,h.signature,h.encoded,h.message]

def hash (m : Process) (slide : Nat) (a : Caller) (s : Stack) (sig key msg : Bytes) :=
  ChallengeMachine.invoke m slide (ChallengeStack.view a s sig) (sig.take 32) key msg

def entered (m : Process) (slide : Nat) (a : Caller) (s : Stack) :=
  let (sig,key,msg) := load a s
  hash m slide a s sig key msg

structure Receipt (a : Caller) (s : Stack) (sig key msg block : Bytes) (t : Sha.State) : Prop where
  padded : block = Sha.pad (sig.take 32 ++ key ++ msg)
  digest : WideStack.lanes t = Sha.digest (sig.take 32 ++ key ++ msg)
  saved : get (ChallengeStack.serialized a s sig block t) (WideStack.sp a) 32 = sig.drop 32
  input : get (ChallengeStack.serialized a s sig block t) (WideStack.src a) 64 =
    Sha.digest (sig.take 32 ++ key ++ msg)
  output : get (ChallengeStack.serialized a s sig block t) (WideStack.dst a) 32 = List.replicate 32 0

variable {m : Process} {slide : Nat}

theorem receipt (h : ContextLink.Mapped m slide) (v : ScalarLink.Valid slide)
    (a : Caller) (s : Stack) (sig key msg : Bytes) (n : sig.length = 64)
    (k : key.length = 32) (w : msg.length = 32) :
    ∃ block t, hash m slide a s sig key msg = some (block,t) ∧ Receipt a s sig key msg block t := by
  obtain ⟨t,ok,digest⟩ := ChallengeMachine.receipt h v (ChallengeStack.view a s sig)
    (sig.take 32) key msg (by simp [n]) k w
  let block := Sha.pad (sig.take 32 ++ key ++ msg)
  obtain ⟨input,out⟩ := ChallengeStack.ready a s sig block t
  exact ⟨block,t,ok,rfl,digest,ChallengeStack.preserved a s sig block t n,input.trans digest,out⟩

theorem borrowed (h : ContextLink.Mapped m slide) (v : ScalarLink.Valid slide)
    {a s sig key msg} (args : Borrow a s sig key msg) :
    ∃ block t, entered m slide a s = some (block,t) ∧ Receipt a s sig key msg block t := by
  have n : sig.length = 64 := by rw [← args.signature];simp [WideStack.get]
  have k : key.length = 32 := by rw [← args.encoded];simp [WideStack.get]
  have w : msg.length = 32 := by rw [← args.message];simp [WideStack.get]
  rw [entered,loaded args]
  exact receipt h v a s sig key msg n k w

end Fastpq.Security.ChallengeInputs
