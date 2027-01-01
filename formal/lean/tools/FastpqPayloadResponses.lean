import FastpqPayloadEncoder
import FastpqPayloadMiddleMemory

/-! The two response contracts have witnesses for every allowed
input. These witnesses model memory and return registers. They neither
execute the encoder or memcpy nor establish which writes the encoder
makes for a given transaction. -/
namespace Fastpq.Security.PayloadNative
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DecoderRefinement (writeLE)
open DeployFlow.Digest (load)
open PaymentDigest (payment)
set_option maxRecDepth 23000
set_option maxHeartbeats 970000

def writeState (m : Stack) (f : Nat) (st : HashWriter.State BlakeCore.Digest) : Stack :=
  let t := put m f (Init.chain st.chain)
  let t := put t (f+64) (writeLE 8 st.count)
  let t := put t (f+72) st.pending
  let t := put t (f+200) [st.pending.length.toUInt8]
  put t (f+208) [255]

theorem written (m : Stack) (f : Nat) (st : HashWriter.State BlakeCore.Digest)
    (fit : st.pending.length ≤ 128) :
    let t := writeState m f st
    Writer.Represents t f st ∧ t (f+208) = 255 ∧
      ∀ i, i < f ∨ f+209 ≤ i → t i = m i := by
  have width : (Init.chain st.chain).length = 64 := by simp [Init.chain]
  have rd (u : Stack) (p : Nat) (bs : Bytes) :
      get (put u p bs) p bs.length = bs := AffineFrame.read _ _ _ _ rfl
  have single (u : Stack) (p : Nat) (x : UInt8) : put u p [x] p = x := by simp [WideStack.put]
  refine ⟨⟨?_,?_,?_,?_⟩,?_,?_⟩
  · simp (disch := first | omega | simp only [List.length_cons,List.length_nil,CompactFields.width];omega) only
      [writeState,AffineFrame.apart,AffineFrame.read _ _ _ _ width]
  · simp (disch := first | omega | simp only [List.length_cons,List.length_nil];omega) only
      [writeState,load,AffineFrame.apart,AffineFrame.read _ _ _ _ (CompactFields.width ..)]
    rw [DeployDalekMemory.littleWord]
    apply UInt64.toNat_inj.mp
    simp only [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_mod]
  · rw [writeState,WideStack.outside _ _ _ _ (Or.inl (by omega)),single]
    simp only [Nat.toUInt8,UInt8.toNat_ofNat',Nat.mod_eq_of_lt (show st.pending.length < 256 by omega)]
  · simp (disch := omega) only [writeState,AffineFrame.apart,rd]
  · exact single _ _ _
  · intro i away
    simp (disch := first | omega | simp only [List.length_cons,List.length_nil,CompactFields.width,width];omega)
      only [writeState,WideStack.outside]

variable {disk : Stack} {s cache f : Nat} {a b call : CPU} {kp sigp tx : UInt64} {k sig : Bytes}

theorem encoded_exists (x : Start disk s cache f a kp sigp tx k sig)
    (e : Encoder disk s cache f b kp sigp tx k sig) (ws : List Bytes) :
    ∃ c, Encoded s f kp sigp tx b c ws := by
  obtain ⟨state,tag,same⟩ := written b.mem f (HashWriter.feed payment ws) (bound ws)
  have := x.fits
  refine ⟨{b with pc := (b.reg 30).toNat,mem := writeState b.mem f (HashWriter.feed payment ws)},
    ⟨rfl,rfl,fun _ _ _ => rfl,x.keep (fun i h => same i (by omega))⟩,?_,?_⟩
  · rw [e.result,GuardPowerBytes.repr (by omega)]
    exact tag
  · rw [e.writer,GuardPowerBytes.repr (by omega)]
    exact state

def copiedReply (call : CPU) : CPU :=
  let bs := get call.mem (call.reg 1).toNat (call.reg 2).toNat
  {call with pc := (call.reg 30).toNat,mem := put call.mem (call.reg 0).toNat bs}

theorem reply_exists (init : Middle.Issued s b call) (bound : Middle.used b ≤ 128)
    (off : b.sp+336 ≤ s+0x100000000 ∨ s+0x118d08000 ≤ b.sp) :
    ∃ ret, Middle.Reply call ret ∧ ∀ i, i < b.sp → ret.mem i = call.mem i := by
  have same (i : Nat) (away : i < (call.reg 0).toNat ∨
      (call.reg 0).toNat+(call.reg 2).toNat ≤ i) : (copiedReply call).mem i = call.mem i :=
    WideStack.outside _ _ _ _ (by simpa [WideStack.get] using away)
  refine ⟨copiedReply call,⟨rfl,rfl,fun _ _ _ => rfl,
    AffineFrame.read _ _ _ _ (by simp [WideStack.get]),fun i _ hi => same i hi,?_⟩,?_⟩
  · intro i lo hi
    rw [init.pc] at lo hi
    exact same i (by rw [init.x0,init.x2];omega)
  · intro i hi
    exact same i (Or.inl (by rw [init.x0];omega))

#print axioms written
#print axioms encoded_exists
#print axioms reply_exists
end Fastpq.Security.PayloadNative
