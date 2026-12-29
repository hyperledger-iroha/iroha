import FastpqGuardSave
import FastpqKeyMachine

/-! At the first BL the caller has saved four pairs and retained all
three slice arguments. Put the validator below that frame. The bytes left
by a completed call flow into the remainder of the adapter. -/
namespace Fastpq.Security.GuardBorrow
open ScalarMachine (Caller)
open WideStack (Stack get)
open BorrowedKey (base hold outside)
open GuardSave (Bank set)
open NoritoProof (Bytes)
set_option maxRecDepth 8192
set_option maxHeartbeats 900000

def frame (a : Caller) := base a - 400
def continuation (slide : Nat) := slide + BorrowedLink.entry + 56

/-- MOV X23,X3 through MOV X22,X0, with the link set by BL at 13. -/
def registers (a : Caller) (slide : Nat) : Bank :=
  let r := set a.reg 29 (base a+256).toUInt64
  let r := set (set r 23 (a.reg 3)) 21 (a.reg 2)
  let r := set (set (set r 20 (a.reg 4)) 19 (a.reg 5)) 22 (a.reg 0)
  set r 30 (continuation slide).toUInt64

/-- Execute adapter words 2–12, then resolve the backwards BL at 13.
The callee sees the four saved pairs in the same stack. -/
def call (a : Caller) (s : Stack) (slide : Nat) : Option GuardSave.CPU := do
  let t ← GuardSave.run ⟨a.sp,slide+BorrowedLink.entry+8,a.reg,s⟩
    ((BorrowedLink.borrowed.drop 2).take 11)
  let w ← BorrowedLink.borrowed[13]?
  guard (w/2^26 = 37)
  return {t with pc := BorrowedLink.call t.pc w,reg := set t.reg 30 (t.pc+4).toUInt64}

private theorem prologue :
    ((BorrowedLink.borrowed.drop 2).take 11).mapM GuardSave.decode =
      some [.subSP 272,.stp 24 23 208,.stp 22 21 224,.stp 20 19 240,.stp 29 30 256,
        .addSP 29 256,.mov 23 3,.mov 21 2,.mov 20 4,.mov 19 5,.mov 22 0] := by rfl

theorem called (a : Caller) (s : Stack) (slide : Nat) :
    call a s slide = some ⟨base a,slide+GuardText.validateEntry,registers a slide,
      BorrowedKey.save a s⟩ := by
  rw [call,GuardSave.run,prologue]
  have target : BorrowedLink.call (slide+BorrowedLink.entry+52) BorrowedLink.borrowed[13]! =
      slide+GuardText.validateEntry := (BorrowedLink.targets slide).1
  rw [← target]
  rfl

def Ready (a : Caller) (slide : Nat) : Prop :=
  let r := registers a slide
  (r 30).toNat = continuation slide ∧ (r 29).toNat = base a+256 ∧
  r 23 = (hold a).x23 ∧ r 21 = (hold a).x21 ∧ r 22 = (hold a).x22 ∧
  r 20 = (hold a).x20 ∧ r 19 = (hold a).x19 ∧ r 0 = a.reg 0 ∧
  frame a+400 = base a ∧ frame a-2176 = a.sp-2848 ∧ (frame a+400)%16 = 0 ∧
  frame a+400 < 2^64 ∧ GuardSave.Live r (frame a) slide

theorem ready (a : Caller) (slide : Nat) (deep : 2848 ≤ a.sp)
    (v : ScalarLink.Valid slide) : Ready a slide := by
  have high := a.high
  have align := a.aligned
  have first : base a+272 = a.sp := by unfold base; omega
  have second : frame a+400 = base a := by unfold frame; omega
  have exactWord (n : Nat) (h : n < 2^64) : n.toUInt64.toNat = n := by
    rw [Nat.toUInt64,UInt64.toNat_ofNat',Nat.mod_eq_of_lt h]
  refine ⟨exactWord (continuation slide) ?_,exactWord (base a+256) (by omega),
    rfl,rfl,rfl,rfl,rfl,rfl,second,by omega,by omega,by omega,
    GuardSave.live _ _ _ (by omega) (by omega) v⟩
  have hi := v.2
  unfold ScalarLink.base ScalarLink.span at hi
  unfold continuation BorrowedLink.entry
  omega

/-- The adapter and all nested callees share a 2,848-byte reservation. -/
def Unchanged (a : Caller) (s m : Stack) :=
  ∀ i, i < a.sp-2848 ∨ a.sp ≤ i → m i = s i

theorem saved (a : Caller) (s : Stack) (deep : 2848 ≤ a.sp) :
    Unchanged a s (BorrowedKey.save a s) := by
  intro i h
  have first : base a+272 = a.sp := by unfold base; omega
  simp (disch := simp only [CompactFields.width]; omega) only
    [BorrowedKey.save,ReturnSave.store,ChallengeStack.pair,WideStack.outside]

theorem preserved {a : Caller} {s m : Stack} {sig key msg : Bytes}
    (before : KeyMachine.Before a s sig key msg) (kept : Unchanged a s m) :
    KeyMachine.Before a m sig key msg := by
  have read (r n : Nat) (h : outside a r n) :
      get m (a.reg r).toNat n = get s (a.reg r).toNat n := by
    unfold outside at h
    apply List.map_congr_left
    intro i hi
    have lt := List.mem_range.mp hi
    exact kept _ (by omega)
  exact ⟨before.depth,before.keyLength,before.sigLength,before.msgLength,
    before.keyOutside,before.sigOutside,before.msgOutside,
    (read _ _ before.sigOutside).trans before.signature,
    (read _ _ before.msgOutside).trans before.message,
    (read _ _ before.keyOutside).trans before.keyBytes⟩

def Outside (sp p : Nat) := p+32 ≤ sp-2176 ∨ sp+400 ≤ p

theorem address (a : Caller) (slide : Nat) (deep : 2848 ≤ a.sp) (h : outside a 0 32) :
    Outside (frame a) ((registers a slide) 0).toNat := by
  change Outside (frame a) (a.reg 0).toNat
  unfold outside at h
  unfold Outside frame base
  omega

theorem joined (a : Caller) (s t : Stack) (deep : 2848 ≤ a.sp)
    (h : ∀ i, i < frame a-2176 ∨ frame a+400 ≤ i → t i = BorrowedKey.save a s i) :
    Unchanged a s t := by
  intro i away
  exact (h i (by unfold frame base; omega)).trans (saved a s deep i away)

end Fastpq.Security.GuardBorrow
