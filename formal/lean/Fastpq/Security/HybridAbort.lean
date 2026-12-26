import Fastpq.QuerySampler

/-! Appendix C.6. Exact rational failure recurrences for independent ideal
words. The occupancy process is state dependent. Bounding it by the chance
of eleven marked draws needs the falling factorial, since replacing it by
a power loses too much at this profile. Resource and entropy-source faults
outside ideal sampling are excluded. -/

-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn decode(&self)
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::fn tape_bytes(
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_COUNT:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_CANDIDATES:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const QUERY_RAW_WORDS:
-- Rust: crates/fastpq_isi/src/compact_challenge.rs::const LDE_ROWS:
-- Rust: crates/fastpq_prover/src/backend/deep_masked_replay.rs::fn sample_base(

namespace Fastpq.Security.HybridAbort

def fac : Nat → Nat
  | 0 => 1
  | k+1 => (k+1)*fac k

def falling (n : Nat) : Nat → Nat
  | 0 => 1
  | k+1 => (n-k)*falling n k

theorem fac_pos (k : Nat) : 0 < fac k := by
  induction k with
  | zero => exact Nat.zero_lt_one
  | succ k ih => exact Nat.mul_pos (Nat.succ_pos _) ih

private theorem short {n k : Nat} (h : n < k) : falling n k = 0 := by
  cases k with
  | zero => omega
  | succ k => rw [falling,Nat.sub_eq_zero_of_le (by omega), Nat.zero_mul]

private theorem first (n k : Nat) : falling (n+1) (k+1) = (n+1)*falling n k := by
  induction k with
  | zero => simp [falling]
  | succ k ih =>
    rw [falling, ih, Nat.succ_sub_succ_eq_sub, falling]
    exact Nat.mul_left_comm _ _ _

theorem pascal (n k : Nat) :
    falling (n+1) (k+1) = (k+1)*falling n k + falling n (k+1) := by
  rw [first, show falling n (k+1) = (n-k)*falling n k from rfl, ← Nat.add_mul]
  by_cases h : n < k
  · rw [short h, Nat.mul_zero, Nat.mul_zero]
  · congr 1; omega

/-- n draws remaining, k additional failures needed. The current state
can be recovered from these counters. As soon as success is inevitable
(k > n) the recursion returns zero, regardless of the chosen rates. -/
def tail (bad : Nat → Nat → Rat) : Nat → Nat → Rat
  | _, 0 => 1
  | 0, _+1 => 0
  | n+1, k+1 => bad n k * tail bad n k + (1 - bad n k) * tail bad n (k+1)

theorem tail_short (bad : Nat → Nat → Rat) {n k : Nat} (h : n < k) :
    tail bad n k = 0 := by
  induction n generalizing k with
  | zero => cases k with
    | zero => omega
    | succ k => rfl
  | succ n ih =>
    cases k with
    | zero => omega
    | succ k => rw [tail, ih (k := k) (by omega), ih (k := k+1) (by omega)]; grind

theorem tail_nonneg {bad : Nat → Nat → Rat}
    (rate : ∀ n k, 0 ≤ bad n k ∧ bad n k ≤ 1) (n k : Nat) : 0 ≤ tail bad n k := by
  induction n generalizing k with
  | zero => cases k <;> simp [tail] <;> decide +kernel
  | succ n ih =>
    cases k with
    | zero => simp [tail]; decide +kernel
    | succ k =>
      rw [tail]
      have h := rate n k
      exact Rat.add_nonneg (Rat.mul_nonneg h.1 (ih k)) (Rat.mul_nonneg (by grind) (ih _))

/-- Factorial moment bound. Each bad outcome costs at most p even
conditionally on all previous discoveries. No IID collision assumption. -/
theorem tail_bound {bad : Nat → Nat → Rat} {p : Rat}
    (rate : ∀ n k, 0 ≤ bad n k ∧ bad n k ≤ 1)
    (upper : ∀ n k, bad n k ≤ p) (n k : Nat) :
    (fac k : Rat) * tail bad n k ≤ (falling n k : Rat) * p^k := by
  induction n generalizing k with
  | zero =>
    cases k with
    | zero => simp [fac,tail,falling]
    | succ k => simp [tail,short (Nat.succ_pos _)]
  | succ n ih =>
    cases k with
    | zero => simp [fac,tail,falling]
    | succ k =>
      have hp : 0 ≤ p := Rat.le_trans (rate n k).1 (upper n k)
      have nn := tail_nonneg rate n k
      have nn' := tail_nonneg rate n (k+1)
      have hn := Rat.mul_le_mul_of_nonneg_right (upper n k) nn
      have hn' := Rat.mul_nonneg (rate n k).1 nn'
      have step : tail bad (n+1) (k+1) ≤ p * tail bad n k + tail bad n (k+1) := by
        rw [tail]; grind
      have hf := Rat.natCast_nonneg (a := fac (k+1))
      have h := Rat.mul_le_mul_of_nonneg_left step hf
      have h₁ := Rat.mul_le_mul_of_nonneg_left (ih k)
        (Rat.mul_nonneg (Rat.natCast_nonneg (a := k+1)) hp)
      have h₂ := ih (k+1)
      rw [pascal, Rat.natCast_add, Rat.natCast_mul, Rat.pow_succ]
      rw [fac, Rat.natCast_mul] at h h₂ ⊢
      rw [Rat.pow_succ] at h₂
      grind

theorem estimate {bad : Nat → Nat → Rat} {p : Rat}
    (rate : ∀ n k, 0 ≤ bad n k ∧ bad n k ≤ 1)
    (upper : ∀ n k, bad n k ≤ p) (n k : Nat) :
    tail bad n k ≤ (falling n k : Rat) * p^k / (fac k : Rat) := by
  have positive := Rat.natCast_pos.mpr (fac_pos k)
  apply Rat.le_of_mul_le_mul_left _ positive
  rw [Rat.mul_comm _ (_ / _), Rat.div_mul_cancel (by grind)]
  exact tail_bound rate upper n k


/-- A rejected word is at least p. -/
def reject : Rat := ((2^64 - Fastpq.QuerySampler.modulus : Nat) : Rat) / 2^64
def raw (_ _ : Nat) : Rat := reject

/-- One of p possible canonical candidates is excluded. Every residue
has (p−1)/L representatives. At the recursion state (n+1,k+1) there
are 77+k−(n+1) previously discovered residues. The minimum with 76
only affects unreachable or already successful states. -/
def repeatRate (r : Nat) : Rat :=
  1 / (Fastpq.QuerySampler.modulus : Rat) +
    (r : Rat) * (2199023255040 / (Fastpq.QuerySampler.modulus : Rat))

def collision (n k : Nat) : Rat := repeatRate (min 76 (77+k-(n+1)))

theorem candidate_split :
    Fastpq.QuerySampler.modulus = 2199023255040 * Fastpq.QuerySampler.domain + 1 := by
  decide +kernel

theorem discovery (r : Nat) :
    1 - repeatRate r = (1 - 1 / (Fastpq.QuerySampler.modulus : Rat)) *
      (1 - (r : Rat) / (Fastpq.QuerySampler.domain : Rat)) := by
  have h : (2199023255040 : Rat) / Fastpq.QuerySampler.modulus =
      (1 - 1 / (Fastpq.QuerySampler.modulus : Rat)) *
      (Fastpq.QuerySampler.domain : Rat)⁻¹ := by decide +kernel
  unfold repeatRate
  rw [h, Rat.div_def (r : Rat)]
  grind

theorem collision_rate (n k : Nat) :
    0 ≤ collision n k ∧ collision n k ≤ repeatRate 76 := by
  have h := Rat.natCast_le_natCast.mpr (Nat.min_le_left 76 (77+k-(n+1)))
  have hp : 0 ≤ (2199023255040 : Rat) / Fastpq.QuerySampler.modulus := by decide +kernel
  have h₀ := Rat.mul_nonneg (Rat.natCast_nonneg (a := min 76 (77+k-(n+1)))) hp
  have h₁ := Rat.mul_le_mul_of_nonneg_right h hp
  have h₂ : 0 ≤ 1 / (Fastpq.QuerySampler.modulus : Rat) := by decide +kernel
  unfold collision repeatRate
  grind

theorem collision_valid (n k : Nat) : 0 ≤ collision n k ∧ collision n k ≤ 1 :=
  ⟨(collision_rate n k).1, Rat.le_trans (collision_rate n k).2 (by decide +kernel)⟩

theorem raw_valid (n k : Nat) : 0 ≤ raw n k ∧ raw n k ≤ 1 := by
  change 0 ≤ reject ∧ reject ≤ 1
  decide +kernel

def quota (n : Nat) : Rat := tail raw n 7
def occupancy : Rat := tail collision 87 11
def baseOOD : Rat := 1 / (Fastpq.QuerySampler.modulus : Rat)^3

theorem quota_bound (n : Nat) :
    quota n ≤ (falling n 7 : Rat)*reject^7 / (fac 7 : Rat) :=
  estimate raw_valid (fun _ _ => Rat.le_refl) n 7

theorem occupancy_bound :
    occupancy ≤ (falling 87 11 : Rat)*(repeatRate 76)^11 / (fac 11 : Rat) :=
  estimate collision_valid (fun n k => (collision_rate n k).2) 87 11


theorem tail_le_one {bad : Nat → Nat → Rat}
    (rate : ∀ n k, 0 ≤ bad n k ∧ bad n k ≤ 1) (n k : Nat) : tail bad n k ≤ 1 := by
  induction n generalizing k with
  | zero => cases k <;> simp [tail] <;> decide +kernel
  | succ n ih =>
    cases k with
    | zero => simp [tail]
    | succ k =>
      rw [tail]
      have h := rate n k
      have h₁ := Rat.mul_le_mul_of_nonneg_left (ih k) h.1
      have h₂ := Rat.mul_le_mul_of_nonneg_left (ih (k+1))
        (show 0 ≤ 1 - bad n k by grind)
      grind

def Block (a b : Rat) : Prop := 0 ≤ a ∧ a ≤ 1 ∧ a ≤ b

theorem Block.join {a b c d : Rat} (x : Block a b) (y : Block c d) :
    Block (a + (1-a)*c) (b+d) := by
  obtain ⟨ha,ha',ha''⟩ := x
  obtain ⟨hc,hc',hc''⟩ := y
  have h := Rat.mul_le_mul_of_nonneg_left hc' (show 0 ≤ 1-a by grind)
  have h' := Rat.mul_nonneg ha hc
  have h'' := Rat.mul_nonneg (show 0 ≤ 1-a by grind) hc
  unfold Block
  grind

theorem Block.repeated {a b : Rat} (x : Block a b) (n : Nat) :
    Block (1 - (1-a)^n) ((n : Rat)*b) := by
  induction n with
  | zero => simp [Block]; decide +kernel
  | succ n ih =>
    have h := x.join ih
    rw [Rat.pow_succ, Rat.natCast_add, show ((1:Nat):Rat) = 1 from rfl]
    have ha : 1 - (1-a)^n * (1-a) = a + (1-a)*(1 - (1-a)^n) := by grind
    have hb : ((n : Rat)+1)*b = b + n*b := by grind
    rw [ha,hb]
    exact h

def c (n : Nat) : Rat := (falling n 7 : Rat)*reject^7 / (fac 7 : Rat)
def o : Rat := (falling 87 11 : Rat)*(repeatRate 76)^11 / (fac 11 : Rat)

theorem quota_block (n : Nat) : Block (quota n) (c n) :=
  ⟨tail_nonneg raw_valid n 7, tail_le_one raw_valid n 7, quota_bound n⟩

def maskCount : Nat := 301*162 + 4*(78+131072)

/-- Product law for independently drawn masks and whole tapes, assuming
uniform canonical candidates conditional on each successful raw quota.
The 7 short tapes cover z, λ and five folds. -/
def failure : Rat :=
  1 - (1-reject^5)^maskCount * (1-quota 3698) * (1-quota 10)^7 *
    (1-baseOOD) * (1-quota 93) * (1-occupancy)

def ceiling : Rat :=
  (((((maskCount : Rat)*reject^5 + c 3698) + 7*c 10) + baseOOD) + c 93) + o

theorem union_bound : Block failure ceiling := by
  have x : Block (reject^5) (reject^5) := by unfold Block; decide +kernel
  have z : Block baseOOD baseOOD := by unfold Block; decide +kernel
  have y : Block occupancy o :=
    ⟨tail_nonneg collision_valid _ _, tail_le_one collision_valid _ _, occupancy_bound⟩
  have h := (((((x.repeated maskCount).join (quota_block 3698)).join
    ((quota_block 10).repeated 7)).join z).join (quota_block 93)).join y
  have e (u v : Rat) : (1-u) + (1-(1-u))*v = 1 - u*(1-v) := by grind
  have f (u : Rat) : 1 - (1 - u) = u := by grind
  simp only [e] at h
  simp only [f, show ((7 : Nat) : Rat) = 7 from rfl] at h
  exact h

set_option maxRecDepth 8192 in
set_option maxHeartbeats 2000000 in
theorem ceiling_bound : ceiling < 1 / 2^139 := by decide +kernel

/-- One ideal attempt. This is a bound on honest failure, separate from
the distance between a programmed transcript and the real proof. -/
theorem abort : failure < 1 / 2^139 :=
  Std.lt_of_le_of_lt union_bound.2.2 ceiling_bound

end Fastpq.Security.HybridAbort
