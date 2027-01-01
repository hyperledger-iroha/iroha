import FastpqDeployGroupLoads

/-! Execute a field block against the mapped process in instruction order.
Each LDP reads just its selected half. Each STP checks and commits its
own pair from the source registers, including for in-place arithmetic. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open GroupSites (Kind code)
open GroupOps (Op State read put step)
open GroupScan (Field zero)
set_option maxRecDepth 16384
set_option maxHeartbeats 600000

private def helperStep (left right dst : Nat) (t : Process × State) :
    Op → Option (Process × State)
  | .load d e r high => do
    let p := if r then right else left
    let v ← inputPair t.1 (if high then p+16 else p)
    return (t.1,put (put t.2 d v.1) e v.2)
  | .store d e high => do
    let m ← DeployWide.pair t.1 (if high then dst+16 else dst)
      (read t.2 d).toUInt64 (read t.2 e).toUInt64
    return (m,step zero zero t.2 (.store d e high))
  | op => some (t.1,step zero zero t.2 op)

def helperBlock (kind : Kind) (m : Process) (left right dst : Nat) (regs : State) :
    Option (Process × State) :=
  (code kind).foldlM (helperStep left right dst) (m,regs)

private def beforeStore : Op → Bool
  | .store .. => false
  | _ => true

private def stores : List Op → Bool
  | [.store _ _ false,.store _ _ true] => true
  | _ => false

private theorem layout (kind : Kind) :
    let ops := code kind
    let n := ops.length-2
    (ops.take n).all beforeStore = true ∧ stores (ops.drop n) = true := by
  cases kind <;> exact ⟨rfl,rfl⟩

variable {m : Process} {left right : Nat} {x y : Field}

private theorem input_halves {p : Nat} (hx : getField m p = some x) :
    inputPair m p = some x.1 ∧ inputPair m (p+16) = some x.2 := by
  have eq := loadInputs_eq hx hx
  cases lo : inputPair m p <;> cases hi : inputPair m (p+16) <;>
    simp [loadInputs,lo,hi] at eq
  rw [← eq]
  exact ⟨rfl,rfl⟩

private theorem helperStep_eq (hx : getField m left = some x) (hy : getField m right = some y)
    (dst : Nat) (regs : State) (op : Op) (ok : beforeStore op = true) :
    helperStep left right dst (m,regs) op = some (m,step x y regs op) := by
  cases op <;> try rfl
  case store => contradiction
  rename_i d e r high
  obtain ⟨xl,xh⟩ := input_halves hx
  obtain ⟨yl,yh⟩ := input_halves hy
  cases r <;> cases high <;>
    simp only [helperStep,↓reduceIte,Bool.false_eq_true,xl,xh,yl,yh] <;> rfl

private theorem before_eq (hx : getField m left = some x) (hy : getField m right = some y)
    (dst : Nat) (regs : State) (ops : List Op) (ok : ops.all beforeStore = true) :
    ops.foldlM (helperStep left right dst) (m,regs) = some (m,ops.foldl (step x y) regs) := by
  induction ops generalizing regs with
  | nil => rfl
  | cons op ops ih =>
    obtain ⟨h,tail⟩ := Bool.and_eq_true_iff.mp ok
    simp only [List.foldlM_cons,helperStep_eq hx hy dst regs op h,Option.bind_eq_bind,
      Option.bind_some,List.foldl_cons]
    exact ih _ tail

private theorem read_store (regs : State) (out : Field) (i : Nat) :
    read {regs with out} i = read regs i := rfl

private theorem stores_eq (left right dst : Nat) (regs : State) (x y : Field)
    (ops : List Op) (ok : stores ops = true) :
    ops.foldlM (helperStep left right dst) (m,regs) =
      let s := ops.foldl (step x y) regs
      (putField m dst s.out).map fun t => (t,s) := by
  unfold stores at ok
  split at ok <;> try contradiction
  simp only [List.foldlM_cons,List.foldlM_nil,helperStep,putField,DeployReturn.storeRegs,
    List.foldl_cons,List.foldl_nil,step,GroupOps.stepWith,read_store,↓reduceIte,
    Bool.false_eq_true,Option.bind_eq_bind,Option.pure_def,Option.bind_assoc,
    Option.bind_some,Option.map_eq_bind,Function.comp_def]

/-- Every block has a read and arithmetic prefix followed by two STPs.
The complete registers, carry and process agree, even for overlapping
source and destination fields or a denied destination. -/
theorem helperBlock_eq (hx : getField m left = some x) (hy : getField m right = some y)
    (kind : Kind) (dst : Nat) (regs : State) :
    helperBlock kind m left right dst regs =
      let s := (code kind).foldl (step x y) regs
      (putField m dst s.out).map (fun t => (t,s)) := by
  obtain ⟨pre,post⟩ := layout kind
  unfold helperBlock
  rw [← List.take_append_drop ((code kind).length-2) (code kind),List.foldlM_append,
    before_eq hx hy dst regs _ pre,List.foldl_append]
  exact stores_eq left right dst _ _ _ _ post

#print axioms helperBlock_eq
end Fastpq.Security.DeployGroup
