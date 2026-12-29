import FastpqGroupWords

/-! Four-word register arithmetic in Graviola's AArch64 double-scalar product.
The table starts with coordinates below 2p. The addition and doubling macros
can produce a larger four-word representative. Only a carry triggers the
correction by 38. The subtraction macro corrects on a borrow instead. -/
namespace Fastpq.Security.GroupLinear
open GroupScan (Field unpack)
open GroupWords (Fits bound)
open WideLimbs (adcs sbcs adcs_eq sbcs_eq)
open SignatureInput (prime)
set_option maxRecDepth 8192
set_option maxHeartbeats 1000000

/-- ADDS and three ADCS, low word first. The caller ignores the final flag
when the last instruction is ADC. -/
def sum (a b : Field) : Field × Nat :=
  let x3 := adcs a.1.1 b.1.1 0
  let x4 := adcs a.1.2 b.1.2 x3.2
  let x5 := adcs a.2.1 b.2.1 x4.2
  let x6 := adcs a.2.2 b.2.2 x5.2
  (((x3.1,x4.1),(x5.1,x6.1)),x6.2)

/-- SUBS starts with carry set. Each SBCS consumes the previous no-borrow bit. -/
def diff (a b : Field) : Field × Nat :=
  let x5 := sbcs a.1.1 b.1.1 1
  let x6 := sbcs a.1.2 b.1.2 x5.2
  let x7 := sbcs a.2.1 b.2.1 x6.2
  let x8 := sbcs a.2.2 b.2.2 x7.2
  (((x5.1,x6.1),(x7.1,x8.1)),x8.2)

def low (x : Nat) : Field := ((x,0),(0,0))

def add (a b : Field) : Field :=
  let r := sum a b
  let x9 := if r.2 = 0 then 0 else 38
  (sum r.1 (low x9)).1

/-- The doubling macro uses the same register twice in each initial add. -/
def twice (a : Field) := add a a

def sub (a b : Field) : Field :=
  let r := diff a b
  let x3 := if r.2 = 0 then 38 else 0
  (diff r.1 (low x3)).1

/-- Both initial coordinate loads use the last ADCS flag for all four
CSELs. On carry the four registers X14 through X17 replace X10 through X13. -/
def normalize (a : Field) : Field :=
  let r := sum a (low 38)
  if r.2 = 0 then a else r.1

theorem sum_eq (a b : Field) (ha : Fits a) (hb : Fits b) :
    Fits (sum a b).1 ∧ (sum a b).2 ≤ 1 ∧
    unpack (sum a b).1 + 2^256 * (sum a b).2 = unpack a + unpack b := by
  obtain ⟨l,c0,e0⟩ := adcs_eq _ _ 0 ha.1 hb.1 (by decide)
  obtain ⟨m,c1,e1⟩ := adcs_eq _ _ _ ha.2.1 hb.2.1 c0
  obtain ⟨n,c2,e2⟩ := adcs_eq _ _ _ ha.2.2.1 hb.2.2.1 c1
  obtain ⟨t,c3,e3⟩ := adcs_eq _ _ _ ha.2.2.2 hb.2.2.2 c2
  simp only [sum,unpack,Fits]
  exact ⟨⟨l,m,n,t⟩,c3,by omega⟩

theorem diff_eq (a b : Field) (ha : Fits a) (hb : Fits b) :
    Fits (diff a b).1 ∧ (diff a b).2 ≤ 1 ∧
    unpack (diff a b).1 + unpack b + 2^256 * (diff a b).2 = unpack a + 2^256 := by
  obtain ⟨l,c0,e0⟩ := sbcs_eq _ _ 1 ha.1 hb.1 (by decide)
  obtain ⟨m,c1,e1⟩ := sbcs_eq _ _ _ ha.2.1 hb.2.1 c0
  obtain ⟨n,c2,e2⟩ := sbcs_eq _ _ _ ha.2.2.1 hb.2.2.1 c1
  obtain ⟨t,c3,e3⟩ := sbcs_eq _ _ _ ha.2.2.2 hb.2.2.2 c2
  simp only [diff,unpack,Fits]
  exact ⟨⟨l,m,n,t⟩,c3,by omega⟩

private theorem low_fits {x : Nat} (hx : x ≤ 38) : Fits (low x) := by
  simp only [Fits,low]
  omega

private theorem low_eq (x : Nat) : unpack (low x) = x := by
  simp [unpack,low]

/-- The upper bound rules out losing a second carry in the final ADC. -/
theorem add_eq (a b : Field) (ha : Fits a) (hb : Fits b)
    (h : unpack a + unpack b < 2^256 + 2*prime) :
    Fits (add a b) ∧ unpack (add a b) =
      if unpack a + unpack b < 2^256 then unpack a + unpack b
      else unpack a + unpack b - 2*prime := by
  obtain ⟨ok,c,e⟩ := sum_eq a b ha hb
  have lim := bound ok
  let x := if (sum a b).2 = 0 then 0 else 38
  obtain ⟨out,_,f⟩ := sum_eq _ (low x) ok (low_fits (by unfold x; split <;> decide))
  rw [low_eq] at f
  refine ⟨out,?_⟩
  change unpack (sum (sum a b).1 (low x)).1 = _
  unfold prime at h ⊢
  have sel : x = 38 * (sum a b).2 := by unfold x; split <;> omega
  split <;> omega

theorem twice_eq (a : Field) (ha : Fits a) (h : unpack a + unpack a < 2^256 + 2*prime) :
    Fits (twice a) ∧ unpack (twice a) =
      if unpack a + unpack a < 2^256 then unpack a + unpack a
      else unpack a + unpack a - 2*prime :=
  add_eq a a ha ha h

/-- Borrowing adds 2p to the mathematical difference. The correction by
38 cannot underflow when the right operand exceeds the left by at most 2p. -/
theorem sub_eq (a b : Field) (ha : Fits a) (hb : Fits b)
    (h : unpack b ≤ unpack a + 2*prime) :
    Fits (sub a b) ∧ unpack (sub a b) =
      if unpack b ≤ unpack a then unpack a - unpack b
      else unpack a + 2*prime - unpack b := by
  obtain ⟨ok,c,e⟩ := diff_eq a b ha hb
  have lim := bound ok
  let x := if (diff a b).2 = 0 then 38 else 0
  obtain ⟨out,d,f⟩ := diff_eq _ (low x) ok (low_fits (by unfold x; split <;> decide))
  have input := bound ha
  have finalLim := bound out
  rw [low_eq] at f
  refine ⟨out,?_⟩
  change unpack (diff (diff a b).1 (low x)).1 = _
  unfold prime at h ⊢
  have sel : x + 38 * (diff a b).2 = 38 := by unfold x; split <;> omega
  split <;> omega

theorem normalize_eq (a : Field) (ha : Fits a) :
    Fits (normalize a) ∧ unpack (normalize a) = unpack a % (2*prime) ∧
    unpack (normalize a) < 2*prime := by
  obtain ⟨ok,c,e⟩ := sum_eq a (low 38) ha (low_fits (by decide))
  have lim := bound ok
  have input := bound ha
  rw [low_eq] at e
  simp only [normalize,prime]
  split
  · exact ⟨ha,by omega,by omega⟩
  · exact ⟨ok,by omega,by omega⟩

/-- In the point routines one input may be the unreduced result of a
doubling, while its partner lies below the double modulus. -/
theorem add_mod (a b : Field) (ha : Fits a) (hb : Fits b)
    (h : unpack a < 2*prime ∨ unpack b < 2*prime) :
    Fits (add a b) ∧ unpack (add a b)%prime = (unpack a + unpack b)%prime := by
  have la := bound ha
  have lb := bound hb
  obtain ⟨ok,e⟩ := add_eq a b ha hb (by omega)
  refine ⟨ok,?_⟩
  rw [e]
  split
  · rfl
  · unfold prime
    omega

theorem twice_mod (a : Field) (ha : Fits a) (h : unpack a < 2*prime) :
    Fits (twice a) ∧ unpack (twice a)%prime = (2*unpack a)%prime := by
  rw [Nat.two_mul]
  exact add_mod a a ha ha (.inl h)

theorem sub_mod (a b : Field) (ha : Fits a) (hb : Fits b) (h : unpack b ≤ 2*prime) :
    Fits (sub a b) ∧
    unpack (sub a b)%prime = SignatureInput.sub (unpack a%prime) (unpack b%prime) := by
  obtain ⟨ok,e⟩ := sub_eq a b ha hb (by omega)
  refine ⟨ok,?_⟩
  rw [e]
  unfold SignatureInput.sub
  unfold prime at h ⊢
  split <;> omega

/-- A difference of two reduced inputs remains reduced. This is what allows
the point-doubling code to add it to the loose representative of 2Z². -/
theorem sub_lt (a b : Field) (ha : Fits a) (hb : Fits b)
    (la : unpack a < 2*prime) (lb : unpack b ≤ 2*prime) :
    unpack (sub a b) < 2*prime := by
  rw [(sub_eq a b ha hb (by omega)).2]
  split <;> omega

theorem normalize_mod (a : Field) (ha : Fits a) :
    Fits (normalize a) ∧ unpack (normalize a) < 2*prime ∧
    unpack (normalize a)%prime = unpack a%prime := by
  obtain ⟨ok,e,lt⟩ := normalize_eq a ha
  refine ⟨ok,lt,?_⟩
  rw [e,Nat.mod_mod_of_dvd _ (Nat.dvd_mul_left prime 2)]

def Checked : Prop :=
  (∀ a, Fits a →
    Fits (normalize a) ∧ unpack (normalize a) = unpack a % (2*prime) ∧
    unpack (normalize a) < 2*prime ∧ unpack (normalize a)%prime = unpack a%prime) ∧
  (∀ a, Fits a → unpack a + unpack a < 2^256 + 2*prime →
    Fits (twice a) ∧ unpack (twice a) =
      if unpack a + unpack a < 2^256 then unpack a + unpack a
      else unpack a + unpack a - 2*prime) ∧
  (∀ a, Fits a → unpack a < 2*prime →
    Fits (twice a) ∧ unpack (twice a)%prime = (2*unpack a)%prime) ∧
  (∀ a b, Fits a → Fits b → unpack a + unpack b < 2^256 + 2*prime →
    Fits (add a b) ∧ unpack (add a b) =
      if unpack a + unpack b < 2^256 then unpack a + unpack b
      else unpack a + unpack b - 2*prime) ∧
  (∀ a b, Fits a → Fits b → unpack a < 2*prime ∨ unpack b < 2*prime →
    Fits (add a b) ∧ unpack (add a b)%prime = (unpack a + unpack b)%prime) ∧
  (∀ a b, Fits a → Fits b → unpack b ≤ unpack a + 2*prime →
    Fits (sub a b) ∧ unpack (sub a b) =
      if unpack b ≤ unpack a then unpack a - unpack b
      else unpack a + 2*prime - unpack b) ∧
  (∀ a b, Fits a → Fits b → unpack b ≤ 2*prime →
    Fits (sub a b) ∧
    unpack (sub a b)%prime = SignatureInput.sub (unpack a%prime) (unpack b%prime)) ∧
  (∀ a b, Fits a → Fits b → unpack a < 2*prime → unpack b ≤ 2*prime →
    unpack (sub a b) < 2*prime)

theorem checked : Checked := by
  refine ⟨?_,twice_eq,twice_mod,add_eq,add_mod,sub_eq,sub_mod,sub_lt⟩
  intro a ha
  obtain ⟨ok,eq,lt⟩ := normalize_eq a ha
  exact ⟨ok,eq,lt,(normalize_mod a ha).2.2⟩

end Fastpq.Security.GroupLinear
