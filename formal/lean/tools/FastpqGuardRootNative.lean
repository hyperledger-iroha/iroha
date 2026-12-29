import FastpqGuardProbeExit
import FastpqGuardChild

/-! Join the strict caller's absolute argument registers, both direct
calls and the square-root helper's stack evaluator. The first return
selects the second call. Both failure paths retain their load address
and the option payload already present on the stack. -/
namespace Fastpq.Security.GuardRootNative
open GuardRootCall (Context incoming active beginCall saveAt leave link reload)
open GuardChild (place placed)
open GuardChildFrame (localize)
open GuardOpening (Ready Reg u e denom)
open GuardRootFrame (execute effect)
open GuardProbeExit (initial prepared finalStack secondInput)
open GuardSave (Bank CPU)
open StrictField (Fp)
open WideStack (Stack get)
set_option maxRecDepth 12288
set_option maxHeartbeats 120000

/-- Use the SP and the borrowed argument register left by the opening
six instructions. X19 points at the option buffer decoded at 608. -/
def body (head : CPU) : Option Stack :=
  let origin := head.sp-80
  let arg := (head.reg 20).toNat-origin
  (GuardRootPlan.decode GuardText.root).bind
    (GuardRootFrame.eval origin id arg (localize origin head.mem))

def run (c : Context) (s : Stack) (arg : Nat) (last : Bank) : Option CPU := do
  let head ← beginCall c s arg
  let t ← body head
  leave c (place head.mem (head.sp-80) t) last

def entry (ambient s : Stack) (c : Context) (arg : Nat) : CPU :=
  ⟨c.origin+80,c.slide+GuardText.rootEntry+24,active c arg,
   saveAt c (place ambient c.origin s) arg⟩

def bank (c : Context) (arg : Nat) (last : Bank) :=
  GuardSave.reload last (GuardSave.saved (incoming c arg))

def returned (ambient t : Stack) (c : Context) (arg : Nat) (last : Bank) : CPU :=
  ⟨c.origin+304,link c arg,bank c arg last,place ambient c.origin t⟩

theorem actual (ambient s : Stack) (c : Context) (arg : Nat)
    (pointer : (active c arg 20).toNat = c.origin+arg) :
    body (entry ambient s c arg) = execute c id s arg := by
  simp only [body,entry,Nat.add_sub_cancel,pointer,Nat.add_sub_cancel_left,
    GuardRootCall.save_local,placed,GuardRootFrame.execute]

private theorem merge (ambient s t : Stack) (c : Context) (arg : Nat) :
    place (entry ambient s c arg).mem ((entry ambient s c arg).sp-80) t =
      place ambient c.origin t := by
  funext i
  simp only [entry,Nat.add_sub_cancel,GuardChild.place]
  split
  · rfl
  · rename_i h
    rw [GuardRootCall.save_outside _ _ _ _ (by omega)]
    simp [h,GuardChild.place]

private theorem combine (ambient s t : Stack) (c : Context) (arg : Nat) (last : Bank)
    (start : beginCall c (place ambient c.origin s) arg = some (entry ambient s c arg))
    (done : body (entry ambient s c arg) = some t) :
    run c (place ambient c.origin s) arg last = leave c (place ambient c.origin t) last := by
  simp only [run,bind,start,Option.bind_some,done,merge]

structure RoundTrip (ambient s t : Stack) (c : Context) (arg pc : Nat) (z : Fp) (last : Bank) : Prop where
  called : beginCall c (place ambient c.origin s) arg = some (entry ambient s c arg)
  output : (active c arg 19).toNat = c.origin+608
  input : (active c arg 20).toNat = c.origin+arg
  computed : body (entry ambient s c arg) = some t
  original : execute c id s arg = some t
  borrowed : get t arg 40 = get s arg 40
  tag : (if pc = 159 then GuardRootFrame.first t else GuardRootFrame.second t) =
    (GuardRoot.run z).isSome
  payload : get t 616 40 = ((GuardRoot.run z).map GuardPre.bytes).getD (get s 616 40)
  helper : ReturnSave.load t 64 = ((c.origin+arg).toUInt64,(c.origin+608).toUInt64)
  saved : reload t = GuardRootCall.pairs c arg
  linkPC : link c arg = c.slide+GuardText.strictEntry+4*pc
  exit : leave c (place ambient c.origin t) last = some (returned ambient t c arg last)
  complete : run c (place ambient c.origin s) arg last = some (returned ambient t c arg last)
  regs : GuardSave.saved (bank c arg last) = GuardSave.saved (incoming c arg)
  x0 : bank c arg last 0 = last 0

theorem site (ambient s t : Stack) (c : Context) (arg pc : Nat) (z : Fp) (last : Bank)
    (which : (arg = 744 ∧ pc = 159) ∨ (arg = 664 ∧ pc = 183))
    (base : c.reg 21 = 560 ∧ c.reg 29 = 880)
    (room : c.origin+896 < 2^64) (valid : ScalarLink.Valid c.slide)
    (input : GuardPre.read s arg = some z) (done : execute c id s arg = some t) :
    RoundTrip ambient s t c arg pc z last := by
  have argAt : arg = 744 ∨ arg = 664 := by omega
  have start := GuardRootCall.started c (place ambient c.origin s) arg argAt base.2 room
  have ptr := GuardRootCall.pointers c arg argAt base.1 room valid
  have work := (actual ambient s c arg ptr.2.1).trans done
  obtain ⟨m,exec,_,_,pcEq,borrow,tag,payload⟩ := GuardRootFrame.site c s arg pc z input which
  have eq := Option.some.inj (exec.symm.trans done)
  subst m
  have effectEq := Option.some.inj (done.symm.trans
    (GuardRootFrame.executed c s arg z input id (GuardRootFrame.current c s arg (by omega))))
  have keep : reload t = GuardRootCall.pairs c arg := by rw [effectEq,GuardRootFrame.restored]
  have low : ReturnSave.load t 64 = ((c.origin+arg).toUInt64,(c.origin+608).toUInt64) := by
    rw [effectEq,GuardRootFrame.private_slot]
  have exit := GuardRootCall.resumed c (place ambient c.origin t) arg last valid
    (by rw [placed];exact keep)
  exact ⟨start,ptr.1,ptr.2.1,work,done,borrow,tag,payload,low,keep,pcEq,exit.1,
    (combine ambient s t c arg last start work).trans exit.1,exit.2.1,exit.2.2⟩

/-- The actual first call returns to the 64-bit tag load. If the tag
is zero, the following continuation performs no spill or second call. -/
theorem first (ambient s : Stack) (origin slide : Nat) (reg : Reg) (y : Fp)
    (h : Ready s reg y) (last : Bank) (room : origin+896 < 2^64)
    (valid : ScalarLink.Valid slide) :
    let a := initial origin slide s reg y (GuardRoot.run (u y))
    RoundTrip ambient s a ⟨origin,slide,reg⟩ 744 159 (u y) last ∧
    GuardProbeExit.run origin slide s reg = GuardProbeExit.next origin slide reg a := by
  let c : Context := ⟨origin,slide,reg⟩
  have input : GuardPre.read s 744 = some (u y) := by
    rw [GuardPre.read,h.element,GuardPre.roundtrip]
  have done := GuardRootFrame.executed c s 744 _ input id (GuardRootFrame.current c s 744 (by decide))
  refine ⟨site ambient s _ c 744 159 (u y) last (by decide) h.base room valid input done,?_⟩
  rw [GuardProbeExit.run,h.base.2,show 880-136 = 744 by decide,done,Option.bind_some]
  rfl

private theorem continue_second (origin slide : Nat) (s : Stack) (reg : Reg)
    (a t : Stack) (y : Fp) (h : Ready s reg y)
    (pass : GuardRootFrame.first a = true)
    (den : get (GuardParent.spill a) 480 40 = GuardPre.bytes (denom y))
    (done : execute ⟨origin,slide,GuardPair.retain reg a⟩ id
      (GuardFactor.effect (GuardParent.spill a) (denom y)) 664 = some t) :
    GuardProbeExit.next origin slide reg a = some (GuardProbeExit.finish (GuardPair.retain reg a) t) := by
  let q := GuardPair.retain reg a
  have base : q 21 = 560 ∧ q 29 = 880 := h.base
  have mul := GuardFactor.returned (GuardParent.spill a) _ _ _ base den
  simp only [GuardProbeExit.next,pass,↓reduceIte,GuardProbeExit.stashed]
  have addr : GuardPair.retain reg a 29-216 = 664 := by
    rw [show GuardPair.retain reg a 29 = 880 from base.2]
  rw [mul,Option.bind_some,addr,done,Option.map_some]

/-- The second call receives the register bank after the first spill.
In particular X25 is the first root's high limb. X1 now addresses 664,
and the return points to a 32-bit load followed by a low-bit test. -/
theorem second (ambient s : Stack) (origin slide : Nat) (reg : Reg) (y r : Fp)
    (h : Ready s reg y) (passed : GuardRoot.run (u y) = some r) (last : Bank)
    (room : origin+896 < 2^64) (valid : ScalarLink.Valid slide) :
    let a := initial origin slide s reg y (some r)
    let q := GuardPair.retain reg a
    let b := prepared origin slide s reg y r
    let t := finalStack origin slide s reg y r (GuardRoot.run (secondInput y))
    q 25 = r.raw.e ∧ RoundTrip ambient b t ⟨origin,slide,q⟩ 664 183 (secondInput y) last ∧
    GuardProbeExit.run origin slide s reg = some (GuardProbeExit.finish q t) := by
  let a := initial origin slide s reg y (some r)
  let q := GuardPair.retain reg a
  let b := prepared origin slide s reg y r
  let t := finalStack origin slide s reg y r (GuardRoot.run (secondInput y))
  let c : Context := ⟨origin,slide,reg⟩
  let d : Context := ⟨origin,slide,q⟩
  have high : q 25 = r.raw.e :=
    GuardParent.saved_eq a r (GuardRootFrame.payload c s 744 (u y) r)
  have den : get (GuardParent.spill a) 480 40 = GuardPre.bytes (denom y) := by
    rw [GuardParent.spill_outside _ _ _ (by decide)]
    exact (GuardRootFrame.other c s 744 (u y) (some r) 480 40 (by decide) (by decide)).trans
      h.denominator
  have input : GuardPre.read b 664 = some (secondInput y) :=
    GuardFactor.result (GuardParent.spill a) (denom y)
  have done : execute d id b 664 = some t :=
    (GuardPair.after_stash origin slide reg a b 664).trans
      (GuardRootFrame.executed c b 664 _ input id (GuardRootFrame.current c b 664 (by decide)))
  have start := (first ambient s origin slide reg y h last room valid).2
  rw [passed] at start
  have flag : GuardRootFrame.first a = true :=
    GuardRootFrame.first_eq c s 744 (u y) (some r)
  exact ⟨high,site ambient b t d 664 183 (secondInput y) last (by decide) h.base room valid input done,
    start.trans (continue_second origin slide s reg a t y h flag den done)⟩

def lastArg (y : Fp) := if (GuardRoot.run (u y)).isSome then 664 else 744
def nextPC (y : Fp) := if (GuardRoot.run (u y)).isSome then 183 else 159

private theorem lastLink (c : Context) (y : Fp) :
    link c (lastArg y) = c.slide+GuardText.strictEntry+4*nextPC y := by
  unfold lastArg nextPC
  split <;> rfl

/-- At both BLs X19 is the low limb stored at 520, and X20 holds the
bias established before the first field subtraction. X25 can differ. -/
def values (s : Stack) (c : Context) (pc : Nat) : GuardSave.Saved :=
  ⟨(GuardCarry.base+1).toUInt64,ChallengeStack.word s 520,(c.origin+880).toUInt64,
    (c.slide+GuardText.strictEntry+4*pc).toUInt64⟩

theorem registers (s : Stack) (c : Context) (arg pc : Nat) (y : Fp)
    (h : Ready s c.reg y) (address : link c arg = c.slide+GuardText.strictEntry+4*pc) :
    GuardSave.saved (incoming c arg) = values s c pc := by
  have elem := GuardPre.words (e y)
  rw [← h.offset] at elem
  have lo : (c.reg 19).toUInt64 = ChallengeStack.word s 520 :=
    congrArg Nat.toUInt64 (h.low.1.trans ((congrArg StrictField.Limbs.a h.registers).trans
      (congrArg StrictField.Limbs.a elem).symm))
  change GuardSave.Saved.mk (c.reg 20).toUInt64 (c.reg 19).toUInt64
    (c.origin+c.reg 29).toUInt64 (link c arg).toUInt64 = _
  rw [h.bias,lo,h.base.2,address]
  rfl

/-- Read the pairs on the stack returned by the whole probe sequence,
including the path where the second payload has already been copied.
The private 16-byte save below the root SP belongs to product or square. -/
structure Exit (ambient s t : Stack) (c : Context) (arg pc : Nat) (last : Bank) : Prop where
  memory : GuardRootCall.restored (reload t) = values s c pc
  helper : ReturnSave.load t 64 = ((c.origin+arg).toUInt64,(c.origin+608).toUInt64)
  resumed : leave c (place ambient c.origin t) last =
    some ⟨c.origin+304,c.slide+GuardText.strictEntry+4*pc,bank c arg last,place ambient c.origin t⟩
  registers : GuardSave.saved (bank c arg last) = values s c pc
  x0 : bank c arg last 0 = last 0

private theorem resumeFrom (ambient s t : Stack) (c : Context) (arg pc : Nat) (last : Bank)
    (valid : ScalarLink.Valid c.slide) (address : link c arg = c.slide+GuardText.strictEntry+4*pc)
    (regs : GuardSave.saved (incoming c arg) = values s c pc)
    (saved : GuardProbeExit.Saved c arg t) : Exit ambient s t c arg pc last := by
  have back := GuardRootCall.resumed c (place ambient c.origin t) arg last valid
    (by rw [placed];exact saved.frame)
  have mem : GuardRootCall.restored (reload t) = values s c pc := by
    rw [saved.frame]
    exact regs
  refine ⟨mem,saved.helper,?_,back.2.1.trans regs,back.2.2⟩
  exact back.1.trans (congrArg (fun pc => some (GuardSave.CPU.mk (c.origin+304)
    pc (bank c arg last) (place ambient c.origin t))) address)

theorem resumed (ambient : Stack) (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp)
    (h : Ready s reg y) (t : Stack) (out : Option Reg)
    (done : GuardProbeExit.run origin slide s reg = some (t,out))
    (last : Bank) (valid : ScalarLink.Valid slide) :
    Exit ambient s t ⟨origin,slide,reg⟩ (lastArg y) (nextPC y) last :=
  let c : Context := ⟨origin,slide,reg⟩
  resumeFrom ambient s t c (lastArg y) (nextPC y) last valid (lastLink c y)
    (registers s c _ _ y h (lastLink c y))
    (GuardProbeExit.saved origin slide s reg y h t out done)

theorem rejected_first (ambient : Stack) (origin slide : Nat) (s : Stack) (reg : Reg) (y : Fp)
    (h : Ready s reg y) (fail : GuardRoot.run (u y) = none)
    (last : Bank) (valid : ScalarLink.Valid slide) :
    ∃ t, GuardProbeExit.run origin slide s reg = some (t,none) ∧
      Exit ambient s t ⟨origin,slide,reg⟩ 744 159 last ∧
      get t 608 8 = DecoderRefinement.writeLE 8 0 ∧ get t 616 40 = get s 616 40 := by
  obtain ⟨t,done,tag,payload,_⟩ :=
    GuardProbeExit.rejected_first origin slide s reg y h fail
  have exit := resumed ambient origin slide s reg y h t none done last valid
  simp only [lastArg,nextPC,fail,Option.isSome_none,Bool.false_eq_true,↓reduceIte] at exit
  exact ⟨t,done,exit,tag,payload⟩

theorem rejected_second (ambient : Stack) (origin slide : Nat) (s : Stack) (reg : Reg) (y r : Fp)
    (h : Ready s reg y) (pass : GuardRoot.run (u y) = some r)
    (fail : GuardRoot.run (secondInput y) = none) (last : Bank) (valid : ScalarLink.Valid slide) :
    ∃ t, GuardProbeExit.run origin slide s reg = some (t,none) ∧
      Exit ambient s t ⟨origin,slide,reg⟩ 664 183 last ∧
      get t 608 8 = DecoderRefinement.writeLE 8 0 ∧ get t 616 40 = GuardPre.bytes r := by
  obtain ⟨t,done,tag,payload,_⟩ :=
    GuardProbeExit.rejected_second origin slide s reg y r h pass fail
  have exit := resumed ambient origin slide s reg y h t none done last valid
  simp only [lastArg,nextPC,pass,Option.isSome_some,↓reduceIte] at exit
  exact ⟨t,done,exit,tag,payload⟩

structure Checked : Prop where
  frame : GuardRootCall.Checked
  firstCall : ∀ ambient s origin slide reg y, Ready s reg y → ∀ last,
    origin+896 < 2^64 → ScalarLink.Valid slide →
    let a := initial origin slide s reg y (GuardRoot.run (u y))
    RoundTrip ambient s a ⟨origin,slide,reg⟩ 744 159 (u y) last ∧
    GuardProbeExit.run origin slide s reg = GuardProbeExit.next origin slide reg a
  secondCall : ∀ ambient s origin slide reg y r, Ready s reg y → GuardRoot.run (u y) = some r →
    ∀ last, origin+896 < 2^64 → ScalarLink.Valid slide →
    let a := initial origin slide s reg y (some r)
    let q := GuardPair.retain reg a
    let b := prepared origin slide s reg y r
    let t := finalStack origin slide s reg y r (GuardRoot.run (secondInput y))
    q 25 = r.raw.e ∧ RoundTrip ambient b t ⟨origin,slide,q⟩ 664 183 (secondInput y) last ∧
    GuardProbeExit.run origin slide s reg = some (GuardProbeExit.finish q t)
  resume : ∀ ambient origin slide s reg y, Ready s reg y → ∀ t out,
    GuardProbeExit.run origin slide s reg = some (t,out) → ∀ last, ScalarLink.Valid slide →
    Exit ambient s t ⟨origin,slide,reg⟩ (lastArg y) (nextPC y) last
  firstFailure : ∀ ambient origin slide s reg y, Ready s reg y → GuardRoot.run (u y) = none →
    ∀ last, ScalarLink.Valid slide →
    ∃ t, GuardProbeExit.run origin slide s reg = some (t,none) ∧
      Exit ambient s t ⟨origin,slide,reg⟩ 744 159 last ∧
      get t 608 8 = DecoderRefinement.writeLE 8 0 ∧ get t 616 40 = get s 616 40
  secondFailure : ∀ ambient origin slide s reg y r, Ready s reg y →
    GuardRoot.run (u y) = some r → GuardRoot.run (secondInput y) = none →
    ∀ last, ScalarLink.Valid slide →
    ∃ t, GuardProbeExit.run origin slide s reg = some (t,none) ∧
      Exit ambient s t ⟨origin,slide,reg⟩ 664 183 last ∧
      get t 608 8 = DecoderRefinement.writeLE 8 0 ∧ get t 616 40 = GuardPre.bytes r

theorem checked : Checked :=
  ⟨GuardRootCall.checked,first,second,resumed,rejected_first,rejected_second⟩

end Fastpq.Security.GuardRootNative
