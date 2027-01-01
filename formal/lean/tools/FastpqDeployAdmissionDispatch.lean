import FastpqDeployAdmissionCode

/-! The table dispatch in the deployed borrowed-signature caller. The
in-range path copies W21 to W10, computes the table address in X11,
loads a signed 32-bit relative offset into X13 and branches via X12. -/
namespace Fastpq.Security.DeployAdmission
open WideStack (Stack get)
open DeployConsumer (Image)
open DeployMach (fileSize)
open DeployFile (instructions)
open DecoderRefinement (little)
set_option maxHeartbeats 1200000
set_option maxRecDepth 30000

def jumpCode : List Nat :=
  [0x2a1503ea,0x9006258b,0x9117c16b,0x1000000c,0xb8aa796d,0x8b0d018c,0xd61f0180]

theorem jump_words : (words.drop 22).take 7 = jumpCode := by rfl

/-- Require MOV, ADR with offset zero, LDRSW with scaled X10, ADD and BR.
The ADRP and ADD immediates for X11 are decoded from the two fetched
words. This model covers the forward-page and unshifted ADD forms. -/
def jumpTable (s : Nat) (ws : List Nat) : Option Nat :=
  match ws with
  | [w,a,b,r,l,p,j] =>
    if w = 0x2a1503ea ∧ a/2^31 = 1 ∧ a/2^24%32 = 16 ∧ a/2^23%2 = 0 ∧
       a%32 = 11 ∧ b/2^22 = 0x244 ∧ b%1024 = 0x16b ∧ r = 0x1000000c ∧
       l = 0xb8aa796d ∧ p = 0x8b0d018c ∧ j = 0xd61f0180 then
      some (GuardControl.address s (entry+4*22) ws 1 1)
    else none
  | _ => none

theorem jump_address {s : Nat} (page : s%16384 = 0) :
    jumpTable s jumpCode = some (s+table) := by
  change some (((s+(entry+4*22)+4*1)/4096 + 50352)*4096 + 0x5f0) = _
  rw [Option.some.injEq]
  unfold table entry
  omega

/-- Sign extension of a loaded 32-bit offset, followed by a 64-bit ADD. -/
def relativeTarget (anchor row : Nat) : Nat :=
  if row < 2^31 then (anchor+row)%2^64
  else (anchor+row+2^64-2^32)%2^64

/-- Project the indirect branch for an in-range tag. Word 25 is the
zero-displacement ADR. The loaded table row selects its signed addend. -/
def dispatch (s : Nat) (m : Stack) (tag : Nat) : Option Nat :=
  if tag ≤ 12 then
    (instructions m s (pc s 22) 7).bind fun ws =>
    (jumpTable s ws).bind fun base =>
    let row := base+4*tag
    if row+4 ≤ 2^64 then some (relativeTarget (pc s 25) (little (get m row 4)))
    else none
  else none

variable {disk m : Stack} {sp s : Nat}

theorem dispatched (h : Image disk m sp s) (ok : check fileSize disk = true) :
    dispatch s m 0 = some (pc s 155) := by
  have fit : s+0x118d08000 ≤ 2^64 := h.layout.fits
  have addr : s+table+4 ≤ 2^64 := by unfold table; omega
  have target : pc s 25 + 0x208 < 2^64 := by unfold pc entry; omega
  rw [dispatch,DeployStrictExit.selected (by decide),block h ok 22 7 (by decide),jump_words]
  rw [Option.bind_some,jump_address h.layout.page,Option.bind_some,Nat.mul_zero,Nat.add_zero,
    DeployStrictExit.selected addr, first h ok,relativeTarget]
  rw [DeployStrictExit.selected (by decide),Nat.mod_eq_of_lt target]
  rw [Option.some.injEq]
  unfold pc
  omega

#print axioms jump_words
#print axioms jump_address
#print axioms dispatched
end Fastpq.Security.DeployAdmission
