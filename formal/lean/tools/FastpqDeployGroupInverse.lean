import FastpqDeployGroupRun
import FastpqDeployGroupField

/-! V2368 restores X4 from the X20 set during inversion setup. The two
STPs at V2369 and V2370 use X0/X1 and X2/X5. The existing inversion
model exposes its last result as a limb stack. Recover these four live
values and perform the two checked stores in the mapped group frame. -/
namespace Fastpq.Security.DeployGroup
open IteratorMapping (Process)
open GroupLookup (Stack)
open GroupScan (Field)
open GroupVariable (field)
open InvCode (imm mov stp)
set_option maxRecDepth 32000
set_option maxHeartbeats 1200000

/-- The final reduction result, before InvMachine writes the four limbs. -/
def inverseSources (s : Stack) : Field :=
  let t := InvSetup.run s
  let r := InvMachine.rounds InvColumns.zeroState InvColumns.zeroBank
    (InvMachine.read t) (t.x21-1)
  GroupRecode.limbs r.toNat

private def sourceReg (v : Field) : Nat → Option UInt64
  | 0 => some v.1.1.toUInt64
  | 1 => some v.1.2.toUInt64
  | 2 => some v.2.1.toUInt64
  | 5 => some v.2.2.toUInt64
  | _ => none

/-- Decode Rt, Rt2 and the scaled displacement for the checked STPs.
Both have Rn = 4 and nonnegative displacements. -/
private def inversePair (m : Process) (x4 : Nat) (v : Field) (w : Nat) : Option Process := do
  let lo ← sourceReg v (w%32)
  let hi ← sourceReg v (w/1024%32)
  DeployWide.pair m (x4 + 8*(w/32768%128)) lo hi

/-- Restore X4 from the address retained across the loop, decode the two
stores and write directly from the result registers. -/
def storeResult (ws : List Nat) (x20 : Nat) (m : Process) (v : Field) : Option Process := do
  let restore ← ws[2123]?
  let first ← ws[2124]?
  let last ← ws[2125]?
  guard (restore = mov 4 20 ∧ first = stp 0 1 4 0 ∧ last = stp 2 5 4 16)
  let t ← inversePair m x20 v first
  inversePair t x20 v last

theorem storeResult_eq {ws : List Nat} (restore : ws[2123]? = some (mov 4 20))
    (first : ws[2124]? = some (stp 0 1 4 0)) (last : ws[2125]? = some (stp 2 5 4 16))
    (x20 : Nat) (m : Process) (v : Field) :
    storeResult ws x20 m v = putField m x20 v := by
  unfold storeResult
  rw [restore,first,last]
  rfl

/-- The group starts at V245. Its ADD at index 1098 forms SP+288 in
X0. The two MOVs carry the address through X20 into the store base X4. -/
def inverseStore (ws : List Nat) (base : Nat) (m : Process) (out : Stack) : Option Process := do
  let add ← ws[1098]?
  let save ← ws[1100]?
  guard (add = imm 0x91000000 0 31 288 ∧ save = mov 20 0)
  let dst := add/1024%4096
  storeResult ws (base+dst) m (field out dst)

variable {ws : List Nat} {s out : Stack}

private theorem atIndex {start n : Nat} {vs : List Nat} (h : (ws.drop start).take n = vs)
    (i : Nat) (hi : i < n) : ws[start+i]? = vs[i]? := by
  simp only [← h,List.getElem?_take,hi,↓reduceIte,List.getElem?_drop]

private theorem inverseRan (ok : inverseStack ws s = some out) :
    InvSetup.matchesCode ws ∧ InvCode.check ws = true ∧ out = InvMachine.run (InvSetup.run s) := by
  unfold inverseStack at ok
  by_cases setup : InvSetup.matchesCode ws
  · cases code : InvCode.check ws <;>
      simp only [guard,setup,code,↓reduceIte,Option.bind_eq_bind,Option.bind_some,
        Option.pure_def,Option.some.injEq] at ok
    · contradiction
    · exact ⟨setup,rfl,ok.symm⟩
  · simp only [guard,setup,↓reduceIte] at ok
    contradiction

/-- The setup and exit words come from the two slices inspected by
inverseStack. No premise identifies the rest of ws with a fixture. -/
theorem inverseSites (ok : inverseStack ws s = some out) :
    ws[1098]? = some (imm 0x91000000 0 31 288) ∧
    ws[1100]? = some (mov 20 0) ∧ ws[2123]? = some (mov 4 20) ∧
    ws[2124]? = some (stp 0 1 4 0) ∧ ws[2125]? = some (stp 2 5 4 16) := by
  obtain ⟨setup,check,_⟩ := inverseRan ok
  unfold InvSetup.matchesCode at setup
  unfold InvCode.check at check
  have body := beq_iff_eq.mp check
  exact ⟨atIndex setup 0 (by decide),atIndex setup 2 (by decide),
    atIndex body 976 (by decide),atIndex body 977 (by decide),atIndex body 978 (by decide)⟩

theorem inverseSources_eq (ok : inverseStack ws s = some out) :
    (InvSetup.run s).x20 = 288 ∧ field out 288 = inverseSources s := by
  have address := (InvSetup.slots s).2.2.2.2.2.1
  refine ⟨address,?_⟩
  rw [(inverseRan ok).2.2,InvMachine.run]
  rw [address]
  exact (InvMachine.stored _ _).1

theorem inverseStore_eq (ok : inverseStack ws s = some out) (base : Nat) (m : Process) :
    inverseStore ws base m out = putField m (base+288) (field out 288) := by
  obtain ⟨addr,save,restore,first,last⟩ := inverseSites ok
  unfold inverseStore
  rw [addr,save]
  exact storeResult_eq restore first last _ _ _

theorem inverseStore_sources (ok : inverseStack ws s = some out) (base : Nat) (m : Process) :
    inverseStore ws base m out = putField m (base+(InvSetup.run s).x20) (inverseSources s) := by
  rw [inverseStore_eq ok,(inverseSources_eq ok).1,(inverseSources_eq ok).2]

theorem inverseStore_operand {first later : List Nat} {regs : GroupOps.State}
    {p : SignatureInput.Point} {k t : Nat}
    (ok : operandStack ws first later s regs p k t = some out) (base : Nat) (m : Process) :
    inverseStore ws base m out = putField m (base+288) (field out 288) := by
  unfold operandStack at ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  obtain ⟨_,_,ok⟩ := Option.bind_eq_some_iff.mp ok
  rw [inverseStore_sources ok,(inverseSources_eq ok).1,(inverseSources_eq ok).2]

#print axioms storeResult_eq
#print axioms inverseSites
#print axioms inverseSources_eq
#print axioms inverseStore_eq
#print axioms inverseStore_sources
#print axioms inverseStore_operand
end Fastpq.Security.DeployGroup
