import FastpqKeyText
import FastpqGroupArithmetic

/-! The constructor shares the verifier's 100-instruction canonical
field multiply, with different pointers. Unlike the point coordinates,
its two inputs may include an unreduced numerator or denominator. -/
namespace Fastpq.Security.KeyProduct
open GroupOps (word)
open GroupRecode (limbs)
open GroupScan (unpack)
open SignatureInput (prime mul square)
set_option maxRecDepth 16384
set_option maxHeartbeats 1200000

def code := GroupBlocks.canonical.map (word ⟨⟨0,0⟩,⟨1,0⟩,⟨2,0⟩⟩)

theorem sites :
    (KeyText.text.drop 321).take 101 = code ++ [0xd65f03c0] ∧ code.length = 100 := by
  decide +kernel

theorem wide (x : Nat) (h : x < 2^256) :
    GroupWords.Fits (limbs x) ∧ unpack (limbs x) = x := by
  refine ⟨⟨Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide),
    Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide)⟩,?_⟩
  simp only [unpack,limbs]
  omega

def execute (x y : Nat) :=
  GroupArithmetic.coordinate ⟨fun _ => 0,0,GroupScan.one⟩ (limbs x) (limbs y)

theorem correct (x y : Nat) (hx : x < 2^256) (hy : y < 2^256) :
    execute x y = mul x y := by
  obtain ⟨fx,ex⟩ := wide x hx
  obtain ⟨fy,ey⟩ := wide y hy
  rw [execute,GroupArithmetic.coordinate_eq _ _ _ fx fy,ex,ey]

/-- SUBS 20, SBCS, SBCS, SBC 2^63 on Y², then ADDS 1, ADCS on dY².
X0..X3 hold canonical outputs from the two helper calls. -/
def numerator (z : Nat) := unpack (GroupLinear.diff (limbs z) ((20,0),(0,2^63))).1
def denominator (z : Nat) := unpack (GroupLinear.sum (limbs z) GroupScan.one).1

theorem num (z : Nat) (h : z < prime) :
    numerator z = z+prime-1 ∧ numerator z < 2^256 ∧
    numerator z % prime = SignatureInput.sub z 1 := by
  obtain ⟨hz,ez⟩ := wide z (Nat.lt_trans h (by decide))
  have e := (GroupLinear.diff_eq _ ((20,0),(0,2^63)) hz (by unfold GroupWords.Fits;decide)).2.2
  change numerator z + (2^255+20) + 2^256 * _ = _ at e
  rw [ez] at e
  have n : numerator z = z+prime-1 := by unfold prime at *; omega
  rw [n,SignatureInput.sub]
  unfold prime at *
  omega

theorem den (z : Nat) (h : z < prime) :
    denominator z = z+1 ∧ denominator z < 2^256 := by
  obtain ⟨hz,ez⟩ := wide z (Nat.lt_trans h (by decide))
  have e := (GroupLinear.sum_eq _ GroupScan.one hz (by unfold GroupWords.Fits;decide)).2.2
  change denominator z + 2^256 * _ = unpack (limbs z)+1 at e
  rw [ez] at e
  unfold prime at *
  omega

theorem first (zz : Nat) (h : zz < prime) :
    let u := numerator zz
    let v := denominator (execute SignatureInput.d zz)
    execute u v = mul (SignatureInput.sub zz 1) ((mul SignatureInput.d zz+1)%prime) := by
  have b : mul SignatureInput.d zz < prime := Nat.mod_lt _ (by decide)
  have h' := Nat.lt_trans h (show prime < 2^256 by decide)
  obtain ⟨_,hu,eu⟩ := num _ h
  obtain ⟨ev,hv⟩ := den _ b
  dsimp only
  rw [correct SignatureInput.d zz (by decide) h',correct _ _ hu hv,ev,← eu]
  exact Nat.mul_mod _ _ _

def Checked : Prop :=
  (KeyText.text.drop 321).take 101 = code ++ [0xd65f03c0] ∧ code.length = 100 ∧
  ∀ x y, x < 2^256 → y < 2^256 → execute x y = mul x y

theorem checked : Checked := ⟨sites.1,sites.2,correct⟩

end Fastpq.Security.KeyProduct
