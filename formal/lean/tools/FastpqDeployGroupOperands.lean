import FastpqDeployGroupRun

/-! Width of the three source fields for V2371–2576. Every successful
schedule includes a lower window with a doubling before selection.
The final operations of its three coordinate products write machine
words regardless of the incoming limb stack. -/
namespace Fastpq.Security.DeployGroup
open GroupLookup (Stack)
open GroupPointBase (Extended times)
open GroupWords (Fits)
open GroupScan (Field)
open GroupBuild (Frame)
open GroupWindows (Action applyCall loaded)
open GroupVariable (field)
set_option maxRecDepth 28000
set_option maxHeartbeats 450000

private theorem trips_pos {step fuel start n : Nat}
    (ok : GroupFlow.trips step fuel start = some n) : 0 < n := by
  cases fuel with
  | zero => contradiction
  | succ fuel =>
    rw [GroupFlow.trips] at ok
    split at ok
    · contradiction
    split at ok
    · exact (Option.some.inj ok) ▸ Nat.zero_lt_one
    obtain ⟨i,_,rfl⟩ := Option.map_eq_some_iff.mp ok
    exact Nat.succ_pos i

private theorem positive {xs : GroupDecode.Events} {cost : GroupFlow.Cost}
    (ok : GroupFlow.analyze xs = some cost) : 0 < cost.windows := by
  unfold GroupFlow.analyze at ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨⟨_,_⟩,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨⟨_,_⟩,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨⟨_,_,_⟩,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,count,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  rw [← Option.some.inj ok]
  exact trips_pos count

private theorem three_words {ws : List Nat} {pre : List Action}
    (len : ws.length = 3) (ok : GroupWindows.decode 614 ws = some pre) :
    pre = [.partialDouble] ∨ pre = [.fullDouble] := by
  obtain _|⟨a,_|⟨b,_|⟨c,_|⟨d,ds⟩⟩⟩⟩ := ws <;> simp at len
  · rw [GroupWindows.decode] at ok
    split at ok
    · split at ok
      · left; exact (Option.some.inj ok).symm
      · split at ok
        · right; exact (Option.some.inj ok).symm
        · contradiction
    · contradiction
    · simp

private abbrev Plan := List Action × List Action × List Action × Nat

theorem lower_window {ws : List Nat} {plan : Plan}
    (ok : program ws = some plan) :
    0 < plan.2.2.2 ∧ (plan.2.1 = [.partialDouble] ∨ plan.2.1 = [.fullDouble]) := by
  unfold program at ok
  obtain ⟨_,guarded,ok⟩ := Option.bind_eq_some_iff.mp ok
  have code : GroupWindows.Code ws := by
    by_cases yes : GroupWindows.Code ws
    · exact yes
    · simp only [guard,yes,↓reduceIte] at guarded
      contradiction
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨pre,decoded,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,counted,ok⟩ := Option.bind_eq_some_iff.mp ok
  rw [← Option.some.inj ok]
  have word := code.1.2.2.2.2.2.2
  obtain ⟨length,_⟩ := List.getElem?_eq_some_iff.mp word
  have len : ((ws.drop 614).take 3).length = 3 := by
    rw [List.length_take,List.length_drop]
    omega
  exact ⟨positive counted,three_words len decoded⟩

private theorem word_fits (x y c : Nat) : (WideLimbs.adcs x y c).1 < 2^64 :=
  Nat.mod_lt _ (by decide)

private theorem product_fits (a b : Field) : Fits (times a b) := by
  suffices ∀ f : GroupFold.Pending, Fits (GroupReduce.accumulate false f).1 from
    this (GroupFold.first (GroupProduct.product a b).1 (GroupProduct.product a b).2)
  intro f
  unfold GroupReduce.accumulate Fits
  exact ⟨word_fits _ _ _,word_fits _ _ _,word_fits _ _ _,word_fits _ _ _⟩

private def TripleFits (p : Extended) := Fits p.x ∧ Fits p.y ∧ Fits p.z

private theorem doubled (mode : Bool) (p : Extended) :
    TripleFits (GroupDouble.run mode p) := by
  unfold TripleFits GroupDouble.run
  exact ⟨product_fits _ _,product_fits _ _,product_fits _ _⟩

private theorem added (p q : Extended) : TripleFits (GroupPoint.epadd p q) := by
  unfold TripleFits GroupPoint.epadd
  exact ⟨product_fits _ _,product_fits _ _,product_fits _ _⟩

private theorem mixed (p : Extended) (r : GroupScan.Registers) :
    TripleFits (GroupPoint.pepadd p r) := by
  unfold TripleFits GroupPoint.pepadd
  exact ⟨product_fits _ _,product_fits _ _,product_fits _ _⟩

private theorem put_fits (s : Stack) {p : Extended} (ok : TripleFits p) :
    TripleFits (loaded (GroupWindows.put s p)) := by
  rw [(GroupWindows.stored s p).1]
  exact ok

private theorem step_fits (f : Frame) (op : Action) (h : TripleFits (loaded f.cells)) :
    TripleFits (loaded (applyCall f op).cells) := by
  cases op with
  | «initialize» => exact put_fits f.cells (mixed (GroupVariable.loaded f.cells) (GroupLookup.loaded f.cells))
  | partialDouble => exact put_fits f.cells (doubled false (loaded f.cells))
  | fullDouble => exact put_fits f.cells (doubled true (loaded f.cells))
  | combine => exact h
  | accumulate => exact put_fits f.cells (added (loaded f.cells) (GroupVariable.loaded f.cells))

private theorem rest_fits (post : List Action) (f : Frame) (h : TripleFits (loaded f.cells)) :
    TripleFits (loaded (post.foldl applyCall f).cells) := by
  induction post generalizing f with
  | nil => exact h
  | cons a tail ih => exact ih _ (step_fits f a h)

private theorem selected (later : List Nat) (f : Frame) (i : Nat) :
    loaded (select later f i).cells = loaded f.cells := rfl

private theorem prelude (pre : List Action) (f : Frame)
    (h : pre = [.partialDouble] ∨ pre = [.fullDouble]) :
    TripleFits (loaded (pre.foldl applyCall f).cells) := by
  rcases h with rfl|rfl
  · exact put_fits f.cells (doubled false (loaded f.cells))
  · exact put_fits f.cells (doubled true (loaded f.cells))

private theorem window_fits (first later : List Nat) (init pre post : List Action)
    (table : Stack) (n : Nat) (pos : 0 < n)
    (h : pre = [.partialDouble] ∨ pre = [.fullDouble]) :
    TripleFits (loaded (windows first later init pre post table n).cells) := by
  cases n with
  | zero => contradiction
  | succ n =>
    rw [windows]
    apply rest_fits
    rw [selected]
    exact prelude _ _ h

def OperandsFit (out : Stack) :=
  Fits (field out 160) ∧ Fits (field out 192) ∧ Fits (field out 288)

/-- The last prelude writes X, Y and Z. Inversion preserves X and Y and
stores the four-word reciprocal at offset 288. No key, scalar, table or
incoming scratch bound is needed. -/
theorem windows_operands {ws : List Nat} {plan : Plan} (ok : program ws = some plan)
    (first later : List Nat) (table : Stack) :
    let last := windows first later plan.1 plan.2.1 plan.2.2.1 table plan.2.2.2
    OperandsFit (InvMachine.run (InvSetup.run last.cells)) := by
  intro last
  obtain ⟨pos,pre⟩ := lower_window ok
  have h : TripleFits (loaded last.cells) := window_fits _ _ _ _ _ _ _ pos pre
  let s := last.cells
  let out := InvMachine.run (InvSetup.run s)
  obtain ⟨inv,kept,_⟩ := InvMachine.slots s h.2.2
  change Fits (loaded out).x ∧ Fits (loaded out).y ∧ Fits (field out 288)
  rw [kept,inv]
  exact ⟨h.1,h.2.1,(GroupArithmetic.packed _ (Nat.mod_lt _ (by decide))).1⟩

/-- Recover the exact table and window schedule that produced this stack. -/
theorem operandStack_source {ws first later : List Nat} {s out : Stack} {regs : GroupOps.State}
    {p : SignatureInput.Point} {k t : Nat}
    (ok : operandStack ws first later s regs p k t = some out) :
    ∃ table plan, prepare ws s regs p k t = some table ∧ program ws = some plan ∧
      let last := windows first later plan.1 plan.2.1 plan.2.2.1 table plan.2.2.2
      out = InvMachine.run (InvSetup.run last.cells) := by
  unfold operandStack at ok
  obtain ⟨table,built,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨plan,parsed,ok⟩ := Option.bind_eq_some_iff.mp ok
  unfold inverseStack at ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,done⟩ := Option.bind_eq_some_iff.mp ok
  exact ⟨table,plan,built,parsed,(Option.some.inj done).symm⟩

theorem operandStack_fit {ws first later : List Nat} {s out : Stack} {regs : GroupOps.State}
    {p : SignatureInput.Point} {k t : Nat}
    (ok : operandStack ws first later s regs p k t = some out) :
    OperandsFit out := by
  obtain ⟨table,_,_,parsed,rfl⟩ := operandStack_source ok
  exact windows_operands parsed first later table

/-- Exhibit the table and plan from the successful execution and the
exact final operand stack consumed by its checked arithmetic. -/
theorem evaluate_operands {ws first later : List Nat} {s : Stack} {regs : GroupOps.State}
    {p : SignatureInput.Point} {k t : Nat} {v : Products}
    (ok : evaluate ws first later s regs p k t = some v) :
    ∃ table plan, prepare ws s regs p k t = some table ∧ program ws = some plan ∧
      let last := windows first later plan.1 plan.2.1 plan.2.2.1 table plan.2.2.2
      let out := InvMachine.run (InvSetup.run last.cells)
      OperandsFit out ∧ products ws regs out = some v := by
  unfold evaluate at ok
  obtain ⟨out,source,done⟩ := Option.bind_eq_some_iff.mp ok
  have fits := operandStack_fit source
  obtain ⟨table,plan,built,parsed,rfl⟩ := operandStack_source source
  exact ⟨table,plan,built,parsed,fits,done⟩

#print axioms lower_window
#print axioms windows_operands
#print axioms operandStack_source
#print axioms operandStack_fit
#print axioms evaluate_operands
end Fastpq.Security.DeployGroup
