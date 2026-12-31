import FastpqDeployGroupInvStep
import FastpqInvMachine

/-! The loop carries the current byte map and twice-delta. Each 59-step
batch loads only f[0] and g[0]. A taken back edge changes all four
operands in place. On exit the signed correction reloads both low words
and only the first cofactor row executes. -/
namespace Fastpq.Security.DeployGroup.Inversion
open IteratorMapping (Process)
open InvColumns (Bank State zeroBank zeroState updateOps terminalOps sign)
open InvLoop (Frame)
open InvMatrix (Mat)
set_option maxRecDepth 28000
set_option maxHeartbeats 1750000

/-- The signs and magnitudes set up for the column schedules. -/
def enter (m : Process) (flip : Bool) (v : Mat) : Cpu :=
  let p := sign (sign zeroBank flip 10 v.x.a) flip 11 v.x.b
  let q := sign (sign p flip 12 v.y.a) flip 13 v.y.b
  ⟨m,q,0⟩

def batch (base : Nat) (m : Process) (d : Int) : Option (Int × Mat) := do
  let f ← ldr base m 0
  let g ← ldr base m 32
  return InvCombine.batch ⟨d,f,g⟩

def back (base : Nat) (m : Process) (v : Mat) : Option Process := do
  let x ← updateOps.foldlM (step base zeroBank) (enter m false v)
  return x.mem

def terminal (base : Nat) (m : Process) (v : Mat) : Option (Process × Int) := do
  let f ← ldr base m 0
  let g ← ldr base m 32
  let x ← terminalOps.foldlM (step base zeroBank) (enter m (InvSign.flip v.x f g) v)
  let n ← recover base x 64 5 3
  return (x.mem,InvFold.canonical (InvLinear.decode n))

/-- The index counts the remaining taken B.NE branches. -/
def rounds (base : Nat) (m : Process) (d : Int) : Nat → Option (Process × Int)
  | 0 => do
    let v ← batch base m d
    terminal base m v.2
  | k+1 => do
    let v ← batch base m d
    let t ← back base m v.2
    rounds base t v.1 k

variable {base : Nat} {m : Process} {a : Frame}

theorem batch_eq (r : Rights base m) (h : Maps base m (frameBank a)) :
    batch base m a.s.d = some (InvCombine.batch a.s) := by
  simp only [batch,ldr_eq r h (off:=0) (by decide),ldr_eq r h (off:=32) (by decide),
    Option.bind_eq_bind,Option.bind_some,Option.pure_def,batch_low]

private def beginAt (a : Frame) (b : Bool) (v : Mat) :=
  InvColumns.start zeroState b v a.s.f a.s.g a.u a.v

theorem back_eq (r : Rights base m) (h : Maps base m (frameBank a)) :
    ∃ t, back base m (InvCombine.batch a.s).2 = some t ∧ Effect base m t ∧
      Maps base t (frameBank (InvColumns.advance zeroState zeroBank a)) := by
  let v := (InvCombine.batch a.s).2
  let s := beginAt a false v
  obtain ⟨t,ran,e,after⟩ := steps_eq r (s:=s) h (update_safe zeroBank s)
  have same : enter m false v = cpu m s := rfl
  refine ⟨t,?_,e,?_⟩
  · change back base m v = _
    rw [back,same,ran]
    rfl
  intro off ok
  exact (after off ok).trans (slot_eq _ _ (advanced a zeroState zeroBank) ok.1 ok.2)

theorem terminal_eq (r : Rights base m) (h : Maps base m (frameBank a)) :
    ∃ t, terminal base m (InvCombine.batch a.s).2 =
        some (t,InvColumns.last zeroState zeroBank a) ∧ Effect base m t := by
  let v := (InvCombine.batch a.s).2
  let neg := InvSign.flip v.x (frameBank a 0) (frameBank a 32)
  let s := beginAt a neg v
  obtain ⟨t,ran,e,after⟩ := steps_eq r (s:=s) h (terminal_safe zeroBank s)
  have same : enter m neg v = cpu m s := rfl
  have rd := recover_eq (s:=terminalOps.foldl (InvColumns.exec zeroBank) s)
    (e.rights r) after (off:=64) (by decide) (by decide) 5 3
  refine ⟨t,?_,e⟩
  change terminal base m v = _
  simp only [terminal,ldr_eq r h (off:=0) (by decide),ldr_eq r h (off:=32) (by decide),
    Option.bind_eq_bind,Option.bind_some]
  erw [same,ran]
  simp only [Option.bind_some,rd]
  rfl

theorem rounds_eq (r : Rights base m) (h : Maps base m (frameBank a)) (k : Nat) :
    ∃ t, rounds base m a.s.d k = some (t,InvMachine.rounds zeroState zeroBank a k) ∧
      Effect base m t := by
  induction k generalizing a m with
  | zero =>
    obtain ⟨t,done,e⟩ := terminal_eq r h
    refine ⟨t,?_,e⟩
    rw [rounds,batch_eq r h,InvMachine.rounds]
    exact done
  | succ k ih =>
    obtain ⟨t,wr,e,h'⟩ := back_eq r h
    obtain ⟨u,done,f⟩ := ih (e.rights r) h'
    refine ⟨u,?_,e.trans f⟩
    simp only [rounds,batch_eq r h,Option.bind_eq_bind,Option.bind_some,wr,
      InvMachine.rounds]
    exact done

#print axioms batch_eq
#print axioms back_eq
#print axioms terminal_eq
#print axioms rounds_eq
end Fastpq.Security.DeployGroup.Inversion
