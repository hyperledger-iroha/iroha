import FastpqDeployNormalStepTag

/-! TBZ selects the transaction-owned call or the prepared-key helper.
Both results stop at the next callee entry. -/
namespace Fastpq.Security.DeployFlow.Normal.Step
open GuardSave (CPU)
open WideStack (Stack)
open DeployFile (instructions)
open Digest (load)
set_option maxHeartbeats 1100000
set_option maxRecDepth 21000

def decision (s : Nat) (a : CPU) : Option CPU := do
  let b ← block s 4 a
  block s 3 b

def pointer (a : CPU) := load a.mem ((a.reg 22).toNat+64)
def fallback (a : CPU) : Prop := pointer a = 0 ∨ (a.reg 28).toNat%2 = 0

structure Called (s : Nat) (a b : CPU) : Prop where
  sp : b.sp = a.sp
  mem : b.mem = a.mem
  x21 : b.reg 21 = a.reg 21
  x22 : b.reg 22 = a.reg 22
  x23 : b.reg 23 = pointer a
  x27 : b.reg 27 = a.reg 27
  x28 : b.reg 28 = a.reg 28
  tx : fallback a → b.pc = s+0x105bc3b3c ∧ b.reg 30 = (s+0x105bc734c).toUInt64 ∧
      b.reg 0 = (a.sp+2168).toUInt64 ∧ b.reg 1 = a.reg 21
  key : ¬fallback a → b.pc = s+0x105bbc890 ∧ b.reg 30 = (s+0x105bc70b8).toUInt64 ∧
      b.reg 8 = (a.sp+2264).toUInt64 ∧ b.reg 0 = a.reg 22

private def value (a : CPU) := (if pointer a == 0 then 0 else (a.reg 28).toNat%2^32).toUInt64
private def dest (a : CPU) := a.pc+12+(if (value a).toNat%2 = 0 then 664 else 4)
private abbrev picked (a : CPU) : CPU :=
  ⟨a.sp,dest a,GuardSave.set (GuardSave.set a.reg 23 (pointer a)) 8 (value a),a.mem⟩

private theorem selection (a : CPU) : (selectOps.foldl step ⟨a,false⟩).cpu = picked a := by
  simp (disch := decide) only [selectOps,List.foldl_cons,List.foldl_nil,step,GuardSave.set,↓reduceIte]
  rfl

private theorem target {a : CPU} {s : Nat} (pos : a.pc = s+0x105bc709c) :
    (picked a).pc = if pointer a = 0 ∨ (a.reg 28).toNat%2 = 0 then
      s+0x105bc7340 else s+0x105bc70ac := by
  have aux (x y : UInt64) :
      a.pc+12+(if ((if x == 0 then 0 else y.toNat%2^32).toUInt64).toNat%2 = 0
        then 664 else 4) =
      if x = 0 ∨ y.toNat%2 = 0 then s+0x105bc7340 else s+0x105bc70ac := by
    simp only [beq_iff_eq,pos]
    by_cases z : x = 0
    · rw [DeployStrictExit.selected z,DeployStrictExit.selected (Or.inl z)]
      rfl
    · rw [otherwiseBranch z,GuardPowerBytes.repr (by omega)]
      simp only [z,false_or]
      rw [Nat.mod_mod_of_dvd _ (show 2 ∣ 2^32 by decide)]
      split <;> omega
  exact aux (pointer a) (a.reg 28)

private def callOps (d k y z off : Nat) : List Op :=
  [.core (.addSP d k),.core (.mov y z),.back off]

private theorem normalEffect (b : CPU) :
    let out := ((callOps 0 2168 1 21 14348).foldl step ⟨b,false⟩).cpu
    out = ⟨b.sp,b.pc+8-14348,
      GuardSave.set (GuardSave.set (GuardSave.set b.reg 0 (b.sp+2168).toUInt64) 1 (b.reg 21))
        30 (b.pc+12).toUInt64,b.mem⟩ := by rfl

private theorem keyEffect (b : CPU) :
    let out := ((callOps 8 2264 0 22 43044).foldl step ⟨b,false⟩).cpu
    out = ⟨b.sp,b.pc+8-43044,
      GuardSave.set (GuardSave.set (GuardSave.set b.reg 8 (b.sp+2264).toUInt64) 0 (b.reg 22))
        30 (b.pc+12).toUInt64,b.mem⟩ := by rfl

private theorem assigned {a : CPU} {s : Nat} (code : Code a.mem s) (pos : a.pc = s+0x105bc709c) :
    block s 4 a = some (picked a) := by
  have rd : instructions a.mem s a.pc 4 = some gate := by rw [pos]; exact code.choose
  exact (folded rd decoded.2.2.2.2.2.1).trans (congrArg some (selection a))

theorem called {a : CPU} {s : Nat} (code : Code a.mem s) (pos : a.pc = s+0x105bc709c) :
    ∃ b, decision s a = some b ∧ Called s a b := by
  have r := assigned code pos
  have p := target (a:=a) (s:=s) pos
  have m : (picked a).mem = a.mem := by rfl
  have a1 : (picked a).sp = a.sp := by rfl
  have a2 : (picked a).reg 21 = a.reg 21 := by rfl
  have a3 : (picked a).reg 22 = a.reg 22 := by rfl
  have a4 : (picked a).reg 23 = pointer a := by rfl
  have a5 : (picked a).reg 27 = a.reg 27 := by rfl
  have a6 : (picked a).reg 28 = a.reg 28 := by rfl
  unfold decision
  rw [r,Option.bind_eq_bind,Option.bind_some]
  generalize hb : picked a = b at p m a1 a2 a3 a4 a5 a6 ⊢
  generalize hx : pointer a = x at p
  by_cases normalPath : x = 0 ∨ (a.reg 28).toNat%2 = 0
  · rw [DeployStrictExit.selected normalPath] at p
    rw [← hx] at normalPath
    have rd : instructions b.mem s b.pc 3 = some normal := by
      rw [m,p];exact code.tx
    have normalRun := folded rd decoded.2.2.2.2.2.2.2
    rw [show [Op.core (.addSP 0 2168),.core (.mov 1 21),.back 14348] =
      callOps 0 2168 1 21 14348 by rfl, normalEffect] at normalRun
    refine ⟨_,normalRun,a1,m,a2,a3,a4,a5,a6,?_,
      fun bad => False.elim (bad normalPath)⟩
    intro _
    refine ⟨?_,?_,by rw [← a1];rfl,?_⟩
    · change b.pc+8-14348 = _
      omega
    · change (b.pc+12).toUInt64 = _
      rw [p]
    · exact a2
  · rw [otherwiseBranch normalPath] at p
    rw [← hx] at normalPath
    have rd : instructions b.mem s b.pc 3 = some prepared := by
      rw [m,p];exact code.key
    have keyRun := folded rd decoded.2.2.2.2.2.2.1
    rw [show [Op.core (.addSP 8 2264),.core (.mov 0 22),.back 43044] =
      callOps 8 2264 0 22 43044 by rfl, keyEffect] at keyRun
    refine ⟨_,keyRun,a1,m,a2,a3,a4,a5,a6,
      fun bad => False.elim (normalPath bad),?_⟩
    intro _
    refine ⟨?_,?_,by rw [← a1];rfl,?_⟩
    · change b.pc+8-43044 = _
      omega
    · change (b.pc+12).toUInt64 = _
      rw [p]
    · exact a3

#print axioms called
end Fastpq.Security.DeployFlow.Normal.Step
