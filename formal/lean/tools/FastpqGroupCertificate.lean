import FastpqGroupFermat

/-! Primality of the field modulus used by the signature verifier.
The certificate uses the prime factors from D. J. Bernstein's 25519
primality proof (https://cr.yp.to/proofs.html). Each witness is supplied
as a residue. Lean checks the modular powers, coprimality, divisor bounds
and small primes in the kernel. -/
namespace Fastpq.Security.GroupCertificate
open GroupPrime (Prime)
open SignatureInput (prime)
set_option maxHeartbeats 1600000
set_option maxRecDepth 8192

/-- The exponent needs at most the specified number of bits. -/
def power (m x : Nat) : Nat → Nat → Nat
  | 0,_ => 1
  | fuel+1,n =>
    let h := power m x fuel (n/2)
    let sq := h*h % m
    if n%2 = 1 then sq*x % m else sq

theorem power_eq {m : Nat} (hm : 1 < m) (x fuel n : Nat) (h : n < 2^fuel) :
    power m x fuel n = x^n % m := by
  induction fuel generalizing n with
  | zero =>
    rw [Nat.pow_zero] at h
    rw [power,show n = 0 by omega,Nat.pow_zero,Nat.mod_eq_of_lt hm]
  | succ fuel ih =>
    rw [Nat.pow_succ] at h
    have prev := ih (n/2) (by omega)
    simp only [power,prev,← Nat.mul_mod,← Nat.pow_add]
    split
    · rw [Nat.mod_mul_mod,← Nat.pow_succ,show (n/2+n/2).succ = n by omega]
    · rw [show n/2+n/2 = n by omega]

/-- Euclidean descent on two exponents giving residue one. -/
theorem common {m x : Nat} (hm : 1 < m) (u v : Nat)
    (hu : x^u%m = 1) (hv : x^v%m = 1) : x^(Nat.gcd u v)%m = 1 := by
  induction u,v using Nat.gcd.induction with
  | H0 v => rwa [Nat.gcd_zero_left]
  | H1 u v _ ih =>
    rw [Nat.gcd_rec]
    apply ih _ hu
    have r : x^(u*(v/u))%m = 1 := by
      rw [Nat.pow_mul,Nat.pow_mod,hu,Nat.one_pow,Nat.mod_eq_of_lt hm]
    rw [← Nat.div_add_mod v u,Nat.pow_add,Nat.mul_mod,r,Nat.one_mul,Nat.mod_mod] at hv
    exact hv

/-- Every prime divisor of n has a predecessor divisible by q.
The witness has q-th power one and stays distinct from one modulo
each divisor, so the two exponents cannot be relatively prime. -/
def Factor (n q : Nat) := ∀ d, Prime d → d ∣ n → q ∣ (d-1)

theorem factor {n q : Nat} (x fuel : Nat) (hn : 1 < n) (hq : Prime q)
    (bits : q < 2^fuel) (check : power n x fuel q = 1)
    (unit : Nat.gcd n (x-1) = 1) : Factor n q := by
  rw [power_eq hn _ _ _ bits] at check
  intro d hd dn
  have ret : x^q%d = 1 := by
    rw [← Nat.mod_mod_of_dvd _ dn,check,Nat.mod_eq_of_lt hd.1]
  have nz : x%d ≠ 0 := by
    intro zero
    have qpos := hq.1
    rw [Nat.pow_mod,zero,Nat.zero_pow (by omega),Nat.zero_mod] at ret
    contradiction
  have both := common hd.1 q (d-1) ret (GroupFermat.fermat d hd x nz)
  rcases hq.2 (Nat.gcd q (d-1)) (Nat.gcd_dvd_left _ _) with h|h
  · rw [h,Nat.pow_one] at both
    have div : d ∣ x-1 := by
      rw [← Nat.div_add_mod x d,both,Nat.add_sub_cancel]
      exact Nat.dvd_mul_right _ _
    exact False.elim (Nat.ne_of_gt hd.1 ((Nat.gcd_eq_one_iff.mp unit) d dn div))
  · exact (Nat.gcd_eq_left_iff_dvd.mp h)

theorem combine {n q r : Nat} (hq : Factor n q) (hr : Factor n r)
    (cop : Nat.gcd r q = 1) : Factor n (q*r) := by
  intro d hd dn
  have h := hr d hd dn
  obtain ⟨k,e⟩ := hq d hd dn
  rw [e] at h ⊢
  have h' := Nat.dvd_gcd_mul_iff_dvd_mul.mpr h
  rw [cop,Nat.one_mul] at h'
  exact Nat.mul_dvd_mul_left q h'

private theorem hasPrime (n : Nat) (hn : 1 < n) : ∃ d, Prime d ∧ d ∣ n := by
  induction n using Nat.strongRecOn with
  | ind n ih =>
    by_cases hp : Prime n
    · exact ⟨n,hp,Nat.dvd_refl _⟩
    have aux : ∃ d, d ∣ n ∧ d ≠ 1 ∧ d ≠ n := by
      apply Classical.byContradiction
      intro h
      apply hp
      refine ⟨hn,fun d hd => ?_⟩
      by_cases one : d = 1
      · exact .inl one
      · exact .inr (Classical.byContradiction fun ne => h ⟨d,hd,one,ne⟩)
    obtain ⟨d,dn,one,ne⟩ := aux
    have dp := Nat.pos_of_dvd_of_pos dn (by omega)
    have dl := Nat.le_of_dvd (by omega) dn
    obtain ⟨a,prime,div⟩ := ih d (by omega) (by omega)
    exact ⟨a,prime,Nat.dvd_trans div dn⟩

private theorem criterion {n q : Nat} (hn : 1 < n) (size : n < q*q)
    (bound : ∀ d, 1 < d → d ∣ n → q ≤ d) : Prime n := by
  refine ⟨hn,?_⟩
  intro d div
  have dp := Nat.pos_of_dvd_of_pos div (by omega)
  by_cases one : d = 1
  · exact .inl one
  have big := bound d (by omega) div
  obtain ⟨k,h⟩ := div
  have kd : k ∣ n := ⟨d,h.trans (Nat.mul_comm ..)⟩
  have kp := Nat.pos_of_dvd_of_pos kd (by omega)
  by_cases unit : k = 1
  · exact .inr (by rw [h,unit,Nat.mul_one])
  have limit := Nat.mul_le_mul big (bound k (by omega) kd)
  rw [← h] at limit
  omega

theorem certify {n q : Nat} (hn : 1 < n) (size : n < q*q) (hq : Factor n q) : Prime n := by
  apply criterion hn size
  intro d hd div
  obtain ⟨r,prime,rd⟩ := hasPrime d hd
  have rp := prime.1
  have lo := Nat.le_of_dvd (by omega : 0 < r-1) (hq r prime (Nat.dvd_trans rd div))
  have hi := Nat.le_of_dvd (by omega) rd
  omega

/-- Small leaves require trial division only through 194. -/
def trial (n : Nat) : Nat → Bool
  | 0 => true
  | k+1 => n%(k+2) != 0 && trial n k

private theorem trial_ok (n k : Nat) (checked : trial n k = true)
    (d : Nat) (hd : 1 < d) (div : d ∣ n) : k+2 ≤ d := by
  induction k with
  | zero => omega
  | succ k ih =>
    rw [trial,Bool.and_eq_true] at checked
    have lower := ih checked.2
    have ne : d ≠ k+2 := by
      intro eq
      rw [eq] at div
      have no := checked.1
      simp [Nat.mod_eq_zero_of_dvd div] at no
    omega

theorem small {n : Nat} (k : Nat) (hn : 1 < n) (size : n < (k+2)*(k+2))
    (test : trial n k = true) : Prime n :=
  criterion hn size (trial_ok n k test)

private theorem leaf : Prime 75707 := by
  have q : Prime 37853 := small 193 (by decide) (by decide) (by decide +kernel)
  exact certify (q := 37853) (by decide) (by decide)
    (factor 4 16 (by decide) q (by decide) (by decide +kernel) (by decide +kernel))

private theorem first : Prime 8574133 := by
  have q : Prime 991 := small 30 (by decide) (by decide) (by decide +kernel)
  have r : Prime 103 := small 9 (by decide) (by decide) (by decide +kernel)
  apply certify (q := 991*103) (by decide) (by decide)
  apply combine (q := 991) (r := 103) _ _ (by decide)
  · exact factor 3435729 10 (by decide) q (by decide) (by decide +kernel) (by decide +kernel)
  · exact factor 4321357 7 (by decide) r (by decide) (by decide +kernel) (by decide +kernel)

private theorem second : Prime 1919519569386763 := by
  have r : Prime 127 := small 10 (by decide) (by decide) (by decide +kernel)
  apply certify (q := 8574133*127) (by decide) (by decide)
  apply combine (q := 8574133) (r := 127) _ _ (by decide)
  · exact factor 1059928654987441 24 (by decide) first (by decide)
      (by decide +kernel) (by decide +kernel)
  · exact factor 576774792492622 7 (by decide) r (by decide)
      (by decide +kernel) (by decide +kernel)

private theorem third : Prime 75445702479781427272750846543864801 := by
  apply certify (q := 1919519569386763*75707) (by decide) (by decide)
  apply combine (q := 1919519569386763) (r := 75707) _ _ (by decide)
  · exact factor 56747016255153332959347766392083459 51 (by decide) second
      (by decide) (by decide +kernel) (by decide +kernel)
  · exact factor 58781699294900834553279248901967638 17 (by decide) leaf
      (by decide) (by decide +kernel) (by decide +kernel)

private theorem fourth :
    Prime 74058212732561358302231226437062788676166966415465897661863160754340907 := by
  have r : Prime 353 := small 17 (by decide) (by decide) (by decide +kernel)
  apply certify (q := 75445702479781427272750846543864801*353) (by decide) (by decide)
  apply combine (q := 75445702479781427272750846543864801) (r := 353) _ _ (by decide)
  · exact factor 69490809710348678725736597923071784769591275419387514694139338586948360 116
      (by decide) third (by decide) (by decide +kernel) (by decide +kernel)
  · exact factor 8562916886866218785688304546164188478888058893729309188831496247839076 9
      (by decide) r (by decide) (by decide +kernel) (by decide +kernel)

theorem modulus : Prime prime := by
  apply certify (q := 74058212732561358302231226437062788676166966415465897661863160754340907)
    (by decide) (by decide)
  exact factor 427094198651976259540344842774561673889945192655078505504941250475370961481 236
    (by decide) fourth (by decide) (by decide +kernel) (by decide +kernel)

end Fastpq.Security.GroupCertificate
