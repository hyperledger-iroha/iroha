import Std

/-!
Two rows per permutation. Each holds 230 core words, six terminal z
words, four raw positions and sixteen positions for the blinding block.
Here an unused raw position is still an allocated zero. The 68 private
extensions are kept in the exceptional columns of fourteen spare rows.
-/
namespace PageLayout
def start : Nat := 15*2^24
def height : Nat := 2^28
def width : Nat := 256

inductive Key where
  | power (box limb : Nat)
  | raw (i : Nat)
  deriving DecidableEq

def legal : Key → Prop
  | .power b c => b < 118 ∧ c < 4
  | .raw i => i < 8

def core (i : Nat) := (i/230,i%230)

def pack : Key → Nat × Nat
  | .power box limb =>
    if box < 106 then core (4*box+limb)
    else if limb < 3 then core (424+3*(box-106)+limb)
    else ((box-106)/6,230+(box-106)%6)
  | .raw i => (i/4,236+i%4)

def unpack (h j : Nat) : Key :=
  if j < 230 then
    let n := 230*h+j
    if n < 424 then .power (n/4) (n%4) else .power (106+(n-424)/3) ((n-424)%3)
  else if j < 236 then .power (106+6*h+(j-230)) 3
  else .raw (4*h+(j-236))

theorem recover (w : Key) (h : legal w) :
    (pack w).1 < 2 ∧ (pack w).2 < 240 ∧ unpack (pack w).1 (pack w).2 = w := by
  cases w <;> simp only [legal,pack,core,unpack] at *
  all_goals repeat' first | omega | split
  all_goals simp_all only [Key.power.injEq,Key.raw.injEq] <;> omega

theorem injective (v w : Key) (hv : legal v) (hw : legal w) (eq : pack v = pack w) :
    v=w := by
  have val := (recover v hv).2.2
  rw [eq, (recover w hw).2.2] at val
  exact val.symm

theorem cover (h j : Nat) (hh : h < 2) (hj : j < 240) :
    legal (unpack h j) ∧ pack (unpack h j) = (h,j) := by
  unfold unpack
  split
  · dsimp only
    split <;> simp only [legal,pack,core]
    all_goals repeat' first | omega | split
    all_goals simp_all only [Prod.mk.injEq] <;> omega
  · split <;> simp only [legal,pack,core]
    all_goals repeat' first | omega | split
    all_goals simp_all only [Prod.mk.injEq] <;> omega

def blind (i : Nat) := (start+i/10,230+i%10)

theorem masks (i : Nat) (hi : i < 136) :
    start ≤ (blind i).1 ∧ (blind i).1 < start+14 ∧
    230 ≤ (blind i).2 ∧ (blind i).2 < 240 ∧
    10*((blind i).1 - start) + ((blind i).2 - 230) = i := by
  simp only [blind]
  omega

def pad (a b limb : Nat) := (start+16+2*a+limb,240+b)

theorem coordinates (a b limb : Nat) (ha : a < 16) (hb : b < 16) (hc : limb < 2) :
    start+16 ≤ (pad a b limb).1 ∧ (pad a b limb).1 < start+48 ∧
    240 ≤ (pad a b limb).2 ∧ (pad a b limb).2 < width ∧
    ((pad a b limb).1 - (start+16))/2 = a ∧
    ((pad a b limb).1 - (start+16))%2 = limb ∧
    (pad a b limb).2-240 = b := by
  simp only [pad,width]
  omega

theorem size :
    start + 48 ≤ height ∧ 15*2^23*2 = start ∧ height * width = 2^36 ∧
    height * width * 8 = 549755813888 ∧ 106*4+12*3 = 2*230 ∧
    6*2+4*2 = 20 ∧ 2*33*2+2*2 = 136 := by decide

#print axioms recover
#print axioms injective
#print axioms cover
#print axioms masks
#print axioms coordinates
#print axioms size
end PageLayout
