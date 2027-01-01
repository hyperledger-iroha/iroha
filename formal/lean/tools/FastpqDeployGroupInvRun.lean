import FastpqDeployGroupInvSetup
import FastpqDeployGroupInvLoop
import FastpqDeployGroupInverse
import FastpqDeployGroupCounterCode

/-! Run the inversion on the incoming process. Match both column
schedules to their instruction slices and check the registers kept
across the counted loop. Only the final four result limbs leave it. -/
namespace Fastpq.Security.DeployGroup.Inversion
open IteratorMapping (Process)
open GroupScan (Field unpack)
open GroupText (text)
open InvColumns (encode updateOps terminalOps zeroState zeroBank)
open InvCode (mov stp)
set_option maxRecDepth 34000
set_option maxHeartbeats 3500000

/-- CCMP changes only the flags. For CMP and TST the encoded destination
is XZR. A pair load has two destinations. All stack accesses in the
matched body use offsets without writeback. -/
def preserves (counting : Bool) (w : Nat) : Bool :=
  w == 0xfa5f1028 || (Counter.destinations w).any fun ds =>
    !(ds.contains 20) && (!counting || (!(ds.contains 21) && !(ds.contains 22)))

def control (ws : List Nat) : Prop :=
  ((ws.drop 1101).take 45).all (preserves false) = true ∧
  ((ws.drop 1147).take 874).all (preserves true) = true ∧
  (ws.drop 2021).take 3 = InvCode.branch ∧
  2023 - (2^19 - (InvCode.branch[2]?.getD 0)/32%2^19) = 1147 ∧
  ((ws.drop 2024).take 99).all (preserves false) = true
  deriving Decidable

theorem control_text : control text := by
  refine ⟨?_,?_,InvCode.entryControl.2.1,InvCode.entryControl.2.2,?_⟩
  all_goals decide +kernel

def columns (ws : List Nat) : Prop :=
  (ws.drop 1147).take 266 = InvCode.signs false ++ updateOps.flatMap encode ∧
  (ws.drop 2024).take 79 =
    [InvCode.ldr 0 0,InvCode.ldr 1 32,InvCode.mul 0 0 10,InvCode.madd 1 1 11 0,
     InvCode.asr 0 1 63] ++ InvCode.signs true ++ terminalOps.flatMap encode

instance (ws : List Nat) : Decidable (columns ws) := by unfold columns; infer_instance

theorem columns_text : columns text := InvColumns.sites

/-- G1146 jumps over the matrix update. After each batch G2022
decrements X21. Exactly X21−1 taken branches precede fallthrough.
The decoded setup fixes X21 to ten. -/
def run (ws : List Nat) (base : Nat) (m : Process) : Option Process := do
  let a ← setup ws base m
  guard (InvCode.check ws)
  guard (columns ws)
  guard (control ws)
  let (t,result) ← rounds base a.mem a.x22 (a.x21-1)
  storeResult ws a.x20 t (GroupRecode.limbs result.toNat)

theorem exit_store (base : Nat) (m : Process) (v : Field) :
    storeResult text (base+288) m v = putField m (base+288) v :=
  storeResult_eq (ws:=text) rfl rfl rfl _ _ _

theorem run_eq {base : Nat} {m : Process} {z : Field} (r : Rights base m)
    (read : getField m (base+224) = some z) (fit : GroupWords.Fits z) :
    ∃ t, Effect base m t ∧ run text base m =
      putField t (base+288) (GroupRecode.limbs (SignatureInput.invert (unpack z))) := by
  obtain ⟨u,init,e,h⟩ := setup_eq r read fit
  obtain ⟨t,go,f⟩ := rounds_eq (e.rights r) h 9
  have value : InvMachine.rounds zeroState zeroBank (initial z) 9 =
      (SignatureInput.invert (unpack z) : Int) :=
    (InvMachine.rounds_eq _ _ _ _).trans (InvLoop.reciprocal _)
  rw [value] at go
  change rounds base u 1 9 = _ at go
  refine ⟨t,e.trans f,?_⟩
  simp only [run,init,InvCode.checked,columns_text,control_text,guard,↓reduceIte,
    Option.pure_def,Option.bind_eq_bind,Option.bind_some,show 10-1 = 9 by decide,
    go,Int.toNat_natCast,exit_store]

#print axioms control_text
#print axioms columns_text
#print axioms exit_store
#print axioms run_eq
end Fastpq.Security.DeployGroup.Inversion
