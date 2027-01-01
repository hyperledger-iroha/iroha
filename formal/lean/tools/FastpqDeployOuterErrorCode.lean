import FastpqDeployFlowCaller

/-! The caller and reachable conversion blocks. Check each group of
instructions against the disk and fetch from current memory at its PC. -/
namespace Fastpq.Security.DeployFlow.OuterError
open WideStack (Stack)
open DeployConsumer (Image)
open DeployFile (instructions)
set_option maxRecDepth 32000
set_option maxHeartbeats 1600000

inductive Block where
  | caller | save | inspect | below | above | six | store | restore | checkByte | pass | other | low | high | choose | zero
  deriving DecidableEq

def blocks : List Block :=
  [ .caller, .save, .inspect, .below, .above, .six, .store, .restore, .checkByte, .pass, .other, .low, .high, .choose, .zero ]

def addr : Block → Nat
  | .caller => 0x1019963e8
  | .save => 0x107e01104
  | .inspect => 0x107e01114
  | .below => 0x107e01134
  | .above => 0x107e01160
  | .six => 0x107e011ac
  | .store => 0x107e0125c
  | .restore => 0x107e01328
  | .checkByte => 0x1019963f4
  | .pass => 0x101996400
  | .other => 0x107e011bc
  | .low => 0x107e011cc
  | .high => 0x107e01268
  | .choose => 0x107e0129c
  | .zero => 0x107e012e4

def words : Block → List Nat
  | .caller => [0xd10203a8,0x910283e0,0x9591ab45]
  | .save => [0xd10183ff,0xa90357f6,0xa9044ff4,0xa9057bfd]
  | .inspect => [0x910143fd,0xaa0803f3,0xf9400008,0xf1001108,0x52800089,
      0x9a883128,0xf1000d1f,0x5400018c]
  | .below => [0xf100051f,0x5400028c,0xb5000408]
  | .above => [0xf100151f,0x5400024c]
  | .six => [0xf100191f,0x54000560]
  | .store => [0x528000a8,0x39000268,0x14000031]
  | .restore => [0xa9457bfd,0xa9444ff4,0xa94357f6,0x910183ff,0xd65f03c0]
  | .checkByte => [0x385803a8,0x7103fd1f,0x54000260]
  | .pass => [0xad7c07a0,0xad0507e0,0x910283e0,0xaa1303e8,0x9589de9e]
  | .other => [0xf9400408,0xf100091f,0x5400052c,0xb40008e8]
  | .low => [0x90062529,0x91190129,0x5280060a,0x9006252b,0x9119c16b,
      0x5280046c,0xf100051f,0x1400002d]
  | .high => [0x90062529,0x911a4d29,0x5280052a,0x9006252b,0x911af16b,
      0x5280064c,0x9006252d,0x911bb9ad,0x5280080e,0xf100111f,
      0x9a8e018c,0x9a8d016b,0xf1000d1f]
  | .choose => [0x9a8c0154,0x9a8b0135,0xaa1403e0,0x95e87de7]
  | .zero => [0xf9400808,0xf90003e8,0x910003e8,0xf0fc1669,0x910f6129,
      0xa900a7e8,0x900518e0,0x91219000,0x910063e8,0x910023e1,
      0x96087500]

def check (disk : Stack) : Bool :=
  Caller.check disk && blocks.all fun b => DeployVerify.contents disk (addr b) (words b)

def Fetched (s : Nat) (m : Stack) (p : Nat) (b : Block) : Prop :=
  instructions m s p (words b).length = some (words b)

instance (s : Nat) (m : Stack) (p : Nat) (b : Block) : Decidable (Fetched s m p b) := by
  unfold Fetched
  infer_instance

theorem base {disk : Stack} (ok : check disk = true) : Caller.check disk = true :=
  (Bool.and_eq_true_iff.mp ok).1

theorem fetched {disk m : Stack} {s h : Nat} (img : Image disk m h s)
    (ok : check disk = true) (b : Block) : Fetched s m (s+addr b) b := by
  have eq : DeployVerify.contents disk (addr b) (words b) = true :=
    List.all_eq_true.mp (Bool.and_eq_true_iff.mp ok).2 b (by cases b <;> decide)
  exact DeployVerify.readCode img (by cases b <;> decide) (by cases b <;> decide)
    (by cases b <;> decide) eq

#print axioms base
#print axioms fetched
end Fastpq.Security.DeployFlow.OuterError
