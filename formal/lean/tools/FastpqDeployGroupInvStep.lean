import FastpqDeployGroupInvStore

/-! Each matrix application runs in schedule order. LDR and STR use
the current byte map. During reduction, LDP and LDR recover three
previously spilled limbs. The other two limbs remain in registers. -/
namespace Fastpq.Security.DeployGroup.Inversion
open IteratorMapping (Process)
open InvColumns (Bank State Op exec)
open InvCode (Column)
open InvLinear (Result decode)
open InvOperands (Words load)
open PlatformProcess (allow)
set_option maxRecDepth 26000
set_option maxHeartbeats 1500000

structure Cpu where
  mem : Process
  r : Bank
  carry : Int

def cpu (m : Process) (s : State) : Cpu := ⟨m,s.r,s.carry⟩

/-- LDP X0,X1 followed by the LDR of the third low limb. -/
def recover (base : Nat) (x : Cpu) (off lo hi : Nat) : Option Result := do
  guard (allow x.mem false (base+off) 16)
  let a := image base x.mem off
  let b := image base x.mem (off+8)
  let c ← ldr base x.mem (off+16)
  return ⟨⟨a,b,c,x.r lo⟩,x.r hi⟩

private def registers (r dead : Bank) (mid : Nat) (c : Column) (w : Words) :=
  let put := InvColumns.put
  let t := put (put (put r 6 (dead 6)) 4 (dead 4)) c.hi (dead c.hi)
  put (put (put (put t 0 w.w0) 1 w.w1) mid w.w2) c.lo w.w3

def fold (base : Nat) (dead : Bank) (x : Cpu) (row mid : Nat) (c : Column) : Option Cpu := do
  let off := 64+32*row
  let p ← recover base x off c.lo c.hi
  let r := registers x.r dead mid c (load (InvFold.loose (decode p)))
  let t ← putField x.mem (base+off) (fieldOf ⟨r 0,r 1,r mid,r c.lo⟩)
  return ⟨t,r,dead 31⟩

def step (base : Nat) (dead : Bank) (x : Cpu) (op : Op) : Option Cpu :=
  match op with
  | .ldr d off => do
    let v ← ldr base x.mem off
    return {x with r := InvColumns.put x.r d v}
  | .str d off => do
    let t ← str base x.mem off (x.r d)
    return {x with mem := t}
  | .fold row mid c => fold base dead x row mid c
  | op => some (cpu x.mem (exec dead ⟨x.r,image base x.mem,x.carry⟩ op))

variable {base off : Nat} {m : Process} {s : State}

theorem recover_eq (r : Rights base m) (h : Maps base m s.sp)
    (i : slot off) (bound : off+24 ≤ 128) (lo hi : Nat) :
    recover base (cpu m s) off lo hi = some (InvColumns.pending s off lo hi) := by
  have j : slot (off+8) := by unfold slot at *; omega
  have k : slot (off+16) := by unfold slot at *; omega
  simp only [recover,cpu,guard,r.2 false off 16 (by omega),↓reduceIte,Option.pure_def,
    Option.bind_eq_bind,Option.bind_some,ldr_eq r h k,h _ i,h _ j,InvColumns.pending]

private theorem register_fit {row mid : Nat} {c : Column}
    (ok : Safe s (.fold row mid c)) (dead : Bank) (x : Int) :
    let r := registers s.r dead mid c (load x)
    InvOperands.Fits ⟨r 0,r 1,r mid,r c.lo⟩ := by
  obtain ⟨_,a,b,d,e,f⟩ := ok
  simp only [registers,InvColumns.put,Ne.symm d,Ne.symm e,Ne.symm f,Ne.symm a,Ne.symm b,
    show (0:Nat) ≠ 1 by decide,↓reduceIte]
  exact (InvOperands.loaded x).1

theorem fold_eq {row mid : Nat} {c : Column} (dead : Bank) (r : Rights base m)
    (h : Maps base m s.sp) (ok : Safe s (.fold row mid c)) :
    ∃ t, fold base dead (cpu m s) row mid c = some (cpu t (InvColumns.reduce s dead row mid c)) ∧
      Effect base m t ∧ Maps base t (InvColumns.reduce s dead row mid c).sp := by
  let off := 64+32*row
  have rowLt : row < 2 := ok.1
  have i : slot off := by unfold slot off; omega
  have cap : off+32 ≤ 128 := by unfold off; omega
  have rd := recover_eq r h i (by omega) c.lo c.hi
  let n := InvFold.loose (decode (InvColumns.pending s off c.lo c.hi))
  obtain ⟨t,wr,e,after⟩ := store_words r h i.1 cap (register_fit ok dead n)
  refine ⟨t,?_,e,after⟩
  unfold fold
  dsimp only
  rw [rd]
  simp only [Option.bind_eq_bind,Option.bind_some]
  change (putField m (base+off) _).bind _ = _
  erw [wr]
  rfl

theorem step_eq {op : Op} (dead : Bank) (r : Rights base m) (h : Maps base m s.sp)
    (ok : Safe s op) :
    ∃ t, step base dead (cpu m s) op = some (cpu t (exec dead s op)) ∧
      Effect base m t ∧ Maps base t (exec dead s op).sp := by
  cases op with
  | ldr d off =>
    refine ⟨m,?_,.refl _ _,h⟩
    simp only [step,cpu,ldr_eq r h ok,Option.bind_eq_bind,Option.bind_some]
    rfl
  | str d off =>
    obtain ⟨t,wr,e,after⟩ := str_eq r h ok.1 ok.2
    refine ⟨t,?_,e,after⟩
    simp only [step,cpu,wr,Option.bind_eq_bind,Option.bind_some]
    rfl
  | fold row mid c => exact fold_eq dead r h ok
  | _ => exact ⟨m,rfl,.refl _ _,h⟩

theorem steps_eq {ops : List Op} {dead : Bank} (r : Rights base m) (h : Maps base m s.sp)
    (ok : SafeList dead s ops) :
    ∃ t, ops.foldlM (step base dead) (cpu m s) =
        some (cpu t (ops.foldl (exec dead) s)) ∧
      Effect base m t ∧ Maps base t (ops.foldl (exec dead) s).sp := by
  induction ops generalizing s m with
  | nil => exact ⟨m,rfl,.refl _ _,h⟩
  | cons op ops ih =>
    obtain ⟨t,wr,e,after⟩ := step_eq dead r h ok.1
    obtain ⟨u,go,f,last⟩ := ih (e.rights r) after ok.2
    refine ⟨u,?_,e.trans f,last⟩
    rw [List.foldlM_cons,wr]
    exact go

#print axioms recover_eq
#print axioms fold_eq
#print axioms step_eq
#print axioms steps_eq
end Fastpq.Security.DeployGroup.Inversion
