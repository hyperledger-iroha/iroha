import FastpqScalarWords

/-! The two multiply, subtract and conditional correction sequences in
Graviola 0.4.5, low/aarch64/bignum_mod_n25519.rs. Inputs a through d are
ordered by significance after removal of the high quotient bits. In the
loop, a is the next word loaded after the final read of the quotient.
Only the carry flag is live across instructions that write NZCV. -/
namespace Fastpq.Security.WideLimbs
set_option maxRecDepth 8192
set_option maxHeartbeats 1600000

def n0 : Nat := 0x5812631a5cf5d3ed
def n1 : Nat := 0x14def9dea2f79cd6

def mul (x y : Nat) := (x*y) % 2^64
def umulh (x y : Nat) := (x*y) / 2^64

/-- Result word and carry from AddWithCarry. ADDS uses a zero input
carry. ADC discards the second component. -/
def adcs (x y carry : Nat) : Nat × Nat :=
  let z := x+y+carry
  (z % 2^64, z / 2^64)

def sbcs (x y carry : Nat) := adcs x (2^64-1-y) carry

def csel (x carry : Nat) := if carry = 0 then x else 0

def product (q : Nat) : Nat × Nat × Nat :=
  let t0 := mul n0 q
  let t1 := mul n1 q
  let t2 := umulh n0 q
  let h := adcs t1 t2 0
  let t2 := umulh n1 q
  (t0,h.1,(adcs t2 0 h.2).1)

def subtract (a b c d : Nat) (p : Nat × Nat × Nat) : Nat × Nat × Nat × Nat × Nat :=
  let l := sbcs a p.1 1
  let m := sbcs b p.2.1 l.2
  let n := sbcs c p.2.2 m.2
  let t := sbcs d 0 n.2
  (l.1,m.1,n.1,t.1,t.2)

/-- Both selects consume C from the last SBCS. The non-flag-setting AND
reads the selected low limb in the first block and the selected second
limb in the loop before its register is reused. -/
def addback (loop : Bool) (r : Nat × Nat × Nat × Nat × Nat) : Nat × Nat × Nat × Nat :=
  let x := csel n0 r.2.2.2.2
  let y := csel n1 r.2.2.2.2
  let l := adcs r.1 x 0
  let z := (if loop then y else x) &&& 0x1000000000000000
  let m := adcs r.2.1 y l.2
  let n := adcs r.2.2.1 0 m.2
  let t := adcs r.2.2.2.1 z n.2
  (l.1,m.1,n.1,t.1)

def finish (loop : Bool) (a b c d q : Nat) : Nat × Nat × Nat × Nat :=
  addback loop (subtract a b c d (product q))

theorem adcs_eq (x y carry : Nat) (hx : x < 2^64) (hy : y < 2^64) (hc : carry ≤ 1) :
    (adcs x y carry).1 < 2^64 ∧ (adcs x y carry).2 ≤ 1 ∧
    (adcs x y carry).1 + 2^64 * (adcs x y carry).2 = x + y + carry := by
  simp only [adcs]
  omega

theorem sbcs_eq (x y carry : Nat) (hx : x < 2^64) (hy : y < 2^64) (hc : carry ≤ 1) :
    (sbcs x y carry).1 < 2^64 ∧ (sbcs x y carry).2 ≤ 1 ∧
    (sbcs x y carry).1 + y + 2^64 * (sbcs x y carry).2 + 1 = x + 2^64 + carry := by
  unfold sbcs
  obtain ⟨word,flag,eq⟩ := adcs_eq x (2^64-1-y) carry hx (by omega) hc
  exact ⟨word,flag,by omega⟩

theorem product_eq (q : Nat) (hq : q < 2^64) :
    let p := product q
    p.1 < 2^64 ∧ p.2.1 < 2^64 ∧ p.2.2 < 2^64 ∧
    p.1 + 2^64*(p.2.1 + 2^64*p.2.2) = q*27742317777372353535851937790883648493 := by
  have l : mul n0 q < 2^64 := by unfold mul; omega
  have m : mul n1 q < 2^64 := by unfold mul; omega
  have u : umulh n0 q < 2^64 := by unfold umulh n0; omega
  have v : umulh n1 q < 2^64-1 := by unfold umulh n1; omega
  obtain ⟨mid,flag,eq⟩ := adcs_eq (mul n1 q) (umulh n0 q) 0 m u (by decide)
  have high : (adcs (umulh n1 q) 0 (adcs (mul n1 q) (umulh n0 q) 0).2).1 =
      umulh n1 q + (adcs (mul n1 q) (umulh n0 q) 0).2 := by
    rw [adcs,Nat.add_zero,Nat.mod_eq_of_lt (by omega)]
  simp only [product]
  rw [high]
  refine ⟨l,mid,by omega,?_⟩
  simp only [mul,umulh,n0,n1] at eq ⊢
  omega

theorem subtract_eq (a b c d x y z : Nat)
    (ha : a < 2^64) (hb : b < 2^64) (hc : c < 2^64) (hd : d < 2^64)
    (hx : x < 2^64) (hy : y < 2^64) (hz : z < 2^64) :
    let r := subtract a b c d (x,y,z)
    r.1 < 2^64 ∧ r.2.1 < 2^64 ∧ r.2.2.1 < 2^64 ∧ r.2.2.2.1 < 2^64 ∧
    r.2.2.2.2 ≤ 1 ∧
    r.1 + 2^64*(r.2.1 + 2^64*(r.2.2.1 + 2^64*r.2.2.2.1)) +
      (x + 2^64*(y + 2^64*z)) + 2^256*r.2.2.2.2 =
      a + 2^64*(b + 2^64*(c + 2^64*d)) + 2^256 := by
  obtain ⟨l,c0,e0⟩ := sbcs_eq a x 1 ha hx (by decide)
  obtain ⟨m,c1,e1⟩ := sbcs_eq b y _ hb hy c0
  obtain ⟨n,c2,e2⟩ := sbcs_eq c z _ hc hz c1
  obtain ⟨t,c3,e3⟩ := sbcs_eq d 0 _ hd (by decide) c2
  simp only [subtract]
  exact ⟨l,m,n,t,c3,by omega⟩

theorem mask (loop : Bool) (carry : Nat) :
    let x := csel n0 carry
    let y := csel n1 carry
    let z := (if loop then y else x) &&& 0x1000000000000000
    x < 2^64 ∧ y < 2^64 ∧ z < 2^64 ∧
      x + 2^64*(y + 2^64*(2^64*z)) = if carry = 0 then SignatureInput.order else 0 := by
  by_cases h : carry = 0 <;> cases loop <;> simp only [csel,h,↓reduceIte] <;> decide

theorem addback_eq (loop : Bool) (a b c d carry : Nat)
    (ha : a < 2^64) (hb : b < 2^64) (hc : c < 2^64) (hd : d < 2^64) :
    let r := addback loop (a,b,c,d,carry)
    r.1 < 2^64 ∧ r.2.1 < 2^64 ∧ r.2.2.1 < 2^64 ∧ r.2.2.2 < 2^64 ∧
    r.1 + 2^64*(r.2.1 + 2^64*(r.2.2.1 + 2^64*r.2.2.2)) =
      (a + 2^64*(b + 2^64*(c + 2^64*d)) +
        (if carry = 0 then SignatureInput.order else 0)) % 2^256 := by
  obtain ⟨x,y,z,adjust⟩ := mask loop carry
  obtain ⟨l,c0,e0⟩ := adcs_eq a _ 0 ha x (by decide)
  obtain ⟨m,c1,e1⟩ := adcs_eq b _ _ hb y c0
  obtain ⟨n,c2,e2⟩ := adcs_eq c 0 _ hc (by decide) c1
  obtain ⟨t,c3,e3⟩ := adcs_eq d _ _ hd z c2
  simp only [addback]
  refine ⟨l,m,n,t,?_⟩
  rw [← adjust]
  omega

/-- Both physical register assignments implement the same four-word
correction for every input and quotient word. No bound on the quotient
estimate beyond its representation is needed here. -/
theorem finish_eq (loop : Bool) (a b c d q : Nat)
    (ha : a < 2^64) (hb : b < 2^64) (hc : c < 2^64) (hd : d < 2^64) (hq : q < 2^64) :
    let (l,m,n,t) := finish loop a b c d q
    let y := a + 2^64*(b + 2^64*(c + 2^64*d))
    l < 2^64 ∧ m < 2^64 ∧ n < 2^64 ∧ t < 2^64 ∧
    l + 2^64*(m + 2^64*(n + 2^64*t)) =
      (y + 2^256 - q*27742317777372353535851937790883648493 +
        (if y < q*27742317777372353535851937790883648493 then SignatureInput.order else 0))
        % 2^256 := by
  obtain ⟨hx,hy,hz,prod⟩ := product_eq q hq
  obtain ⟨e,f,g,h,flag,diff⟩ := subtract_eq a b c d _ _ _ ha hb hc hd hx hy hz
  rw [prod] at diff
  let r := subtract a b c d (product q)
  change r.1 < 2^64 at e
  change r.2.1 < 2^64 at f
  change r.2.2.1 < 2^64 at g
  change r.2.2.2.1 < 2^64 at h
  change r.2.2.2.2 ≤ 1 at flag
  obtain ⟨l,m,n,t,sum⟩ := addback_eq loop _ _ _ _ r.2.2.2.2 e f g h
  let y := a + 2^64*(b + 2^64*(c + 2^64*d))
  let u := r.1 + 2^64*(r.2.1 + 2^64*(r.2.2.1 + 2^64*r.2.2.2.1))
  let k := q*27742317777372353535851937790883648493
  change u + k + 2^256*r.2.2.2.2 = y + 2^256 at diff
  have low : u < 2^256 := by
    unfold u
    omega
  have borrow : r.2.2.2.2 = 0 ↔ y < k := by omega
  have value : y + 2^256 - k = u + 2^256*r.2.2.2.2 := by omega
  refine ⟨l,m,n,t,sum.trans ?_⟩
  change (u + (if r.2.2.2.2 = 0 then SignatureInput.order else 0)) % 2^256 =
    (y + 2^256 - k + (if y < k then SignatureInput.order else 0)) % 2^256
  simp only [borrow,value]
  rw [Nat.add_right_comm u (2^256*r.2.2.2.2), Nat.add_mul_mod_self_left]

end Fastpq.Security.WideLimbs
