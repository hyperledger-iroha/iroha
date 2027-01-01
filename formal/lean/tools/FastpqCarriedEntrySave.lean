import FastpqCarriedEntryCode

/-! Save all twelve nonvolatile-register and link words, then read
the transaction through the updated memory. The descriptor fits
without wrapping and is disjoint from the saved pairs. -/
namespace Fastpq.Security.CarriedNative.Entry
open GuardSave (CPU Bank set)
open WideStack (Stack)
open DeployFlow.Digest (load)
open ReturnSave (store)
set_option maxHeartbeats 1000000
set_option maxRecDepth 16000

def save (m : Stack) (p : Nat) (r : Bank) :=
  let t := store m (p+208) (r 28,r 27)
  let t := store t (p+224) (r 26,r 25)
  let t := store t (p+240) (r 24,r 23)
  let t := store t (p+256) (r 22,r 21)
  let t := store t (p+272) (r 20,r 19)
  store t (p+288) (r 29,r 30)

structure Saved (m : Stack) (p : Nat) (r : Bank) : Prop where
  saved28 : load m (p+208) = r 28
  saved27 : load m (p+216) = r 27
  saved26 : load m (p+224) = r 26
  saved25 : load m (p+232) = r 25
  saved24 : load m (p+240) = r 24
  saved23 : load m (p+248) = r 23
  saved22 : load m (p+256) = r 22
  saved21 : load m (p+264) = r 21
  saved20 : load m (p+272) = r 20
  saved19 : load m (p+280) = r 19
  saved29 : load m (p+288) = r 29
  saved30 : load m (p+296) = r 30

theorem saved (m : Stack) (p : Nat) (r : Bank) : Saved (save m p r) p r := by
  let t := save m p r
  have eq :
      ReturnSave.load t (p+208) = (r 28,r 27) ∧ ReturnSave.load t (p+224) = (r 26,r 25) ∧
      ReturnSave.load t (p+240) = (r 24,r 23) ∧ ReturnSave.load t (p+256) = (r 22,r 21) ∧
      ReturnSave.load t (p+272) = (r 20,r 19) ∧ ReturnSave.load t (p+288) = (r 29,r 30) := by
    simp (disch := omega) only [t,save,ReturnSave.disjoint,ReturnSave.stored,and_self]
  obtain ⟨a,b,c,d,e,f⟩ := eq
  have u := AuthorityNative.Decode.read_pair a
  have v := AuthorityNative.Decode.read_pair b
  have w := AuthorityNative.Decode.read_pair c
  have x := AuthorityNative.Decode.read_pair d
  have y := AuthorityNative.Decode.read_pair e
  have z := AuthorityNative.Decode.read_pair f
  exact ⟨u.1,u.2,v.1,v.2,w.1,w.2,x.1,x.2,y.1,y.2,z.1,z.2⟩

theorem outside (m : Stack) (p : Nat) (r : Bank) (i : Nat) (h : i < p+208 ∨ p+304 ≤ i) :
    save m p r i = m i := by
  simp (disch := simp only [CompactFields.width];omega) only
    [save,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

def pushed (a : CPU) (p : Nat) : State :=
  let r := set (set a.reg 29 (p+288).toUInt64) 9 0
  ⟨⟨p,a.pc+60,r,save a.mem p a.reg⟩,false⟩

variable {a : CPU} {p : Nat}

theorem address {r : UInt64} (fits : r.toNat+472 ≤ 2^64) (off : Nat) (small : off < 472) :
    addr r off = r.toNat+off := Nat.mod_eq_of_lt (by omega)

theorem readWord (sep : (a.reg 0).toNat+472 ≤ p ∨ p+800 ≤ (a.reg 0).toNat)
    (off : Nat) (hi : off+8 ≤ 472) :
    load (save a.mem p a.reg) ((a.reg 0).toNat+off) = load a.mem ((a.reg 0).toNat+off) := by
  unfold load
  rw [PayloadNative.read (p:=(a.reg 0).toNat+off) (n:=8)
    (fun i lo hi => outside a.mem p a.reg i (by omega))]

theorem single_after (sep : (a.reg 0).toNat+472 ≤ p ∨ p+800 ≤ (a.reg 0).toNat)
    (single : Single a) : Single (pushed a p).cpu :=
  ⟨(outside a.mem p a.reg ((a.reg 0).toNat+416) (by omega)).trans single.tag,
   (outside a.mem p a.reg ((a.reg 0).toNat+417) (by omega)).trans single.alg,
   by
     change ((save a.mem p a.reg ((a.reg 0).toNat+308)).toNat/8)%4 = 0
     rw [outside _ _ _ _ (by omega)]
     exact single.classId,
   (readWord sep 392 (by decide)).trans single.bundle⟩

theorem opened (stack : a.sp = p+304) (fits : (a.reg 0).toNat+472 ≤ 2^64)
    (h : Single (pushed a p).cpu) : opening.foldl step ⟨a,false⟩ = pushed a p := by
  have tag : save a.mem p a.reg ((a.reg 0).toNat+416) = 0 := h.tag
  have atByte : addr (a.reg 0) 416 = _ := address fits 416 (by decide)
  unfold save at tag
  simp only [opening,List.foldl_cons,List.foldl_nil,step,GuardSave.step,stack,Nat.add_sub_cancel,
    GuardSave.set,Nat.reduceEqDiff,↓reduceIte,atByte,tag,pushed]
  rfl

#print axioms saved
#print axioms outside
#print axioms address
#print axioms readWord
#print axioms single_after
#print axioms opened
end Fastpq.Security.CarriedNative.Entry
