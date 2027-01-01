import FastpqAuthorityAnswers

/-! For an arbitrary admission input, exhibit matching open replies at
each call. The parser reply allocates a tagged key independently of the
borrowed witness. An actual comparison can therefore read both regions.
No property of the key is needed beyond its width. -/
namespace Fastpq.Security.AuthorityNative
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open DeployFlow.Digest (load)
open Answers (fee witness parser)
set_option maxHeartbeats 920000
set_option maxRecDepth 14000

variable {disk : Stack} {s cache f p : Nat} {a b c d : CPU} {sigp tx : UInt64} {sig k : Bytes}

private theorem parser_ok (x : Initial disk s cache f a sigp tx sig)
    (room : Reservation s cache f sigp tx p) (size : k.length = 32)
    (arg : Bridge.Called s f c d p.toUInt64 tx) :
    let e := parser d p k
    Parser s f sigp tx d e ∧ Gate.Valid e ∧ (Gate.pointer e).toNat+33 ≤ 2^64 ∧
    ((Gate.pointer e).toNat+33 ≤ f+560-64-528-2576 ∨ f+1056 ≤ (Gate.pointer e).toNat) ∧
    Compare.Away cache ((Gate.pointer e).toNat+1) ∧ Compare.Away cache (e.reg 23).toNat ∧
    get e.mem (Gate.pointer e).toNat 33 = 0 :: k := by
  let e := parser d p k
  let t := put d.mem (p+64) (0::k)
  let q := (d.reg 8).toNat
  have atSlot : q = f+472 := by
    have := x.fits
    unfold q
    rw [arg.x8,GuardPowerBytes.repr (by omega)]
  have sp : e.sp+8 = q := by change d.sp+8 = q;rw [arg.sp,atSlot]
  have sep := room.stack
  have plt := room.platform
  have fit := room.fits
  have addr : p.toUInt64.toNat = p := GuardPowerBytes.repr (by omega)
  have wp : (d.reg 1).toNat = p := by rw [arg.x1,addr]
  have x23 : (e.reg 23).toNat = p := by change (d.reg 23).toNat = _;rw [arg.x23,addr]
  have words : load e.mem q = 0xfffffffffffffffe ∧ load e.mem (q+8) = (p+64).toUInt64 ∧
      load e.mem (q+16) = 33 := Answers.triples t q 0xfffffffffffffffe (p+64) 33
  have ptr : (Gate.pointer e).toNat = p+64 := by
    rw [Gate.pointer,show e.sp+16 = q+8 by omega,words.2.1,GuardPowerBytes.repr (by omega)]
  have far (i : Nat) (h : i < q ∨ q+24 ≤ i) : e.mem i = t i :=
    Answers.triple_out _ _ _ _ _ _ h
  have quiet (i : Nat) (u : i < q ∨ q+24 ≤ i) (v : i < p+64 ∨ p+97 ≤ i) :
      e.mem i = d.mem i := (far i u).trans (WideStack.outside _ _ _ _
        (by rw [List.length_cons,size];omega))
  have bytes : get e.mem (p+64) 33 = 0::k :=
    (PayloadNative.read (fun i lo hi => far i (by omega))).trans
      (AffineFrame.read _ _ _ _ (by rw [List.length_cons,size]))
  have valid : Gate.Valid e := by
    have kind := congrArg List.head? bytes
    rw [Compare.head] at kind
    refine ⟨?_,?_,?_⟩
    · rw [Gate.codeWord,sp];exact words.1
    · rw [Gate.kind,ptr]
      exact Option.some.inj kind
    · rw [Gate.length,show e.sp+24 = q+16 by omega];exact words.2.2
  have reply : Parser s f sigp tx d e :=
    ⟨⟨rfl,rfl,fun _ _ _ => rfl,Answers.keep x room
      (fun i h j => quiet i (by omega) (by omega))⟩,
      fun i lo hi => quiet i (by omega) (by omega),fun i lo hi => quiet i (by omega) (by omega)⟩
  change Parser s f sigp tx d e ∧ Gate.Valid e ∧ _
  refine ⟨reply,valid,by change (Gate.pointer e).toNat+33 ≤ _;omega,?_,?_,?_,?_⟩
  · rw [ptr];omega
  · rw [ptr];unfold Compare.Away;omega
  · rw [x23];unfold Compare.Away;omega
  · rw [ptr];exact bytes

theorem replies (x : Initial disk s cache f a sigp tx sig) (key : k.length = 32) :
    (∀ b, Entry.Called s (f+560) a b → ∃ c, Prefix.Fee s f sigp tx b c) ∧
    (∀ b, Prefix.Called s f sigp tx a b → ∃ c wp, Witness s f sigp tx b c wp k ∧
      ∀ d, Bridge.Called s f c d wp tx → ∃ e, Parser s f sigp tx d e ∧ Gate.Valid e ∧
        (Gate.pointer e).toNat+33 ≤ 2^64 ∧
        ((Gate.pointer e).toNat+33 ≤ f+560-64-528-2576 ∨ f+1056 ≤ (Gate.pointer e).toNat) ∧
        Compare.Away cache ((Gate.pointer e).toNat+1) ∧ Compare.Away cache (e.reg 23).toNat ∧
        get e.mem (Gate.pointer e).toNat 33 = 0 :: k) := by
  let p := allocate s cache f sigp tx
  have room : Reservation s cache f sigp tx p := reserved s cache f sigp tx
  exact ⟨fun b arg => ⟨fee b,Answers.fee_ok x arg⟩,fun b arg =>
    ⟨witness b p k,p.toUInt64,Answers.witness_ok x room key arg,
      fun d br => ⟨parser d p k,parser_ok x room key br⟩⟩⟩

#print axioms replies
end Fastpq.Security.AuthorityNative
