import FastpqDeployValidatorInputs
import FastpqGuardZero

/-! The first refusal branch of the deployed validator, words 9–26.
Q1:Q0 load the lower and upper sixteen bytes, respectively. X8 first
holds a page address and then the zero-extended OR of the halfword masks.
The scratch vector lanes and the Z flag die at the two continuations.
Addresses are natural numbers, as in WideStack. The separate bounds lemma
specializes the accesses to the 64-bit address space. -/
namespace Fastpq.Security.DeployDiagnosticZero
open GuardSave (CPU set)
open GuardZero (Lanes load cmeq bic addp umov)
open DeployWords (validate validateEntry weightsEntry)
open WideStack (get)
open NoritoProof (Bytes)
set_option maxRecDepth 18000
set_option maxHeartbeats 360000

inductive Op where
  | key | adrp (pages : Nat) | ldr (bytes : Nat)
  | eq0 | eq1 | clear | pair | w8 | w9 | combine | test
  | beq (words : Nat)
  deriving DecidableEq, Repr

/-- Fixed register forms used here, with forward ADRP and B.EQ only. -/
def decode (w : Nat) : Option Op :=
  if w = 0xad400261 then some .key
  else if w/2^31 = 1 ∧ w/2^23%64 = 0x20 ∧ w%32 = 8 then
    some (.adrp (w/2^29%4 + 4*(w/32%2^19)))
  else if w/2^22 = 0x3dc00000/2^22 ∧ w%1024 = 0x102 then
    some (.ldr (16*(w/1024%4096)))
  else if w = 0x4e209800 then some .eq0
  else if w = 0x4e209820 then some .eq1
  else if w = 0x4e601c40 then some .clear
  else if w = 0x4e20bc00 then some .pair
  else if w = 0x0e023c08 then some .w8
  else if w = 0x0e023c09 then some .w9
  else if w = 0x2a080128 then some .combine
  else if w = 0x72003d1f then some .test
  else if w/2^23 = 0x54000000/2^23 ∧ w%32 = 0 then some (.beq (w/32%2^18))
  else none

def code := ((validate.drop 9).take 18).mapM decode

def ops : List Op :=
  [.key,.adrp 47424,.ldr 3104,.eq0,.clear,.pair,.pair,.pair,.w8,
   .eq1,.clear,.pair,.pair,.pair,.w9,.combine,.test,.beq 33]

theorem decoded : code = some ops := rfl

/-- Reuse the two original lane programs, with the deployed literal site. -/
theorem linked :
    (validate.drop 9).take 18 =
      [InvCode.rn 0xad400000 1 19,0x90000008 + 32*(47424/4),
        InvCode.imm 0x3dc00000 2 8 (3104/16)] ++
      GuardZero.halfCode 0 8 ++ GuardZero.halfCode 1 9 ++
      [InvCode.reg 0x2a000000 8 9 8,InvCode.mask 0x72000000 31 8 0 16,
        0x54000000 + 32*(59-26)] ∧
    DeployWords.weights = GuardText.weights := ⟨rfl,rfl⟩

def literal (pc : Nat) := (pc+4)/4096*4096 + 47424*4096 + 3104

theorem address (slide : Nat) (pages : slide%4096 = 0) :
    literal (slide+validateEntry+4*9) = slide+weightsEntry := by
  unfold literal validateEntry weightsEntry
  omega

theorem bounds {slide sp : Nat} (l : DeployValidatorFrames.Layout sp slide)
    {p : Nat} (room : p+32 ≤ 2^64) :
    p+16+16 ≤ 2^64 ∧ literal (slide+validateEntry+4*9)+16 ≤ 2^64 ∧
      slide+validateEntry+4*59 < 2^64 := by
  rw [address slide l.pages]
  have h := l.valid
  unfold DeployWords.unitEntry at h
  unfold validateEntry weightsEntry
  omega

structure State where
  pc : Nat
  x8 : Nat
  x9 : Nat
  q0 : Lanes
  q1 : Lanes
  q2 : Lanes
  z : Bool

def step (t : CPU) (s : State) (op : Op) : State :=
  let u := {s with pc := s.pc+4}
  match op with
  | .key =>
    let k := get t.mem (t.reg 19).toNat 32
    {u with q1 := load k 0, q0 := load k 16}
  | .adrp n => {u with x8 := s.pc/4096*4096+n*4096}
  | .ldr n => {u with q2 := load (get t.mem (s.x8+n) 16) 0}
  | .eq0 => {u with q0 := cmeq s.q0}
  | .eq1 => {u with q0 := cmeq s.q1}
  | .clear => {u with q0 := bic s.q2 s.q0}
  | .pair => {u with q0 := addp s.q0}
  | .w8 => {u with x8 := umov s.q0}
  | .w9 => {u with x9 := umov s.q0}
  | .combine => {u with x8 := s.x9 ||| s.x8}
  | .test => {u with z := decide (s.x8 &&& (2^16-1) = 0)}
  | .beq n => if s.z then {s with pc := s.pc+4*n} else u

def initial (t : CPU) : State :=
  ⟨t.pc,(t.reg 8).toNat,(t.reg 9).toNat,fun _ => 0,fun _ => 0,fun _ => 0,false⟩

def output (t : CPU) (s : State) : CPU :=
  {t with pc := s.pc, reg := set (set t.reg 8 s.x8.toUInt64) 9 s.x9.toUInt64}

def run (slide : Nat) (t : CPU) : Option CPU :=
  if t.pc = slide+validateEntry+4*9 then
    code.map fun xs => output t (xs.foldl (step t) (initial t))
  else none

def mask (lit key : Bytes) (off : Nat) :=
  umov (addp (addp (addp (bic (load lit 0) (cmeq (load key off))))))

def test (lit key : Bytes) :=
  decide ((mask lit key 0 ||| mask lit key 16) &&& (2^16-1) = 0)

/-- All scratch lanes, both temporaries and the incoming flag are dead
before their first use. The initial lane values need no input premise. -/
theorem scratch (t : CPU) (x y : Nat) (a b c : Lanes) (z : Bool) :
    ops.foldl (step t) ⟨t.pc,x,y,a,b,c,z⟩ = ops.foldl (step t) (initial t) := by
  simp only [ops,List.foldl_cons,List.foldl_nil,step,initial]

/-- Both UMOV outputs and their OR fit into W-registers without truncation. -/
theorem fits (lit key : Bytes) :
    mask lit key 0 < 2^16 ∧ mask lit key 16 < 2^16 ∧
    (mask lit key 0 ||| mask lit key 16) < 2^16 := by
  have width (q : Lanes) : umov q < 2^16 := by
    unfold umov
    have a := UInt8.toNat_lt (q 0)
    have b := UInt8.toNat_lt (q 1)
    omega
  exact ⟨width _,width _,Nat.or_lt_two_pow (width _) (width _)⟩

theorem branch (t : CPU) :
    (ops.foldl (step t) (initial t)).pc =
      if test (get t.mem (literal t.pc) 16) (get t.mem (t.reg 19).toNat 32)
      then t.pc+4*(59-9) else t.pc+4*(27-9) := by
  let b := test (get t.mem (literal t.pc) 16) (get t.mem (t.reg 19).toNat 32)
  change (if b then _ else _ : State).pc = if b then _ else _
  split <;> rfl

theorem executed {slide : Nat} {t : CPU} {key : Bytes} (pages : slide % 4096 = 0)
    (pc : t.pc = slide+validateEntry+4*9) (w : key.length = 32)
    (got : get t.mem (t.reg 19).toNat 32 = key)
    (lit : get t.mem (slide+weightsEntry) 16 = DeployWords.weights) :
    ∃ u, run slide t = some u ∧
      u.pc = slide+validateEntry+4*(if key.all (· == 0) then 59 else 27) ∧
      u.sp = t.sp ∧ u.mem = t.mem ∧ (∀ i, 19 ≤ i → i ≤ 30 → u.reg i = t.reg i) := by
  refine ⟨output t (ops.foldl (step t) (initial t)),?_,?_,rfl,rfl,?_⟩
  · simp only [run,pc,↓reduceIte,decoded,Option.map_some]
  · change (ops.foldl (step t) (initial t)).pc = _
    rw [branch,pc,address slide pages,lit,got,linked.2]
    have correct : test GuardText.weights key = key.all (· == 0) := GuardZero.correct key w
    rw [correct]
    split <;> omega
  · intro i lo _
    simp only [output,GuardSave.set,show i ≠ 8 by omega,show i ≠ 9 by omega,↓reduceIte]

#print axioms decoded
#print axioms linked
#print axioms scratch
#print axioms fits
#print axioms bounds
#print axioms executed

end Fastpq.Security.DeployDiagnosticZero
