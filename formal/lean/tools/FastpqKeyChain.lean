import FastpqKeySchedule
import FastpqKeySquare
import FastpqKeyRoot
import FastpqKeyInput
import FastpqKeySign

/-! The complete field-call sequence of edwards25519_decode, including
the tests on the recovered X coordinate. The numerator can occupy nearly
256 bits. Only the inputs to the squaring loop must be canonical. -/
namespace Fastpq.Security.KeyChain
open KeySchedule
open SignatureInput (prime square squares mul sub pow58 d sqrtM1 Point decodePoint signBit yPart)
open NoritoProof (Bytes)
set_option maxRecDepth 24576
set_option maxHeartbeats 2400000

def ops : Ops := ⟨KeyProduct.execute,KeySquare.execute⟩

theorem correct : Correct ops := ⟨KeyProduct.correct,KeySquare.correct⟩

section
variable (op : Ops)

def setup (m : Slots) (y : Nat) :=
  let a := (step op (set m 0 y) first).slots
  let b := set a 96 (KeyProduct.numerator (a 128))
  let c := (step op (set b 160 d) curve).slots
  step op (set c 128 (KeyProduct.denominator (c 128))) seed

def tail (m : Slots) :=
  let a := (run op m endCalls).slots
  step op (set a 64 sqrtM1) alternate

def chain (m : Slots) (y : Nat) := tail op (run op (setup op m y).slots power).slots

def decode (m : Slots) (key : Bytes) :=
  let a := KeyInput.load key
  let out := (chain op m a.1).slots
  KeySign.execute a.2.2 a.2.1 (out 128) (out 32) (out 64) (out 0)

def product (y : Nat) := mul (sub (square y) 1) ((mul d (square y)+1)%prime)

private theorem lt (x : Nat) : x%prime < prime := Nat.mod_lt _ (by decide)
private theorem small (x y : Nat) : mul x y < prime := lt _
private theorem wide {x : Nat} (b : x < prime) : x < 2^256 := Nat.lt_trans b (by decide)

variable (okp : Correct op)
include okp

theorem sq (x : Nat) (h : x < prime) : op.sq x 1 = square x := by
  rw [okp.2 x 1 h (by decide) (by decide),squares,squares,Nat.mod_eq_of_lt h]

theorem initial (m : Slots) (y : Nat) (hy : y < prime) :
    let a := (setup op m y).slots
    a 0 = y ∧ a 96 = KeyProduct.numerator (square y) ∧ a 160 = product y := by
  refine ⟨rfl,?_,?_⟩
  · exact congrArg KeyProduct.numerator (sq op okp y hy)
  · let yy := op.sq y 1
    change op.prod (KeyProduct.numerator yy)
      (KeyProduct.denominator (op.prod d yy)) = product y
    rw [show yy = square y from sq op okp y hy]
    have q := small d (square y)
    rw [okp.1 d (square y) (by decide) (wide (small y y)),
      okp.1 _ _ (KeyProduct.num (square y) (small y y)).2.1 (KeyProduct.den _ q).2,
      (KeyProduct.den _ q).1,product,← (KeyProduct.num (square y) (small y y)).2.2]
    exact Nat.mul_mod ..

theorem result (m : Slots) (y : Nat)
    (m0 : m 0 = y) (m32 : m 32 = pow58 (product y))
    (m96 : m 96 = KeyProduct.numerator (square y)) (m160 : m 160 = product y) :
    let a := (tail op m).slots
    a 0 = y ∧ a 32 = KeyRoot.raw y ∧ a 64 = mul (KeyRoot.raw y) sqrtM1 ∧
    a 128 = KeyRoot.test y := by
  have b : pow58 (product y) < prime := by rw [SignatureInput.pow58_eq];exact lt _
  have f : m 32 < prime := m32.symm ▸ b
  have e : m 160 < prime := by rw [m160];exact small _ _
  have num := KeyProduct.num (square y) (small y y)
  have a : op.prod (m 96) (m 32) = KeyRoot.raw y := by
    rw [m96,m32,okp.1 _ _ num.2.1 (wide b)]
    change mul _ _ = mul (sub (square y) 1) (pow58 (product y))
    rw [← num.2.2]
    unfold mul
    rw [Nat.mod_mul_mod]
  refine ⟨m0,a,?_,?_⟩
  · change op.prod (op.prod (m 96) (m 32)) sqrtM1 = _
    rw [a,okp.1 _ _ (wide (show KeyRoot.raw y < prime from small _ _)) (by decide)]
  · change op.prod (op.sq (m 32) 1) (m 160) = _
    rw [sq op okp _ f,okp.1 (square (m 32)) _ (wide (small (m 32) (m 32))) (wide e),m32,m160]
    rfl

theorem outputs (m : Slots) (y : Nat) (hy : y < prime) :
    let a := (chain op m y).slots
    a 0 = y ∧ a 32 = KeyRoot.raw y ∧ a 64 = mul (KeyRoot.raw y) sqrtM1 ∧
      a 128 = KeyRoot.test y := by
  obtain ⟨a,b,c⟩ := initial op okp m y hy
  obtain ⟨r,u,z,e⟩ := exponent op okp (setup op m y).slots (product y) c (small _ _)
  exact result op okp (run op (setup op m y).slots power).slots y (e.trans a) r (u.trans b) z

theorem decoded (m : Slots) {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    decode op m key = (0,p.x,p.y) := by
  obtain ⟨len,hy,hb,_⟩ := SignatureInput.strict ok
  obtain ⟨y,x,alt,t⟩ := outputs op okp m _ hy
  have same := (KeyInput.decoded _ len).1
  rw [decode,same]
  dsimp only
  rw [y,x,alt,t,KeySign.result _ _ (KeyRoot.test (yPart key))
    (KeyRoot.raw (yPart key)) (mul (KeyRoot.raw (yPart key)) sqrtM1) _ hb (small _ _) (small _ _) (small _ _) (wide hy)]
  obtain ⟨yes,zero,xp,yp⟩ := KeyRoot.decoded ok
  have sign : ¬ (KeyRoot.select (KeyRoot.raw (yPart key)) (KeyRoot.test (yPart key)) = 0 ∧
      signBit key ≠ 0) := fun h => h.2 (zero h.1)
  unfold KeyRoot.choose KeyRoot.select at xp
  unfold KeyRoot.select at sign
  simp only [Nat.not_le.mpr hy,decide_false,yes,not_true,sign,xp]
  exact congrArg (fun n => (0,p.x,n)) yp

end

structure Checked : Prop where
  input : (KeyText.text.drop 19).take 73 = KeyInput.code
  product : KeyProduct.Checked
  squares : KeySquare.Checked
  calls : (KeyText.text.drop 92).take 169 = KeySchedule.code
  finish : KeySign.Checked
  key : ∀ m key p, decodePoint key = some p → decode ops m key = (0,p.x,p.y)

theorem checked : Checked :=
  ⟨KeyInput.sites.1,KeyProduct.checked,KeySquare.checked,KeySchedule.sites.1,KeySign.checked,
    fun m _ _ => decoded ops correct m⟩

end Fastpq.Security.KeyChain
