import FastpqDeployGroupBounds
import FastpqDeployGroupProducts

/-! Run the group schedule on the fetched instructions and the two
tables read at the ADRP sites. The first table lookup uses the top
digit. The loop uses the second table for its 63 signed selections.
The last two blocks retain the register values for the mapped
output stores. Their point projection agrees with GroupPath. -/
namespace Fastpq.Security.DeployGroup
open GroupLookup (Stack)
open GroupRecode (loop digit)
open GroupWindows (Action applyCall reuse variableRow)
open GroupBuild (Frame)
open GroupText (constants)
open IteratorMapping (Process)
open SignatureInput (Point)
set_option maxRecDepth 30000
set_option maxHeartbeats 1100000

@[noinline] def select (data : List Nat) (r : Frame) (i : Nat) : Frame :=
  let d := digit r.cells true i
  let tmp := GroupLookup.store r.cells (GroupLookup.raw (loop i) data d)
  ⟨GroupVariable.store tmp (variableRow tmp i)⟩

def windows (first later : List Nat) (init pre post : List Action) (s : Stack) : Nat → Frame
  | 0 => init.foldl applyCall (select first ⟨s⟩ 63)
  | n+1 =>
    let t := pre.foldl applyCall (reuse s (windows first later init pre post s n))
    post.foldl applyCall (select later t (62-n))

theorem windows_eq (init pre post : List Action) (s : Stack) (n : Nat) :
    windows constants constants init pre post s n = GroupWindows.chain init pre post s n := by
  induction n with
  | zero => rfl
  | succ n ih =>
    rw [windows,ih,GroupWindows.chain]
    rfl

def program (ws : List Nat) : Option (List Action × List Action × List Action × Nat) := do
  guard (GroupWindows.Code ws)
  let init ← GroupWindows.calls ws 609 4
  let pre ← GroupWindows.calls ws 614 3
  let post ← GroupWindows.calls ws 1080 17
  let cost ← GroupFlow.analyze (GroupDecode.scan 0 ws)
  return (init,pre,post,cost.windows)

def prepare (ws : List Nat) (s : Stack) (regs : GroupOps.State) (p : Point) (k t : Nat) :
    Option Stack := do
  guard (GroupRecode.Code ws)
  let base := GroupRecode.packed s k t
  let calls ← GroupBuild.schedule ws
  let initial := GroupBuild.write base 0 (GroupArithmetic.initial regs p)
  return (calls.foldl GroupBuild.applyCall ⟨initial⟩).cells

/-- Representation invariants for the two four-word store sources. -/
structure Products.Valid (p : Products) : Prop where
  xFits : GroupWords.Fits p.x
  yFits : GroupWords.Fits p.y
  xLt : GroupScan.unpack p.x < SignatureInput.prime
  yLt : GroupScan.unpack p.y < SignatureInput.prime

theorem products_valid {ws : List Nat} {regs : GroupOps.State} {out : Stack} {p : Products}
    (ok : products ws regs out = some p) : p.Valid := by
  obtain ⟨hx,hy⟩ := products_fields ok
  have x := canonical_bounds regs (GroupVariable.field out 160) (GroupVariable.field out 288)
  have y := canonical_bounds regs (GroupVariable.field out 192) (GroupVariable.field out 288)
  rw [← hx] at x
  rw [← hy] at y
  exact ⟨x.1,y.1,x.2,y.2⟩

/-- Check the inversion setup and loop before exposing the updated limb stack. -/
def inverseStack (ws : List Nat) (s : Stack) : Option Stack := do
  guard (InvSetup.matchesCode ws)
  let t := InvSetup.run s
  guard (InvCode.check ws)
  return InvMachine.run t

def complete (ws : List Nat) (regs : GroupOps.State) (s : Stack) : Option Products := do
  let out ← inverseStack ws s
  products ws regs out

/-- The two coordinates and reciprocal are the live inputs to the final
product blocks. Keep the actual stack after the last signed window and
inversion so the caller can recover those inputs before multiplication. -/
def operandStack (ws first later : List Nat) (s : Stack) (regs : GroupOps.State)
    (p : Point) (k t : Nat) : Option Stack := do
  let table ← prepare ws s regs p k t
  let plan ← program ws
  let last := windows first later plan.1 plan.2.1 plan.2.2.1 table plan.2.2.2
  inverseStack ws last.cells

def evaluate (ws first later : List Nat) (s : Stack) (regs : GroupOps.State)
    (p : Point) (k t : Nat) : Option Products := do
  let out ← operandStack ws first later s regs p k t
  products ws regs out

private theorem grouped (ws first later : List Nat) (s : Stack) (regs : GroupOps.State)
    (p : Point) (k t : Nat) :
    evaluate ws first later s regs p k t = (do
      let table ← prepare ws s regs p k t
      let plan ← program ws
      let last := windows first later plan.1 plan.2.1 plan.2.2.1 table plan.2.2.2
      complete ws regs last.cells) := by
  simp only [evaluate,operandStack,complete,Option.bind_eq_bind,Option.bind_assoc]

theorem valid_bind {α : Type} {x : Option α} {f : α → Option Products} {p : Products}
    (ok : (x >>= f) = some p) (next : ∀ a, f a = some p → p.Valid) : p.Valid := by
  obtain ⟨a,_,eq⟩ := Option.bind_eq_some_iff.mp ok
  exact next a eq

theorem evaluate_valid {ws first later : List Nat} {s : Stack} {regs : GroupOps.State}
    {p : Point} {k t : Nat} {v : Products} (ok : evaluate ws first later s regs p k t = some v) :
    v.Valid := by
  unfold evaluate at ok
  exact valid_bind ok fun _ => products_valid

variable {proc : Process} {slide : Nat}
variable (h : GroupLink.Mapped proc slide) (v : ScalarLink.Valid slide)
include h v

private theorem prepared (s : Stack) (regs : GroupOps.State) (p : Point) (k t : Nat) :
    prepare GroupText.text s regs p k t =
      (GroupRecode.execute proc slide s k t).bind (fun u =>
        GroupBuild.execute proc slide u (GroupArithmetic.initial regs p)) := by
  simp only [prepare,GroupRecode.execute,GroupBuild.execute,GroupLink.group h v,guard,
    GroupRecode.sites,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some]

private theorem scheduled :
    program GroupText.text = GroupWindows.program proc slide := by
  simp only [GroupWindows.program,GroupLink.group h v,Option.bind_eq_bind,Option.bind_some,program]

private theorem completed (regs : GroupOps.State) (s : Stack) :
    (complete GroupText.text regs s).map Products.point = InvMachine.complete proc slide regs s := by
  simp only [complete,inverseStack,InvMachine.complete,InvMachine.fetch h v,guard,InvSetup.sites.1,
    InvCode.checked,↓reduceIte,Option.pure_def,Option.bind_eq_bind,Option.bind_some,Option.map_some,
    products_eq]

omit h v in
private theorem compose {α β γ δ : Type}
    {x : Option α} {y : α → Option α} {seed : Option α} {p q : Option β}
    {step : β → α → γ} {iter : α → Option γ} {f g : γ → Option δ}
    (a : seed = x.bind y) (b : p = q)
    (c : ∀ u, p.map (fun r => step r u) = iter u)
    (e : ∀ r, f r = g r) :
    (seed >>= fun u => q >>= fun r => f (step r u)) =
      (x.bind fun i => (y i).bind fun u => (iter u).bind g) := by
  have call : (seed >>= fun u => q >>= fun r => f (step r u)) =
      seed.bind (fun u => (iter u).bind g) := by
    cases seed with
    | none => rfl
    | some u =>
      change (q >>= fun r => f (step r u)) = (iter u).bind g
      rw [← b,← c u]
      cases p with
      | none => rfl
      | some r => exact e _
  rw [call,a,Option.bind_assoc]

omit v h in
private theorem windowRun {proc : Process} {slide : Nat} (table : Stack) :
    (GroupWindows.program proc slide).map (fun plan =>
      (windows constants constants plan.1 plan.2.1 plan.2.2.1 table plan.2.2.2).cells) =
      GroupWindows.execute proc slide table := by
  unfold GroupWindows.execute
  exact congrArg (fun f => (GroupWindows.program proc slide).map f)
    (funext fun _ => congrArg Frame.cells (windows_eq _ _ _ _ _))

theorem evaluate_eq (s : Stack) (regs : GroupOps.State) (p : Point) (k t : Nat) :
    (evaluate GroupText.text constants constants s regs p k t).map Products.point =
      GroupPath.projected proc slide s regs p k t := by
  simp only [grouped,Option.bind_eq_bind,Option.map_bind,Function.comp_def]
  exact compose
    (step:=fun (plan : List Action × List Action × List Action × Nat) table =>
      (windows constants constants plan.1 plan.2.1 plan.2.2.1 table plan.2.2.2).cells)
    (f:=fun last => (complete GroupText.text regs last).map Products.point)
    (prepared h v s regs p k t) (scheduled h v).symm
    (windowRun (proc:=proc) (slide:=slide)) (completed h v regs)

#print axioms windows_eq
#print axioms products_valid
#print axioms evaluate_valid
#print axioms evaluate_eq
end Fastpq.Security.DeployGroup
