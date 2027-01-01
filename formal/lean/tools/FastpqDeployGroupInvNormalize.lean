import FastpqInvSetup
import FastpqGroupOps

/-! Register execution for the inversion setup. The initial pair loads
supply X2 through X5. The ORR between the two final ADCS instructions
preserves the carry from X4. CSEL consumes the last carry before the
four-word subtraction. MOVN, MOVZ and MOVK build the other store inputs. -/
namespace Fastpq.Security.DeployGroup.Inversion
open GroupScan (Field zero)
open GroupWords (Fits)
open GroupOps (State read put)
set_option maxRecDepth 18000
set_option maxHeartbeats 650000

/-- LSR by 63 and MOVN extend the existing register operations. -/
inductive Arithmetic where
  | reg (op : GroupOps.Op)
  | lsr63 (d n : Nat)
  | movn (d k shift : Nat)

/-- All uses of reg below are register-only. Their encodings ignore
the three addresses used by GroupOps for paired memory instructions. -/
def opcode : Arithmetic → Nat
  | .reg op => GroupOps.word ⟨⟨0,0⟩,⟨0,0⟩,⟨0,0⟩⟩ op
  | .lsr63 d n => 0xd3400000 + 63*65536 + 63*1024 + n*32 + d
  | .movn d k shift => 0x92800000 + shift/16*2^21 + k*32 + d

def arithStepWith (u : GroupOps.ALU) (s : State) : Arithmetic → State
  | .reg op => GroupOps.stepWith u zero zero s op
  | .lsr63 d n => put s d (read s n >>> 63)
  | .movn d k shift => put s d (2^64-1-k*2^shift)

def arithStep := arithStepWith GroupOps.arm

def modulusLoOps : List Arithmetic := [.movn 10 18 0,.movn 11 0 0]
def modulusHiOps : List Arithmetic := [.movn 12 0x8000 48]

def normalizeOps : List Arithmetic := [
  .reg (.mov 7 19),.lsr63 6 5,.reg (.madd 6 7 6 7),
  .reg (.adds 2 2 6),.reg (.adcs 3 3 31),.reg (.adcs 4 4 31),
  .reg (.top 5 5),.reg (.adcs 5 5 31),.reg (.lo 6 7 31),
  .reg (.subs 2 2 6),.reg (.sbcs 3 3 31),.reg (.sbcs 4 4 31),
  .reg (.sbc 5 5 31),.reg (.mask 5 5)]

def seedOps : List Arithmetic := [
  .reg (.mov 10 0x2099),.reg (.movk 10 0x7502 16),
  .reg (.movk 10 0x9e23 32),.reg (.movk 10 0xa0f9 48),
  .reg (.mov 11 0x2595),.reg (.movk 11 0x1d13 16),
  .reg (.movk 11 0x8f3f 32),.reg (.movk 11 0xa8c6 48),
  .reg (.mov 12 0x5242),.reg (.movk 12 0x05ac 16),
  .reg (.movk 12 0x8938 32),.reg (.movk 12 0x6c6c 48),
  .reg (.mov 13 0x0615),.reg (.movk 13 0x4177 16),
  .reg (.movk 13 0x08b2 32),.reg (.movk 13 0x2765 48)]

def counterOps : List Arithmetic := [.reg (.mov 21 10),.reg (.mov 22 1)]

theorem modulus_code :
    modulusLoOps.map opcode = (InvSetup.code.drop 3).take 2 ∧
    modulusHiOps.map opcode = (InvSetup.code.drop 6).take 1 := by decide +kernel

theorem normalize_code :
    normalizeOps.map opcode = (InvSetup.code.drop 10).take 14 := by decide +kernel

theorem seed_code :
    seedOps.map opcode = (InvSetup.code.drop 28).take 16 := by decide +kernel

theorem counters_code :
    counterOps.map opcode = (InvSetup.code.drop 46).take 2 := by decide +kernel

private def initial : State := ⟨fun _ => 0,0,zero⟩

/-- The first store takes X10,X11 before the MOVN to X12. The second
takes X11 again, then X12. -/
def modulusFrom (s : State) : Field :=
  let lo := modulusLoOps.foldl arithStep s
  let hi := modulusHiOps.foldl arithStep lo
  ((read lo 10,read lo 11),(read hi 11,read hi 12))

def seedFrom (s : State) : Field :=
  let t := seedOps.foldl arithStep s
  ((read t 10,read t 11),(read t 12,read t 13))

def countersFrom (s : State) : Nat × Nat :=
  let t := counterOps.foldl arithStep s
  (read t 21,read t 22)

def modulus := modulusFrom initial
def seedWords := seedFrom initial
def counters := countersFrom initial

theorem modulus_eq : modulus = InvSetup.modulus := by decide +kernel
theorem seedWords_eq : seedWords = InvSetup.seedWords := by decide +kernel
theorem counters_eq : counters = (10,1) := by decide +kernel

theorem modulusFrom_eq (s : State) : modulusFrom s = InvSetup.modulus := by
  exact (show modulusFrom s = modulus from rfl).trans modulus_eq

theorem seedFrom_eq (s : State) : seedFrom s = InvSetup.seedWords := by
  exact (show seedFrom s = seedWords from rfl).trans seedWords_eq

theorem countersFrom_eq (s : State) : countersFrom s = (10,1) := by
  exact (show countersFrom s = counters from rfl).trans counters_eq

/-- G1106 and G1107 provide the four words. All fourteen arithmetic
instructions G1108–1121 execute before the two output pairs are read. -/
def normalizeWith (u : GroupOps.ALU) (s : State) (z : Field) : Field :=
  let lo := GroupOps.step z z s (.load 2 3 false false)
  let hi := GroupOps.step z z lo (.load 4 5 false true)
  let t := normalizeOps.foldl (arithStepWith u) hi
  ((read t 2,read t 3),(read t 4,read t 5))

def normalizeFrom := normalizeWith GroupOps.arm

def normalize (z : Field) : Field := normalizeFrom initial z

/-- Keep the limb operations abstract while checking the register and
carry flow, then specialize them to the arm64 operations. -/
private def arithmeticResult (u : GroupOps.ALU) (z : Field) : Field :=
  let x6 := (19*(z.2.2 >>> 63)+19)%2^64
  let a := u.add z.1.1 x6 0
  let b := u.add z.1.2 0 a.2
  let c := u.add z.2.1 0 b.2
  let d := u.add (u.mask z.2.2 ||| 2^63) 0 c.2
  let fix := if d.2 = 0 then 19 else 0
  let w := u.sub a.1 fix 1
  let x := u.sub b.1 0 w.2
  let y := u.sub c.1 0 x.2
  let t := u.sub d.1 0 y.2
  ((w.1,x.1),(y.1,u.mask t.1))

private theorem register_flow (u : GroupOps.ALU) (s : State) (z : Field) :
    normalizeWith u s z = arithmeticResult u z := by rfl

theorem normalizeFrom_eq (s : State) {z : Field} (fit : Fits z) :
    normalizeFrom s z = InvSetup.normalize z := by
  rw [normalizeFrom,register_flow,InvSetup.normalize,InvSetup.chain z fit]
  rfl

theorem normalize_eq {z : Field} (fit : Fits z) : normalize z = InvSetup.normalize z :=
  normalizeFrom_eq initial fit

#print axioms modulus_code
#print axioms normalize_code
#print axioms seed_code
#print axioms counters_code
#print axioms modulus_eq
#print axioms seedWords_eq
#print axioms counters_eq
#print axioms modulusFrom_eq
#print axioms seedFrom_eq
#print axioms countersFrom_eq
#print axioms normalizeFrom_eq
#print axioms normalize_eq
end Fastpq.Security.DeployGroup.Inversion
