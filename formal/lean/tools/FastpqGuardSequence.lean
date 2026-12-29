import FastpqGuardPair
import FastpqGuardKeyFrame
import FastpqGuardPreReturn

/-! This projection observes the strict decision. On rejection it
omits local writes. GuardAttempt retains them. After both probes succeed the helper
runs on the byte stack left by the caller. -/
namespace Fastpq.Security.GuardSequence
open WideStack (Stack)
open StrictField (Fp)
open GuardOpening (Reg Machine accepted enter u e denom)
open GuardParent (state)
open GuardSave (Bank)
open NoritoProof (Bytes)
set_option maxRecDepth 24576
set_option maxHeartbeats 250000

/-- Materialize the two live frames once in the interpreter. Reading
a byte repeatedly would otherwise re-evaluate prior vector copies. -/
def snapshot (s : WideStack.Stack) : Option WideStack.Stack :=
  let b := WideStack.get s 0 800
  some (fun i => if i < 800 then b[i]?.getD 0 else s i)

theorem exact_snapshot (s : WideStack.Stack) : snapshot s = some s := by
  unfold snapshot
  apply congrArg some
  funext i
  split
  · rename_i h
    have hi : i < (WideStack.get s 0 800).length := by rw [KeyStoreOps.width]; exact h
    rw [List.getElem?_eq_getElem hi,Option.getD_some]
    simp only [WideStack.get,List.getElem_map,List.getElem_range,Nat.zero_add]
  · rfl

def finish (t : Stack) (reg : Reg) (child : Bank) :=
  (snapshot t).bind fun current =>
    GuardPreReturn.run (state current reg) (GuardPreReturn.save current child)

def settle (s : Stack) (child : Bank) (a : Option Machine) : Stack × Bool :=
  match a with
  | none => (s,false)
  | some (t,reg) => (finish t reg child).getD (s,false)

def proceed (origin slide : Nat) (s : Stack) (child : Bank) : Option Machine → Stack × Bool
  | none => (s,false)
  | some (t,reg) => settle t child (GuardPair.arrive origin slide t reg)

def body (origin slide : Nat) (s : Stack) (child : Bank) (key : Bytes) (h : key.length = 32) :=
  proceed origin slide s child (enter s key h)

def rest (y : Fp) (left right : Option Fp) :=
  GuardStrict.after GuardStrict.actual (u y) (e y) left (fun _ => right)

theorem completed (t : Stack) (reg : Reg) (child : Bank) (y r z : Fp)
    (h : GuardPair.Live t reg y r z) :
    ∃ m, finish t reg child = some (m,rest y (some r) (some z)) ∧
      GuardPreReturn.restore m = GuardPreReturn.pairs child ∧
      ∀ i, 800 ≤ i → m i = t i := by
  rw [finish,exact_snapshot,Option.bind_some]
  have eq := GuardPreReturn.saved_result (state t reg) t child (u y) (e y) r z
    h.input h.element h.firstRoot h.offset h.secondRoot
  rw [GuardHandoff.agrees _ _ _ _ _ _ h.input h.element h.firstRoot h.offset h.secondRoot] at eq
  obtain ⟨⟨m,v⟩,ok,eqv⟩ := Option.map_eq_some_iff.mp eq
  refine ⟨m,?_,GuardPreReturn.restored _ _ _ _ _ ok,?_⟩
  · exact ok.trans (congrArg (fun b => some (m,b)) eqv)
  · intro i hi
    exact (GuardPreReturn.preserved _ _ _ _ ok i hi).trans
      (GuardPreReturn.save_at _ _ _ (by omega))

theorem settled (s : Stack) (child : Bank) (y : Fp) (a : Option Machine) (o p : Option Fp)
    (h : GuardPair.Report s y a o p) :
    (settle s child a).2 = rest y o p ∧ ∀ i, 800 ≤ i → (settle s child a).1 i = s i := by
  cases h with
  | left => exact ⟨rfl,fun _ _ => rfl⟩
  | right => exact ⟨rfl,fun _ _ => rfl⟩
  | both t reg r z live kept =>
    obtain ⟨m,eq,_,safe⟩ := completed t reg child y r z live
    simp only [settle,eq,Option.getD_some]
    exact And.intro True.intro (fun i hi => Eq.trans (safe i hi) (kept i hi))

private theorem branches (c d z a : Bool) :
    (c && (if d then false else if z then false else a)) = (c && !d && !z && a) := by
  cases c <;> cases d <;> cases z <;> rfl

theorem splitPath (key : Bytes) (h : key.length = 32) :
    let y := GuardRead.run key h
    GuardStrict.run key h = (accepted key y && rest y (GuardRoot.run (u y))
      (GuardRoot.run (GuardFactor.operand (denom y)))) := by
  intro y
  rw [GuardStrict.run,GuardStrict.execute,GuardSchedule.decoded,Option.any_some,GuardStrict.path]
  simp only [GuardStrict.member,branches]
  unfold accepted rest u e denom GuardFactor.operand GuardOpening.delta GuardStrict.actual
  with_reducible rfl

private theorem continued (origin slide : Nat) (s : Stack) (child : Bank) (key : Bytes) (y : Fp)
    (a : Option Machine) (ok : GuardOpening.Outcome s key y a) :
    (proceed origin slide s child a).2 = (accepted key y && rest y (GuardRoot.run (u y))
      (GuardRoot.run (GuardFactor.operand (denom y)))) ∧
    ∀ i, 800 ≤ i → (proceed origin slide s child a).1 i = s i := by
  cases ok with
  | rejected no =>
    rw [no]
    exact ⟨rfl,fun _ _ => rfl⟩
  | @passed t reg pass ready safe =>
    have eq := settled t child y _ _ _ (GuardPair.reached origin slide t reg y ready)
    simp only [proceed,pass,Bool.true_and]
    exact And.intro eq.1 (fun i hi => Eq.trans (eq.2 i hi) (safe i hi))

theorem executed (origin slide : Nat) (s : Stack) (child : Bank) (key : Bytes) (h : key.length = 32) :
    (body origin slide s child key h).2 = GuardStrict.run key h ∧
    ∀ i, 800 ≤ i → (body origin slide s child key h).1 i = s i := by
  rw [splitPath]
  exact continued origin slide _ child _ _ _ (GuardOpening.executed s key h)

end Fastpq.Security.GuardSequence
