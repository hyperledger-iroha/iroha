import FastpqDeployGroupOrder
import FastpqDeployGroupInverse

/-! Reference process for the last two products and the reloads.
The final helper trace is related to this reference by proving that
re-storing the live X and Y fields leaves the process unchanged. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open ScalarMachine (Caller)
open WideStack (Stack sp get)
open PlatformProcess (bytes)
open ReturnFrame (groupSP)
open DeployPadReturn (Access Space)
open DeployService (Resident)
open SignatureInput (Point)
open GroupVariable (field)
open DeployReturn (saveInner)
set_option maxRecDepth 30000
set_option maxHeartbeats 1100000

def stageAt (ws : List Nat) (a : Caller) (m : Process) (out : GroupLookup.Stack) :
    Option Process := do
  let base := groupSP a
  let t ← putField m (base+160) (field out 160)
  let u ← putField t (base+192) (field out 192)
  inverseStore ws base u out

def finishAt (a : Caller) (m : Process) (lr : UInt64) (ws : List Nat) (regs : GroupOps.State)
    (out : GroupLookup.Stack) : Option Output := do
  guard ((ws.drop 2126).take 206 = productWords)
  let saved ← saveInner a m (ReturnSave.inner a lr)
  let t ← stageAt ws a saved out
  readback a t regs

structure Retrieved (a : Caller) (s cache : Nat) (b : Stack) (m : Process) (lr : UInt64)
    (r : Option Output) (v : Option Products) : Prop where
  result : r.map Output.products = v
  effects : ∀ q, r = some q → Delivered a s cache b m lr q

variable {a : Caller} {s cache : Nat} {b d : Stack} {m : Process} {lr : UInt64}
  {ws first later : List Nat} {src out : GroupLookup.Stack} {regs : GroupOps.State}
  {p : Point} {k t : Nat}

theorem Retrieved.bind {α : Type} {x : Option α} {f : α → Option Output}
    {g : α → Option Products} (step : ∀ i, Retrieved a s cache b m lr (f i) (g i)) :
    Retrieved a s cache b m lr (x >>= f) (x >>= g) := by
  cases x with
  | none => exact ⟨rfl,fun q h => by contradiction⟩
  | some i => exact step i

theorem stageAt_eq (ok : operandStack ws first later src regs p k t = some out)
    (a : Caller) (m : Process) : stageAt ws a m out = stage a m out := by
  unfold stageAt stage
  simp only [inverseStore_operand ok]

theorem finishAt_eq (ok : operandStack ws first later src regs p k t = some out)
    (room : Space a s cache) (acc : Access a m) (live : Resident a s cache b m d)
    (deep : 2560 ≤ a.sp)
    (sep : (a.reg 1).toNat+32 ≤ groupSP a-192 ∨ sp a+641 ≤ (a.reg 1).toNat)
    (lr : UInt64) :
    Retrieved a s cache b m lr (finishAt a m lr ws regs out) (products ws regs out) := by
  by_cases code : (ws.drop 2126).take 206 = productWords
  · have ref : products ws regs out = some (coordinateProducts regs out) := by
      simp only [products,guard,code,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]
      rfl
    have fit := operandStack_fit ok
    obtain ⟨u,done,⟨_,alive⟩,perm,head,reads⟩ := staged fit room acc live (ptr:=(a.reg 1).toNat) (by omega)
    have commute := saveStage fit room acc live (ReturnSave.inner a lr)
    rw [done,Option.bind_some] at commute
    have ready : finishAt a m lr ws regs out = deliver a u lr (coordinateProducts regs out) := by
      rw [← afterSave_eq room perm deep reads lr regs,← commute]
      simp only [finishAt,guard,code,↓reduceIte,Option.pure_def,Option.bind_eq_bind,
        Option.bind_some,stageAt_eq ok,Option.bind_assoc]
    obtain ⟨q,finish,prod,post⟩ := delivered room perm alive deep
      (by unfold groupSP at sep; omega) lr (products_valid ref)
    rw [ready,finish,ref]
    refine ⟨by rw [Option.map_some,prod],?_⟩
    intro result eq
    rw [← Option.some.inj eq]
    exact ⟨post.live,post.acc,post.head.trans head,post.restored,post.xy⟩
  · simp only [finishAt,products,guard,code,↓reduceIte]
    exact ⟨rfl,fun q h => by contradiction⟩

#print axioms stageAt_eq
#print axioms finishAt_eq
end Fastpq.Security.DeployGroup
