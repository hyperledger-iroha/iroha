import FastpqDeployArgsDecode

/-! Dataflow between the verifier's four argument saves and its three
calls. Only X19–X22 cross the gaps. Every read of a volatile register
after a gap requires a local definition. The projected plan uses the update ABI. The caller proof
derives the restored registers and return link from each callee. -/
namespace Fastpq.Security.DeployArgs
open ScalarMachine (Caller)
open DeployReloc (entry updateEntry)
open PlatformBorrow (keyPtr sigPtr msgPtr Regions)
open WideStack (sp)
set_option maxHeartbeats 1000000
set_option maxRecDepth 28000

abbrev File := Nat → Option Nat

private def assign (r : File) (d x : Nat) : File := fun i =>
  if i = d then some x else r i

def applyOp (base : Nat) (r : File) : Op → Option File
  | .move d n => (r n).map (assign r d)
  | .add d n imm => do
    let x ← if n = 31 then some base else r n
    return assign r d ((x+imm)%2^64)
  | .small d imm => some (assign r d imm)
  | .branch _ => none

def retain (r : File) : File := fun i =>
  if 19 ≤ i ∧ i ≤ 22 then r i else none

private def arrive (s pc ctx src len delta : Nat) : Option Args := do
  guard (pc+16 < 2^64 ∧ delta ≤ pc+12 ∧ pc+12-delta = s+updateEntry)
  return ⟨ctx,src,len,pc+12-delta,pc+16⟩

private def argument : Op → Bool
  | .move d _ | .add d _ _ | .small d _ => d < 3
  | .branch _ => false

private def update (s base pc : Nat) (r : File) (x y z call : Op) :
    Option Args := do
  guard (argument x && argument y && argument z)
  let t ← applyOp base r x
  let u ← applyOp base t y
  let v ← applyOp base u z
  let .branch d := call | none
  arrive s pc (← v 0) (← v 1) (← v 2) d

def saved (a : Caller) (before : List Op) : Option File := do
  let [x,y,z,w] := before | none
  let t ← applyOp (sp a) (fun i => some (a.reg i).toNat) x
  let t ← applyOp (sp a) t y
  let t ← applyOp (sp a) t z
  let t ← applyOp (sp a) t w
  return retain t

def issue (s base pc : Nat) (t : File) : List Op → Option Args
  | x::y::z::w::_ => update s base pc t x y z w
  | _ => none

def run (a : Caller) (s : Nat) (before calls : List Op) : Option Plan := do
  guard (calls.length = 12)
  let t ← saved a before
  let first ← issue s (sp a) (s+entry+4*70) t calls
  let second ← issue s (sp a) first.link t (calls.drop 4)
  let third ← issue s (sp a) second.link t (calls.drop 8)
  return ⟨first,second,third⟩

private theorem reached {s : Nat} (fit : s+0x118d08000 ≤ 2^64)
    (i delta ctx src len : Nat) (valid : i = 70 ∧ delta = 21816 ∨ i = 74 ∧ delta = 21832 ∨
    i = 78 ∧ delta = 21848) :
    arrive s (s+entry+4*i) ctx src len delta =
      some ⟨ctx,src,len,s+updateEntry,s+entry+4*(i+4)⟩ := by
  have h : s+entry+4*i+16 < 2^64 ∧ delta ≤ s+entry+4*i+12 ∧
      s+entry+4*i+12-delta = s+updateEntry := by
    unfold entry updateEntry
    omega
  rw [arrive,show s+entry+4*(i+4) = s+entry+4*i+16 by omega]
  simp only [h.1,h.2.1,h.2.2,and_self,guard,↓reduceIte]
  rfl

def regs (a : Caller) : File :=
  let r := fun i => some (a.reg i).toNat
  retain (assign (assign (assign (assign r 21 (a.reg 3).toNat) 22 (a.reg 2).toNat)
    19 (a.reg 1).toNat) 20 (a.reg 0).toNat)

theorem beginEq (a : Caller) : saved a saves = some (regs a) := by rfl

private theorem callOne (a : Caller) (s pc : Nat) :
    update s (sp a) pc (regs a) (.add 0 31 96) (.move 1 19) (.small 2 32) (.branch 21816) =
      arrive s pc ((sp a+96)%2^64) (sigPtr a) 32 21816 := by rfl

private theorem callTwo (a : Caller) (s pc : Nat) :
    update s (sp a) pc (regs a) (.add 0 31 96) (.add 1 20 64) (.small 2 32) (.branch 21832) =
      arrive s pc ((sp a+96)%2^64) ((keyPtr a)%2^64) 32 21832 := by rfl

private theorem callThree (a : Caller) (s pc : Nat) :
    update s (sp a) pc (regs a) (.add 0 31 96) (.move 1 22) (.move 2 21) (.branch 21848) =
      arrive s pc ((sp a+96)%2^64) (msgPtr a) (a.reg 3).toNat 21848 := by rfl

private theorem through {a : Caller} {s : Nat} {before calls : List Op} {r : File} {x y z : Args}
    (n : calls.length = 12)
    (beginning : saved a before = some r)
    (first : issue s (sp a) (s+entry+4*70) r calls = some x)
    (second : issue s (sp a) x.link r (calls.drop 4) = some y)
    (third : issue s (sp a) y.link r (calls.drop 8) = some z) :
    run a s before calls = some ⟨x,y,z⟩ := by
  simp only [run,n,guard,↓reduceIte,beginning,first,second,third,Option.bind_eq_bind,
    Option.bind_some,Option.pure_def]

theorem executed {a : Caller} {s : Nat} (fit : s+0x118d08000 ≤ 2^64) (room : Regions a) :
    run a s saves blocks = some (expected a s) := by
  have ctx : (sp a+96)%2^64 = sp a+96 := Nat.mod_eq_of_lt (by have := room.frame; omega)
  have key : (keyPtr a)%2^64 = keyPtr a := Nat.mod_eq_of_lt (by have := room.second; omega)
  have one := (callOne a s (s+entry+4*70)).trans
    (reached fit 70 21816 _ _ _ (by decide))
  have two := (callTwo a s (s+entry+4*74)).trans
    (reached fit 74 21832 _ _ _ (by decide))
  have three := (callThree a s (s+entry+4*78)).trans
    (reached fit 78 21848 _ _ _ (by decide))
  rw [ctx] at one three
  rw [ctx,key] at two
  unfold expected
  refine through rfl (beginEq a) ?_ ?_ ?_
  · exact one
  · exact two
  · exact three

#print axioms executed
end Fastpq.Security.DeployArgs
