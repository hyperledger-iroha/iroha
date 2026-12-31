import FastpqGroupRecode

/-! The two lower-window lookups in the linked double-scalar routine.
Offsets in GroupLookup.Stack are byte displacements from the group SP.
The counter is a bit index. Only LSRV reduces it modulo 64. -/
namespace Fastpq.Security.DeployGroup.Counter
open GroupLookup (Stack)
open GroupText (text)
set_option maxRecDepth 16384
set_option maxHeartbeats 1000000

/-- Exact 64-bit instruction forms at G617–621 and G823–826. The LDR
uses the scaled register offset, and AND has an unrotated low mask. -/
private inductive DigitOp where
  | lsr (d n amount : Nat)
  | add (d n imm : Nat)
  | ldr (d n m : Nat)
  | lsrv (d n m : Nat)
  | low (d n width : Nat)

private def encodeDigit : DigitOp → Nat
  | .lsr d n k => 0xd340fc00 + 65536*k + 32*n + d
  | .add d n k => 0x91000000 + 1024*k + 32*n + d
  | .ldr d n m => 0xf8607800 + 65536*m + 32*n + d
  | .lsrv d n m => 0x9ac02400 + 65536*m + 32*n + d
  | .low d n k => 0x92400000 + 1024*(k-1) + 32*n + d

private def digitOps (fixed : Bool) : List DigitOp :=
  if fixed then
    [.lsr 0 19 6,.add 1 31 32,.ldr 2 1 0,.lsrv 3 2 19,.low 0 3 4]
  else
    [.lsr 0 19 6,.ldr 1 31 0,.lsrv 2 1 19,.low 0 2 4]

def digitWords (fixed : Bool) := (digitOps fixed).map encodeDigit

def digitSlice (ws : List Nat) (fixed : Bool) :=
  if fixed then (ws.drop 617).take 5 else (ws.drop 823).take 4

theorem digit_sites {ws : List Nat} (code : GroupRecode.Code ws) (fixed : Bool) :
    digitSlice ws fixed = digitWords fixed := by
  obtain ⟨_,_,_,_,f,v,_⟩ := code
  cases fixed
  · have h := congrArg (List.take 4) v
    rw [List.take_take] at h
    exact h
  · exact f

theorem digit_pinned (fixed : Bool) : digitSlice text fixed = digitWords fixed :=
  digit_sites GroupRecode.sites fixed

private structure DigitState where
  reg : Nat → Nat
  address : Nat

private def putDigit (r : DigitState) (d v : Nat) : DigitState :=
  {r with reg := fun j => if d = j then v else r.reg j}

/-- Only ADD and LDR use register 31. In both cases it denotes SP,
represented here by displacement zero. -/
private def stepDigit (s : Stack) (r : DigitState) : DigitOp → DigitState
  | .lsr d n k => putDigit r d (r.reg n / 2^k)
  | .add d n k => putDigit r d ((r.reg n + k) % 2^64)
  | .ldr d n m =>
    let p := (r.reg n + 8 * r.reg m) % 2^64
    putDigit {r with address := p} d (s p % 2^64)
  | .lsrv d n m => putDigit r d (r.reg n / 2^(r.reg m % 64))
  | .low d n k => putDigit r d (r.reg n % 2^k)

structure DigitRead where
  address : Nat
  x0 : Nat
  x1 : Nat
  x2 : Nat
  x3 : Nat
  x19 : Nat
  deriving DecidableEq, Repr

/-- Check the selected instruction sequence against its encoding before
executing its register effects. The other lookup need not be present. -/
def digitRead (ws : List Nat) (s : Stack) (fixed : Bool) (x19 : Nat)
    (initial : Nat → Nat) : Option DigitRead := do
  guard (digitSlice ws fixed = digitWords fixed)
  let reg := fun i => if i = 31 then 0 else (if i = 19 then x19 else initial i) % 2^64
  let r := (digitOps fixed).foldl (stepDigit s) ⟨reg,0⟩
  return ⟨r.address,r.reg 0,r.reg 1,r.reg 2,r.reg 3,r.reg 19⟩

def digit (ws : List Nat) (s : Stack) (fixed : Bool) (x19 : Nat) : Option Nat :=
  (digitRead ws s fixed x19 (fun _ => 0)).map DigitRead.x0

private theorem lowFour (limb j : Nat) :
    limb % 2^64 / 2^(4*j%64) % 16 = limb / 2^(4*j%64) % 16 := by
  have splitPow : (2:Nat)^64 = 2^(4*j%64)*2^(64-4*j%64) := by
    rw [← Nat.pow_add,show 4*j%64+(64-4*j%64) = 64 by omega]
  have dvd : 16 ∣ 2^(64-4*j%64) := by
    refine ⟨2^(64-4*j%64-4),?_⟩
    change _ = 2^4*2^(64-4*j%64-4)
    rw [← Nat.pow_add,show 4+(64-4*j%64-4) = 64-4*j%64 by omega]
  rw [splitPow,Nat.mod_mul_right_div_self,Nat.mod_mod_of_dvd _ dvd]

/-- The fixed read fills X2 from SP+32 plus the scaled limb index.
The variable read fills X1 from SP plus the same index and preserves
X3. In both cases the masked result is in X0 and X19 is unchanged. -/
theorem digitRead_code {ws : List Nat} (code : GroupRecode.Code ws)
    (s : Stack) (fixed : Bool) {j : Nat} (small : j < 63) (initial : Nat → Nat) :
    let p := GroupRecode.offset fixed + 8*(4*j/64)
    let limb := s p % 2^64
    let shifted := limb / 2^(4*j%64)
    digitRead ws s fixed (4*j) initial = some
      ⟨p,GroupRecode.digit s fixed j,if fixed then 32 else limb,
        if fixed then limb else shifted,if fixed then shifted else initial 3 % 2^64,4*j⟩ := by
  have h := digit_sites code fixed
  have bound : 4*j < 2^64 := by omega
  have addr : GroupRecode.offset fixed + 8*(4*j/64) < 2^64 := by
    cases fixed <;> simp [GroupRecode.offset] <;> omega
  simp only [digitRead,guard,h,↓reduceIte,Option.bind_eq_bind,Option.pure_def,Option.bind_some,
    GroupRecode.digit,show j ≠ 63 by omega]
  cases fixed
  · change 0 + 8*(4*j/64) < 2^64 at addr
    let p := (0+8*((4*j%2^64)/64))%2^64
    let limb := s p % 2^64
    let y := limb / 2^(4*j%2^64%64)
    change some (DigitRead.mk p (y%16) limb y (initial 3%2^64) (4*j%2^64)) =
      some (DigitRead.mk (0+8*(4*j/64)) _ _ _ _ _)
    dsimp only [y,limb,p]
    rw [Nat.mod_eq_of_lt bound,Nat.mod_eq_of_lt addr,lowFour]
    rfl
  · change 32 + 8*(4*j/64) < 2^64 at addr
    let p := (32+8*((4*j%2^64)/64))%2^64
    let limb := s p % 2^64
    let y := limb / 2^(4*j%2^64%64)
    change some (DigitRead.mk p (y%16) 32 limb y (4*j%2^64)) =
      some (DigitRead.mk (32+8*(4*j/64)) _ _ _ _ _)
    dsimp only [y,limb,p]
    rw [Nat.mod_eq_of_lt bound,Nat.mod_eq_of_lt addr,lowFour]
    rfl

theorem digit_code {ws : List Nat} (code : GroupRecode.Code ws)
    (s : Stack) (fixed : Bool) {j : Nat} (small : j < 63) :
    digit ws s fixed (4*j) = some (GroupRecode.digit s fixed j) := by
  rw [digit,digitRead_code code s fixed small]
  rfl

theorem digit_eq (s : Stack) (fixed : Bool) {j : Nat} (small : j < 63) :
    digit text s fixed (4*j) = some (GroupRecode.digit s fixed j) :=
  digit_code GroupRecode.sites s fixed small

#print axioms digit_sites
#print axioms digit_pinned
#print axioms digitRead_code
#print axioms digit_code
#print axioms digit_eq
end Fastpq.Security.DeployGroup.Counter
