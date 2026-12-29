import FastpqGuardDispatch
import FastpqGuardChildFrame

/-! At the call to the preimage test the parent uses SP-relative limb
addresses. Only FP needs conversion to an absolute address among the
eight saved registers. The caller installs the other pointers and LR
at words 356–359. -/
namespace Fastpq.Security.GuardChild
open WideStack (Stack)
open GuardSave (Bank)
open GuardOpening (Reg)
open GuardInlineOps (State)
open GuardHandoff (view)
open GuardPreReturn (save)
open GuardChildFrame (issue enter leave localize parameters reload saveAt)
open GuardDispatch (endState)
open StrictField (Fp)
set_option maxRecDepth 16384
set_option maxHeartbeats 180000

def registers (origin : Nat) (out : State) : Bank := fun i =>
  if i = 29 then (origin+304+out.r 29).toUInt64 else (out.r i).toUInt64

def incoming (origin slide : Nat) (out : State) :=
  parameters (registers origin out) origin slide

theorem saved (origin slide : Nat) (s : State) (c p : Fp) :
    GuardPreReturn.pairs (incoming origin slide (GuardDispatch.terminal s c p)) =
      [((origin+880).toUInt64,(slide+GuardText.strictEntry+4*360).toUInt64),
       ((GuardCarry.base+1).toUInt64,19),
       (((GuardLive.first s).r 22).toUInt64,((GuardLive.middle s c).r 21).toUInt64),
       (((GuardLive.middle s c).r 28).toUInt64,((GuardLive.middle s c).r 27).toUInt64)] := by
  obtain ⟨a,b,d,f,g,h,k⟩ := GuardDispatch.outgoing s c p
  rw [incoming,GuardChildFrame.caller_pairs]
  simp only [registers,Nat.reduceEqDiff,↓reduceIte,k,a,b,d,f,g,h,Nat.add_assoc]
  rfl

theorem shared (out : State) (t : Stack) (r : Bank) :
    save (view out t) r = view out (save t r) := by
  funext i
  by_cases lo : i < 304
  · rw [GuardHandoff.outside out (save t r) i (.inl lo)]
    simp only [save,GuardPre.saves,List.foldl_cons,List.foldl_nil,ReturnSave.store,
      ChallengeStack.pair,WideStack.put,GuardHandoff.outside out t i (.inl lo)]
  · have hi := Nat.le_of_not_lt lo
    rw [GuardPreReturn.save_at _ _ _ hi]
    unfold view
    rw [GuardPreReturn.save_at _ _ _ hi]

def call (t : Stack) (reg : Reg) (origin slide : Nat) : Option (Stack × Bool) :=
  (GuardDispatch.evaluate t reg).bind fun out =>
    GuardPre.invoke (GuardPreReturn.save (view out t) (incoming origin slide out))

def run (t : Stack) (reg : Reg) (origin slide : Nat) :=
  (GuardSequence.snapshot t).bind fun current => call current reg origin slide

theorem evaluated (t : Stack) (reg : Reg) (origin slide : Nat) (y r z : Fp)
    (h : GuardPair.Live t reg y r z) :
    run t reg origin slide =
      GuardSequence.finish t reg (incoming origin slide (endState t reg y z)) := by
  rw [run,GuardSequence.exact_snapshot,Option.bind_some,call,
    GuardDispatch.evaluated t reg y r z h,Option.bind_some,shared,
    GuardSequence.finish,GuardSequence.exact_snapshot,Option.bind_some,
    GuardDispatch.invoked t _ reg y r z h]

/-- Relate a local stack to absolute addresses above its origin, keeping
the ambient bytes below the allocation. -/
def place (s : Stack) (origin : Nat) (t : Stack) : Stack := fun i =>
  if origin ≤ i then t (i-origin) else s i

theorem placed (s t : Stack) (origin : Nat) : localize origin (place s origin t) = t := by
  funext i
  simp [localize,place]

def RoundTrip (s t m : Stack) (origin slide : Nat) (out : State) (last : Bank) (ok : Bool) : Prop :=
  let a := place s origin (view out t)
  let b := place s origin m
  let r := incoming origin slide out
  let ret := GuardSave.set last 0 ok.toUInt64
  issue a origin slide (registers origin out) =
    some ⟨origin+304,slide+GuardText.preimageEntry,r,a⟩ ∧
  enter a origin slide r =
    some ⟨origin,slide+GuardText.preimageEntry+4*9,GuardChildFrame.active r origin,saveAt a origin r⟩ ∧
  GuardPre.invoke (localize origin (saveAt a origin r)) = some (localize origin b,ok) ∧
  leave b origin slide ret =
    some ⟨origin+304,slide+GuardText.strictEntry+4*360,reload ret r,b⟩ ∧
  GuardPreReturn.pairs (reload ret r) = GuardPreReturn.pairs r ∧ reload ret r 0 = ok.toUInt64

theorem resumed (s t m : Stack) (reg : Reg) (origin slide : Nat) (last : Bank)
    (y r z : Fp) (ok : Bool) (live : GuardPair.Live t reg y r z)
    (room : origin+896 < 2^64) (v : ScalarLink.Valid slide)
    (done : run t reg origin slide = some (m,ok)) :
    RoundTrip s t m origin slide (endState t reg y z) last ok := by
  let out := endState t reg y z
  let bank := incoming origin slide out
  let a := place s origin (view out t)
  let b := place s origin m
  let ret := GuardSave.set last 0 ok.toUInt64
  have fp : out.r 29 = 576 := (GuardDispatch.outgoing (GuardParent.state t reg)
    (GuardHandoff.coefficient (GuardOpening.e y))
    (GuardProduct.run (GuardHandoff.fourfold (GuardOpening.e y)) z)).2.2.2.2.2.2
  have addr : (registers origin out 29).toNat = origin+880 := by
    simp only [registers,↓reduceIte,fp,Nat.toUInt64,UInt64.toNat_ofNat',
      Nat.mod_eq_of_lt (show origin+304+576 < 2^64 by omega)]
  rw [run,GuardSequence.exact_snapshot,Option.bind_some,call,
    GuardDispatch.evaluated _ _ _ _ _ live,Option.bind_some] at done
  have body : GuardPre.invoke (localize origin (saveAt a origin bank)) =
      some (localize origin b,ok) := by
    rw [GuardChildFrame.save_local,show localize origin a = view out t from placed ..,
      show localize origin b = m from placed ..]
    exact done
  refine ⟨GuardChildFrame.issued a origin slide _ addr,GuardChildFrame.entered a origin slide bank,
    body,GuardChildFrame.resumed a b origin slide bank ret
      (GuardChildFrame.link_pc _ _ _ v) ?_⟩
  intro i lo _
  rw [← GuardChildFrame.save_local]
  exact GuardPreReturn.invoke_at _ _ _ body i lo

structure Checked : Prop where
  frame : GuardChildFrame.Checked
  values : ∀ origin slide s c p,
    GuardPreReturn.pairs (incoming origin slide (GuardDispatch.terminal s c p)) =
      [((origin+880).toUInt64,(slide+GuardText.strictEntry+4*360).toUInt64),
       ((GuardCarry.base+1).toUInt64,19),
       (((GuardLive.first s).r 22).toUInt64,((GuardLive.middle s c).r 21).toUInt64),
       (((GuardLive.middle s c).r 28).toUInt64,((GuardLive.middle s c).r 27).toUInt64)]
  returns : ∀ s t m reg origin slide last y r z ok, GuardPair.Live t reg y r z →
    origin+896 < 2^64 → ScalarLink.Valid slide → run t reg origin slide = some (m,ok) →
    RoundTrip s t m origin slide (endState t reg y z) last ok

theorem checked : Checked := ⟨GuardChildFrame.checked,saved,resumed⟩

end Fastpq.Security.GuardChild
