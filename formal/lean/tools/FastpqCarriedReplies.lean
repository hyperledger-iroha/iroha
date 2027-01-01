import FastpqCarriedInvoke

/-! Consistency of the open call contracts. Both replies write through
the indirect result pointer. The account reply can carry any tag byte
and any 50-byte value while preserving the borrowed inputs. -/
namespace Fastpq.Security.CarriedNative.Replies
open GuardSave (CPU)
open WideStack (Stack get put)
open NoritoProof (Bytes)
open AuthorityNative (Initial)
set_option maxHeartbeats 840000
set_option maxRecDepth 16000

variable {disk : Stack} {s cache f : Nat} {a b : CPU}
    {sigp tx wp : UInt64} {sig k : Bytes}

private theorem stable {m n t : Stack} (l : Layout f m tx wp k)
    (quiet : ∀ i, i < f ∨ f+1056 ≤ i → t i = n i) : Stable tx wp n t := by
  have record := l.apart
  have key := l.outside
  exact ⟨fun i lo hi => quiet i (by omega),fun i lo hi => quiet i (by omega)⟩

theorem fee (x : Initial disk s cache f a sigp tx sig) (l : Layout f a.mem tx wp k)
    (first : AuthorityNative.Entry.Called s (f+560) a b) :
    ∃ c, AuthorityNative.Prefix.Fee s f sigp tx b c ∧ Stable tx wp b.mem c.mem := by
  refine ⟨AuthorityNative.Answers.fee b,AuthorityNative.Answers.fee_ok x first,stable l ?_⟩
  intro i sep
  exact WideStack.outside _ _ _ _ (by rw [first.slot];change _ ∨ _+1 ≤ _;omega)

def reply (b : CPU) (tag : UInt8) (id : Bytes) : CPU :=
  let p := (b.reg 8).toNat
  let m := put (put b.mem p [tag]) (p+1) id
  AuthorityNative.Answers.reply b m

theorem possible (x : Initial disk s cache f a sigp tx sig) (arg : Arguments s f tx wp k b)
    (tag : UInt8) (id : Bytes) (width : id.length = 50) :
    ∃ c, Answer s f sigp tx wp b c ∧ c.mem (f+360) = tag ∧ get c.mem (f+361) 50 = id := by
  let p := (b.reg 8).toNat
  let c := reply b tag id
  have slot : p = f+360 := by
    have := x.fits
    rw [show p = (b.reg 8).toNat by rfl,arg.dst,GuardPowerBytes.repr (by omega)]
  have quiet (i : Nat) (sep : i < p ∨ p+51 ≤ i) : c.mem i = b.mem i := by
    change put (put b.mem p [tag]) (p+1) id i = _
    rw [WideStack.outside _ _ _ _ (by rw [width];omega)]
    exact WideStack.outside _ _ _ _ (by change _ ∨ p+1 ≤ _;omega)
  have far (i : Nat) (sep : i < f ∨ f+1056 ≤ i) : c.mem i = b.mem i :=
    quiet i (by omega)
  refine ⟨c,⟨⟨rfl,fun _ _ _ => rfl,fun i lo hi => quiet i (by omega),x.borrow far,
    stable arg.layout far⟩,rfl⟩,?_,?_⟩
  · rw [← slot]
    change put (put b.mem p [tag]) (p+1) id p = tag
    rw [WideStack.outside _ _ _ _ (by omega)]
    simp [put]
  · rw [show f+361 = p+1 by omega]
    exact AffineFrame.read _ _ _ _ width

#print axioms fee
#print axioms possible
end Fastpq.Security.CarriedNative.Replies
