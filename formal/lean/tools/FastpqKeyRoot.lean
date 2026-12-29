import FastpqGroupDecoded

/-! Graviola checks the square root using a product instead of inverting
the denominator. Words 135–260 compute the two candidates and the test.
The encoded sign then determines the same root as the strict decoder. -/
namespace Fastpq.Security.KeyRoot
open NoritoProof (Bytes)
open SignatureInput (prime square mul sub d pow58 sqrtM1 neg root invert Point affine
  signBit yPart canonicalBytes member decodePoint)
set_option maxRecDepth 16384
set_option maxHeartbeats 180000

def raw (y : Nat) :=
  mul (sub (square y) 1) (pow58 (mul (sub (square y) 1) ((mul d (square y)+1)%prime)))

def test (y : Nat) :=
  let h := mul (sub (square y) 1) ((mul d (square y)+1)%prime)
  mul (square (pow58 h)) h

def select (x t : Nat) := if t = 0 ∨ t = 1 then x else mul x sqrtM1

def choose (x b : Nat) := if x%2 = b then x else neg x

private theorem small (x y : Nat) : mul x y < prime := Nat.mod_lt _ (by decide)

private theorem assoc (x y z : Nat) : mul (mul x y) z = mul x (mul y z) := by
  unfold mul
  rw [Nat.mod_mul_mod,Nat.mul_mod_mod,Nat.mul_assoc]

private theorem comm (x y : Nat) : mul x y = mul y x := by
  rw [mul,mul,Nat.mul_comm]

private theorem one (x : Nat) (hx : x < prime) : mul x 1 = x := by
  rw [mul,Nat.mul_one,Nat.mod_eq_of_lt hx]

private theorem equal_mod (a b x y : Nat) (h : a%prime = b%prime) (e : x = y) :
    (a+x)%prime = (b+y)%prime := by
  rw [Nat.add_mod,Nat.add_mod b,h,e]

/-- Cancel the sum of the two candidate roots unless it is zero. -/
theorem roots {a b : Nat} (ha : a < prime) (hb : b < prime) (h : square a = square b) :
    a = b ∨ a = neg b := by
  by_cases nz : (a+b)%prime ≠ 0
  · have prod : (a+b)*a%prime = (a+b)*b%prime := by
      rw [Nat.add_mul,Nat.add_mul,Nat.add_comm (a*b)]
      exact equal_mod _ _ _ _ h (Nat.mul_comm b a)
    have eq := GroupFermat.cancel (GroupFermat.coprime GroupCertificate.modulus nz) prod
    rw [Nat.mod_eq_of_lt ha,Nat.mod_eq_of_lt hb] at eq
    exact .inl eq
  · right
    unfold neg
    unfold prime at *
    omega

theorem same_sign {a b s : Nat} (ha : a < prime) (hb : b < prime) (hs : s < 2)
    (h : square a = square b) : choose a s = choose b s := by
  rcases roots ha hb h with rfl|rfl
  · rfl
  by_cases z : b = 0
  · rw [z,show neg 0 = 0 by decide]
  unfold choose
  rw [SignatureInput.neg_twice _ hb]
  have e : neg b = prime-b := Nat.mod_eq_of_lt (by omega)
  rw [e]
  unfold prime at *
  split <;> split <;> omega

private theorem nonzero (y : Nat) (mem : member y = true) : sub (square y) 1 ≠ 0 := by
  have sm : square y < prime := small y y
  have h : sub 1 (square y) ≠ 0 := by
    intro bad
    simp [member,bad] at mem
  unfold sub at *
  unfold prime at *
  omega

/-- The test is the quarter-power of a nonzero square. -/
theorem fourth (w : Nat) (nz : square w ≠ 0) :
    let h := square w
    square (mul (square (pow58 h)) h) = 1 := by
  have n : w%prime ≠ 0 := by
    intro eq
    apply nz
    rw [square,mul,Nat.mul_mod,eq,Nat.zero_mul,Nat.zero_mod]
  have z : square w = w^2%prime := by rw [square,mul,Nat.pow_two]
  dsimp only
  rw [SignatureInput.pow58_eq,z,← Nat.pow_mod,← Nat.pow_mul]
  simp only [square,SignatureInput.mul_power]
  exact GroupInverse.fermat w n

private theorem cleared (u v : Nat) (hu : u < prime) (hv : v%prime ≠ 0) :
    mul (mul u (invert v)) v = u := by
  rw [assoc,comm (invert v),GroupInverse.inverse _ hv,one _ hu]

private theorem product_ne (u v : Nat) (hu : u < prime) (nu : u ≠ 0) (nv : v%prime ≠ 0) :
    mul u v ≠ 0 := by
  intro e
  have bad := GroupInverse.unscale u v nv
  rw [e,mul,Nat.zero_mul,Nat.zero_mod,Nat.mod_eq_of_lt hu] at bad
  exact nu bad.symm

/-- With u/v = r², the base u·v is (r·v)². -/
theorem criterion (u v r : Nat) (hu : u < prime) (nu : u ≠ 0) (nv : v%prime ≠ 0)
    (eq : mul (square r) v = u) :
    let h := mul u v
    let t := mul (square (pow58 h)) h
    t = 1 ∨ t = prime-1 := by
  have e : square (mul r v) = mul u v := by
    rw [SignatureInput.square_mul,show square v = mul v v from rfl,← assoc,eq]
  have h := fourth (mul r v) (by rw [e]; exact product_ne u v hu nu nv)
  rw [e] at h
  exact roots (small _ _) (b := 1) (by decide) h

private theorem factored (u v z : Nat) (eq : mul z v = u) :
    square u = mul z (mul u v) := by
  rw [comm u v,← assoc,eq,square]

/-- The unadjusted candidate squares to (u/v)·t. Multiplication by
sqrt(−1) corrects the second case without another exponentiation. -/
theorem adjusted (u v z e : Nat) (hz : z < prime) (eq : mul z v = u)
    (good : let t := mul (square e) (mul u v); t = 1 ∨ t = prime-1) :
    let t := mul (square e) (mul u v)
    square (select (mul u e) t) = z := by
  have h : square (mul u e) = mul z (mul (square e) (mul u v)) := by
    rw [SignatureInput.square_mul,factored _ _ _ eq,assoc,comm (mul u v) (square e)]
  have s : square sqrtM1 = prime-1 := by decide
  dsimp only at good ⊢
  rcases good with pos|negative
  · rw [pos] at h ⊢
    simp only [select,or_true,↓reduceIte]
    exact h.trans (one _ hz)
  · rw [negative] at h ⊢
    have hne : ¬ (prime-1 = 0 ∨ prime-1 = 1) := by decide
    simp only [select,hne,↓reduceIte]
    rw [SignatureInput.square_mul,s,h,assoc,show mul (prime-1) (prime-1) = 1 by decide,one _ hz]

theorem selected (u v r : Nat) (hu : u < prime) (nu : u ≠ 0) (nv : v%prime ≠ 0)
    (result : root (mul u (invert v)) = some r) (b : Nat) (hb : b < 2) :
    let h := mul u v
    let t := mul (square (pow58 h)) h
    let x := select (mul u (pow58 h)) t
    (t = 1 ∨ t = prime-1) ∧ x ≠ 0 ∧ choose x b = choose r b := by
  have sq := SignatureInput.root_square (small _ _) result
  have eq := cleared u v hu nv
  have good := criterion u v r hu nu nv (by rw [sq]; exact eq)
  have adjustedSquare := adjusted u v (mul u (invert v)) (pow58 (mul u v)) (small _ _) eq good
  let t := mul (square (pow58 (mul u v))) (mul u v)
  let x := select (mul u (pow58 (mul u v))) t
  have hx : x < prime := by
    unfold x select
    split <;> exact small _ _
  have nz : x ≠ 0 := by
    intro e
    apply nu
    have bad : mul (square x) v = u := (congrArg (fun a => mul a v) adjustedSquare).trans eq
    rw [e,show square 0 = 0 by decide,mul,Nat.zero_mul,Nat.zero_mod] at bad
    exact bad.symm
  exact ⟨good,nz,same_sign hx (AffineArgs.bounded result) hb (adjustedSquare.trans sq.symm)⟩

private theorem affine_root (pass : Bool) (z y s : Nat) (p : Point)
    (ok : (do
      guard pass
      let r ← root z
      return affine (if r%2 = s then r else neg r) y) = some p) :
    ∃ r, root z = some r ∧ choose r s = p.x ∧ y = p.y := by
  cases pass with
  | false => contradiction
  | true =>
    change (root z).bind (fun r => some (affine (choose r s) y)) = some p at ok
    cases result : root z with
    | none => rw [result] at ok; contradiction
    | some r =>
      rw [result,Option.bind_some] at ok
      obtain rfl := Option.some.inj ok
      exact ⟨r,rfl,rfl,rfl⟩

theorem decoded {key : Bytes} {p : Point} (ok : decodePoint key = some p) :
    let y := yPart key
    let t := test y
    let x := select (raw y) t
    (t = 0 ∨ t = 1 ∨ t = prime-1) ∧ (x = 0 → signBit key = 0) ∧
      choose x (signBit key) = p.x ∧ y = p.y := by
  let y := yPart key
  let u := sub (square y) 1
  let v := (mul d (square y)+1)%prime
  obtain ⟨r,h,xr,yr⟩ := affine_root (canonicalBytes key && member y) (mul u (invert v))
    y (signBit key) p ok
  obtain ⟨_,_,hs,_,mem,_⟩ := SignatureInput.strict ok
  have nz : v%prime ≠ 0 := by rw [Nat.mod_mod]; exact GroupDecoded.denominator y
  obtain ⟨t,ne,eq⟩ := selected u v r (Nat.mod_lt _ (by decide)) (nonzero y mem) nz
    h (signBit key) hs
  exact ⟨.inr t,fun bad => False.elim (ne bad),eq.trans xr,yr⟩

end Fastpq.Security.KeyRoot
