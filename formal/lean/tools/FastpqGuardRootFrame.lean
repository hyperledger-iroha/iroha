import FastpqGuardRootExecute

/-! The two calls to strict_point::sqrt reuse one 48-byte Option<Fp>.
A failed probe overwrites the tag only. The first caller tests the
entire tag, the second reads four bytes and tests bit zero. -/
namespace Fastpq.Security.GuardRootFrame
open StrictField (Fp)
open GuardRootCall (Context save saved_outside)
open WideStack (Stack get put)
open DecoderRefinement (writeLE little)
open GuardText (strictEntry)
open GuardRootPlan (caller)
set_option maxRecDepth 24576
set_option maxHeartbeats 220000

/-- The caller decoder links the load to CBZ X8 or TBZ W8,#0. -/
def passed (s : Stack) (site : Nat) : Bool :=
  (caller site).any fun (_,_,_,p,n) =>
    let w := little (get s p n)
    if n = 8 then w != 0 else w%2 != 0

def first (s : Stack) : Bool := passed s 158
def second (s : Stack) : Bool := passed s 182

theorem first_word (s : Stack) : first s = (little (get s 608 8) != 0) := by
  simp only [first,passed,GuardRootPlan.callers.1,Option.any_some,↓reduceIte]

theorem second_word (s : Stack) : second s = (little (get s 608 4)%2 != 0) := by
  simp only [second,passed,GuardRootPlan.callers.2,Option.any_some,Nat.reduceEqDiff,↓reduceIte]

theorem tag (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) :
    get (effect ctx s arg z o) 608 8 = writeLE 8 (if o.isSome then 1 else 0) := by
  cases o <;> rw [effect,publish,AffineFrame.read _ _ _ _ (CompactFields.width ..)] <;> rfl

theorem first_eq (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) :
    first (effect ctx s arg z o) = o.isSome := by
  rw [first_word,tag]
  cases o.isSome <;> decide +kernel

theorem second_eq (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) :
    second (effect ctx s arg z o) = o.isSome := by
  have low (t : Stack) : get t 608 4 = (get t 608 8).take 4 := by rfl
  rw [second_word,low,tag]
  cases o.isSome <;> decide +kernel

theorem payload (ctx : Context) (s : Stack) (arg : Nat) (z r : Fp) :
    get (effect ctx s arg z (some r)) 616 40 = GuardPre.bytes r := by
  rw [effect,publish,AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];decide),raw]

theorem not_written (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    get (effect ctx s arg z none) 616 40 = get s 616 40 := by
  rw [effect,publish,AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];decide),
    keeps_scratch ctx s arg z _ _ (.inr (by decide)),saved_outside _ _ _ _ _ (.inr (by decide))]

/-- Outside the local temporaries, the leaf spill and the output, the two saved
register pairs differ from the caller's entry bytes. -/
theorem beyond (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) (p n : Nat)
    (sep : p+n ≤ 64 ∨ 272 ≤ p) (h : p+n ≤ 608 ∨ 656 ≤ p) :
    get (effect ctx s arg z o) p n = get (save ctx s arg) p n := by
  cases o with
  | none =>
    rw [effect,publish,AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega),
      keeps_scratch ctx s arg z _ _ sep]
  | some x =>
    rw [effect,publish,AffineFrame.apart _ _ _ _ _ (by rw [CompactFields.width];omega),
      GuardPre.write,AffineFrame.apart _ _ _ _ _ (by rw [GuardPre.width];omega),
      keeps_scratch ctx s arg z _ _ sep]

theorem other (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) (p n : Nat)
    (lo : 304 ≤ p) (h : p+n ≤ 608 ∨ 656 ≤ p) :
    get (effect ctx s arg z o) p n = get s p n := by
  rw [beyond _ _ _ _ _ _ _ (.inr (by omega)) h,saved_outside _ _ _ _ _ (.inr lo)]

theorem other_byte (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) (p : Nat)
    (lo : 304 ≤ p) (h : p < 608 ∨ 656 ≤ p) : effect ctx s arg z o p = s p := by
  have eq := other ctx s arg z o p 1 lo (by omega)
  exact (List.cons.inj eq).1

theorem below (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) (p n : Nat)
    (h : p+n ≤ 64) : get (effect ctx s arg z o) p n = get s p n := by
  rw [beyond _ _ _ _ _ _ _ (.inl h) (.inl (by omega)),saved_outside _ _ _ _ _ (.inl (by omega))]

theorem reload_save (ctx : Context) (s : Stack) (arg : Nat) :
    GuardRootCall.reload (save ctx s arg) =
      (((ctx.origin+ctx.reg 29).toUInt64,(GuardRootCall.link ctx arg).toUInt64),
        ((ctx.reg 20).toUInt64,(ctx.reg 19).toUInt64)) :=
  GuardRootCall.reload_save ctx s arg

theorem restored (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) :
    GuardRootCall.reload (effect ctx s arg z o) = GuardRootCall.pairs ctx arg := by
  have eq : GuardRootCall.reload (effect ctx s arg z o) = GuardRootCall.reload (save ctx s arg) := by
    simp (disch := decide) only [GuardRootCall.reload,ReturnSave.load,ChallengeStack.word,beyond]
  exact eq.trans (reload_save ctx s arg)

private theorem slot (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) :
    ReturnSave.load (primary ctx s arg z) 64 =
      ((ctx.origin+arg).toUInt64,(ctx.origin+608).toUInt64) := by
  unfold primary
  have outside (t : Stack) (bs : NoritoProof.Bytes) (p : Nat) (h : 80 ≤ p) :
      ReturnSave.load (put t p bs) 64 = ReturnSave.load t 64 := by
    simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,AffineFrame.apart]
  simp (disch := decide) only [GuardPre.write,outside]
  exact ReturnSave.stored _ _ _

theorem private_slot (ctx : Context) (s : Stack) (arg : Nat) (z : Fp) (o : Option Fp) :
    ReturnSave.load (effect ctx s arg z o) 64 =
      ((ctx.origin+arg).toUInt64,(ctx.origin+608).toUInt64) := by
  have outside (t : Stack) (bs : NoritoProof.Bytes) (p : Nat) (h : 80 ≤ p) :
      ReturnSave.load (put t p bs) 64 = ReturnSave.load t 64 := by
    simp (disch := omega) only [ReturnSave.load,ChallengeStack.word,AffineFrame.apart]
  cases o <;> unfold effect scratch <;> split <;>
    simp (disch := decide) only [publish,secondary,GuardPre.write,outside,slot]

/-- Concrete execution from either strict caller. The return address is
the PC of the tag load, and the borrowed argument remains unchanged. -/
theorem site (ctx : Context) (s : Stack) (arg pc : Nat) (z : Fp) (h : GuardPre.read s arg = some z)
    (which : (arg = 744 ∧ pc = 159) ∨ (arg = 664 ∧ pc = 183)) :
    ∃ t, execute ctx id s arg = some t ∧ invoke ctx s arg = some t ∧
      GuardRootCall.reload t = GuardRootCall.pairs ctx arg ∧
      GuardRootCall.link ctx arg = ctx.slide+strictEntry+4*pc ∧
      get t arg 40 = get s arg 40 ∧
      (if pc = 159 then first t else second t) = (GuardRoot.run z).isSome ∧
      get t 616 40 = ((GuardRoot.run z).map GuardPre.bytes).getD (get s 616 40) := by
  have lo : 656 ≤ arg := by omega
  refine ⟨effect ctx s arg z (GuardRoot.run z),executed ctx s arg z h id (current ctx s arg (by omega)),
    returned ctx s arg z h,restored ..,?_,other ctx s arg z _ _ _ (by omega) (.inr lo),?_,?_⟩
  · rcases which with ⟨rfl,rfl⟩|⟨rfl,rfl⟩ <;> rfl
  · rw [first_eq,second_eq,ite_self]
  · cases GuardRoot.run z with
    | none => exact not_written ..
    | some r => exact payload ..

structure Checked : Prop where
  program : GuardRootPlan.decode GuardText.root = some GuardRootPlan.expected
  calls : caller 158 = some (608,744,strictEntry+4*159,608,8) ∧
    caller 182 = some (608,664,strictEntry+4*183,608,4)
  result : ∀ ctx s arg z, GuardPre.read s arg = some z →
    invoke ctx s arg = some (effect ctx s arg z (GuardRoot.run z))
  shared : ∀ ctx s arg z, GuardPre.read s arg = some z → 304 ≤ arg →
    execute ctx id s arg = invoke ctx s arg
  caller : ∀ ctx s arg z o p n, 304 ≤ p → p+n ≤ 608 ∨ 656 ≤ p →
    get (effect ctx s arg z o) p n = get s p n
  registers : ∀ ctx s arg z o,
    GuardRootCall.reload (effect ctx s arg z o) = GuardRootCall.pairs ctx arg
  spill : ∀ ctx s arg z o, ReturnSave.load (effect ctx s arg z o) 64 =
    ((ctx.origin+arg).toUInt64,(ctx.origin+608).toUInt64)
  full : ∀ ctx s arg z o, first (effect ctx s arg z o) = o.isSome
  low : ∀ ctx s arg z o, second (effect ctx s arg z o) = o.isSome
  success : ∀ ctx s arg z r, get (effect ctx s arg z (some r)) 616 40 = GuardPre.bytes r
  failure : ∀ ctx s arg z, get (effect ctx s arg z none) 616 40 = get s 616 40
  concrete : ∀ ctx s arg pc z, GuardPre.read s arg = some z →
    (arg = 744 ∧ pc = 159) ∨ (arg = 664 ∧ pc = 183) →
    ∃ t, execute ctx id s arg = some t ∧ invoke ctx s arg = some t ∧
      GuardRootCall.reload t = GuardRootCall.pairs ctx arg ∧
      GuardRootCall.link ctx arg = ctx.slide+strictEntry+4*pc ∧
      get t arg 40 = get s arg 40 ∧
      (if pc = 159 then first t else second t) = (GuardRoot.run z).isSome ∧
      get t 616 40 = ((GuardRoot.run z).map GuardPre.bytes).getD (get s 616 40)

theorem checked : Checked :=
  ⟨GuardRootPlan.decoded,GuardRootPlan.callers,returned,live,other,restored,private_slot,first_eq,second_eq,
    payload,not_written,site⟩

end Fastpq.Security.GuardRootFrame
