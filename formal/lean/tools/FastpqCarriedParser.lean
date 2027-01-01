import FastpqCarriedLayout

/-! Construct a successful raw-key parser reply for a borrowed key already
located at the transaction's original pointer. This establishes consistency
of the response contract without prescribing how the parser executes. -/
namespace Fastpq.Security.CarriedNative.Parser
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open AuthorityNative
set_option maxHeartbeats 900000
set_option maxRecDepth 16000

/-- A 32-byte key cannot intersect both 33-byte slots at offsets 0 and 64. -/
def choose (p w : Nat) : Nat := if p+33 ≤ w then p else p+64

theorem separate (p w : Nat) :
    p ≤ choose p w ∧ choose p w + 33 ≤ p+128 ∧
      (choose p w + 33 ≤ w ∨ w+32 ≤ choose p w) := by
  unfold choose
  split <;> omega

def respond (d : CPU) (r : Nat) (k : Bytes) : CPU :=
  let m := put d.mem r (0::k)
  Answers.reply d (Answers.triple m (d.reg 8).toNat 0xfffffffffffffffe r 33)

theorem possible {disk : Stack} {s cache f : Nat} {a c d : CPU}
    {sigp tx wp : UInt64} {sig k : Bytes}
    (x : AuthorityNative.Initial disk s cache f a sigp tx sig)
    (layout : Layout f a.mem tx wp k) (size : k.length = 32)
    (away : AuthorityNative.Compare.Away cache wp.toNat)
    (arg : AuthorityNative.Bridge.Called s f c d wp tx) :
    ∃ e, AuthorityNative.Parser s f sigp tx d e ∧ Gate.Valid e ∧
      (Gate.pointer e).toNat+33 ≤ 2^64 ∧
      ((Gate.pointer e).toNat+33 ≤ f+560-64-528-2576 ∨ f+1056 ≤ (Gate.pointer e).toNat) ∧
      AuthorityNative.Compare.Away cache ((Gate.pointer e).toNat+1) ∧
      AuthorityNative.Compare.Away cache (e.reg 23).toNat ∧
      get e.mem (Gate.pointer e).toNat 33 = 0 :: k := by
  let p := AuthorityNative.allocate s cache f sigp tx
  have room : AuthorityNative.Reservation s cache f sigp tx p :=
    AuthorityNative.reserved s cache f sigp tx
  let r := choose p wp.toNat
  have sep : p ≤ r ∧ r+33 ≤ p+128 ∧ (r+33 ≤ wp.toNat ∨ wp.toNat+32 ≤ r) :=
    separate p wp.toNat
  let e := respond d r k
  let t := put d.mem r (0::k)
  let q := (d.reg 8).toNat
  have atSlot : q = f+472 := by
    have := x.fits
    unfold q
    rw [arg.x8,GuardPowerBytes.repr (by omega)]
  have sp : e.sp+8 = q := by change d.sp+8 = q;rw [arg.sp,atSlot]
  have stack := room.stack
  have fit := room.fits
  have words : load e.mem q = 0xfffffffffffffffe ∧ load e.mem (q+8) = r.toUInt64 ∧
      load e.mem (q+16) = 33 := Answers.triples t q 0xfffffffffffffffe r 33
  have ptr : (Gate.pointer e).toNat = r := by
    rw [Gate.pointer,show e.sp+16 = q+8 by omega,words.2.1,GuardPowerBytes.repr (by omega)]
  have far (i : Nat) (h : i < q ∨ q+24 ≤ i) : e.mem i = t i :=
    Answers.triple_out _ _ _ _ _ _ h
  have quiet (i : Nat) (u : i < q ∨ q+24 ≤ i) (v : i < r ∨ r+33 ≤ i) :
      e.mem i = d.mem i := (far i u).trans (WideStack.outside _ _ _ _
        (by rw [List.length_cons,size];exact v))
  have bytes : get e.mem r 33 = 0::k :=
    (PayloadNative.read (fun i lo hi => far i (by omega))).trans
      (AffineFrame.read _ _ _ _ (by rw [List.length_cons,size]))
  have valid : Gate.Valid e := by
    have kind := congrArg List.head? bytes
    rw [AuthorityNative.Compare.head] at kind
    refine ⟨?_,?_,?_⟩
    · rw [Gate.codeWord,sp];exact words.1
    · rw [Gate.kind,ptr]
      exact Option.some.inj kind
    · rw [Gate.length,show e.sp+24 = q+16 by omega];exact words.2.2
  have reply : AuthorityNative.Parser s f sigp tx d e := by
    refine ⟨⟨rfl,rfl,fun _ _ _ => rfl,Answers.keep x room
      (fun i h j => quiet i (by omega) (by omega))⟩,
      fun i lo hi => quiet i (by omega) (by omega),?_⟩
    intro i lo hi
    rw [arg.x1] at lo hi
    have := layout.outside
    exact quiet i (by omega) (by omega)
  refine ⟨e,reply,valid,?_,?_,?_,?_,?_⟩
  · rw [ptr];omega
  · rw [ptr];omega
  · rw [ptr]
    have := room.platform
    unfold AuthorityNative.Compare.Away
    omega
  · change AuthorityNative.Compare.Away cache (d.reg 23).toNat
    rw [arg.x23]
    exact away
  · rw [ptr];exact bytes

#print axioms separate
#print axioms possible
end Fastpq.Security.CarriedNative.Parser
