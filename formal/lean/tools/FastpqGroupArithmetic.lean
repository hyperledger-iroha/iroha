import FastpqGroupSchedule
import FastpqGroupBuild
import FastpqAffineArgs

/-! Entry and exit of the group calculation. The first two fields are the
coordinates delivered by the affine argument setup. The two final products
share a reciprocal. InvMachine proves that the two raw products with
the stored reciprocal give the reference result defined here. -/
namespace Fastpq.Security.GroupArithmetic
open GroupScan (Field unpack)
open GroupPointBase (Extended Bounded view val)
open GroupWords (Fits)
open GroupRecode (limbs)
open GroupOps (State run)
open SignatureInput (Point prime mul neg affine opposite invert compress decodePoint)
open NoritoProof (Bytes)
set_option maxRecDepth 16384
set_option maxHeartbeats 1600000

theorem packed (x : Nat) (h : x < prime) :
    Fits (limbs x) ∧ unpack (limbs x) = x ∧ val (limbs x) = x := by
  have exactValue : unpack (limbs x) = x := by
    simp only [unpack,limbs]
    unfold prime at h
    omega
  refine ⟨?_,exactValue,?_⟩
  · unfold Fits limbs
    exact ⟨Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide),
      Nat.mod_lt _ (by decide),Nat.mod_lt _ (by decide)⟩
  · rw [val,exactValue,Nat.mod_eq_of_lt h]

def prepare (sx sy sw : State) (x y : Field) : Extended :=
  let a := run GroupBlocks.normalize sx x x
  let b := run GroupBlocks.normalize sy y y
  ⟨a,b,GroupScan.one,run GroupBlocks.product sw a b⟩

theorem prepared (sx sy sw : State) (x y : Field) :
    prepare sx sy sw x y = GroupBuild.seed x y := by
  simp only [prepare,GroupBlocks.normalize_eq,GroupBlocks.product_eq,GroupBuild.seed,
    GroupPointBase.times]

def initial (s : State) (p : Point) := prepare s s s (limbs p.x) (limbs p.y)

theorem key {key : Bytes} {p : Point} (ok : decodePoint key = some p) (s : State) :
    Bounded (initial s (opposite p)) ∧ view (initial s (opposite p)) = opposite p := by
  obtain ⟨hx,_,ex⟩ := packed (neg p.x) (Nat.mod_lt _ (by decide))
  obtain ⟨hy,_,ey⟩ := packed p.y (AffineArgs.decoded ok).2.1
  unfold initial
  rw [prepared]
  obtain ⟨b,e⟩ := GroupBuild.seed_eq _ _ hx hy
  rw [ex,ey,AffineArgs.point ok] at e
  exact ⟨b,e⟩

def coordinate (s : State) (a b : Field) :=
  unpack (run GroupBlocks.canonical s a b)

theorem coordinate_eq (s : State) (a b : Field) (ha : Fits a) (hb : Fits b) :
    coordinate s a b = mul (unpack a) (unpack b) := by
  rw [coordinate,GroupBlocks.canonical_eq]
  exact (GroupReduce.canonical (GroupProduct.correct a b ha hb)).2

/-- Both multiplications at words 2129 and 2232 consume the reciprocal
stored at SP+288. The caller compares the resulting canonical coordinates. -/
def finish (sx sy : State) (x y recip : Field) : Point :=
  affine (coordinate sx x recip) (coordinate sy y recip)

theorem finish_eq (sx sy : State) (x y recip : Field) (hx : Fits x) (hy : Fits y)
    (hr : Fits recip) :
    finish sx sy x y recip =
    affine (mul (unpack x) (unpack recip)) (mul (unpack y) (unpack recip)) := by
  rw [finish,coordinate_eq _ _ _ hx hr,coordinate_eq _ _ _ hy hr]

def result (s : State) (p : Point) :=
  finish s s (limbs p.x) (limbs p.y) (limbs (invert p.z))

theorem result_eq (s : State) (p : Point) (hp : GroupCurve.Canonical p) :
    result s p = affine (mul p.x (invert p.z)) (mul p.y (invert p.z)) := by
  obtain ⟨hx,ex,_⟩ := packed p.x hp.1
  obtain ⟨hy,ey,_⟩ := packed p.y hp.2.1
  obtain ⟨hz,ez,_⟩ := packed (invert p.z) (Nat.mod_lt _ (by decide))
  rw [result,finish_eq _ _ _ _ _ hx hy hz,ex,ey,ez]

theorem encoded (s : State) (p : Point) (hp : GroupCurve.Canonical p) :
    compress (result s p) = compress p := by
  have one : invert 1 = 1 := by rw [SignatureInput.invert_eq,Nat.one_pow]; decide
  rw [result_eq s p hp]
  simp only [compress,affine,one,mul,Nat.mul_one,Nat.mod_mod]

end Fastpq.Security.GroupArithmetic
