import Iroha.Isi.Soracloud.Base

/-!
# Shared-lease proration and refunds

`prorated_window_fee`, `divide_quantity_by_member_count` and the split of `distribute_hf_join_refunds`
in exact `10^-28` units. The split is exact: the refunds sum to the join fee for every fee and
member count, and no two members differ by more than one quantum. The settlement asset admits every
share.
-/

namespace Iroha.Isi.Soracloud.Hf

/-- `Quantity::scale` of the canonical representation. -/
def scaleOf (q : Nat) : Nat := ((List.range 29).find? fun s => q % 10 ^ (28 - s) == 0).getD 28

/-- `hf_shared_lease_fee_scale`: nine places or those of the fee, within the settlement asset's. -/
def feeScale (sp : NumericSpec) (fee : Nat) : Nat :=
  match sp.scale with
  | none => max (scaleOf fee) 9
  | some limit => min (max (scaleOf fee) 9) limit

/-- One unit of the last place at a scale. -/
def quantum (s : Nat) : Nat := 10 ^ (28 - s)

theorem quantum_pos (s : Nat) : 0 < quantum s := Nat.pos_of_ne_zero (by simp [quantum])

/-- Round `num / den` toward zero at scale `s`. -/
def roundDown (num den s : Nat) : Nat := num / (den * quantum s) * quantum s

/-- A canonical result of a rounded decimal operation. -/
def rounded (num den s : Nat) : Option Nat :=
  if den = 0 then none
  else if representable (roundDown num den s) then some (roundDown num den s) else none

/-- `prorated_window_fee`. -/
def prorate (fee remaining term s : Nat) : Option Nat := rounded (fee * remaining) term s

/-- `divide_quantity_by_member_count`. -/
def perMember (amount n s : Nat) : Option Nat := rounded amount n s

/-- The settlement asset admits every multiple of the shares' last place. -/
theorem admits_share {sp : NumericSpec} {fee q : Nat} (h : quantum (feeScale sp fee) ∣ q) :
    sp.admits q = true := by
  unfold NumericSpec.admits
  unfold feeScale at h
  cases hs : sp.scale with
  | none => rfl
  | some limit =>
    simp only [hs] at h
    simp only [beq_iff_eq]
    refine Nat.mod_eq_zero_of_dvd (Nat.dvd_trans ?_ h)
    exact Nat.pow_dvd_pow 10 (by
      have := Nat.min_le_right (max (scaleOf fee) 9) limit
      unfold maxScale; omega)

theorem roundDown_dvd (num den s : Nat) : quantum s ∣ roundDown num den s := Nat.dvd_mul_left _ _

theorem roundDown_le (num den s : Nat) : roundDown num den s * den ≤ num := by
  unfold roundDown
  have := Nat.div_mul_le_self num (den * quantum s)
  calc num / (den * quantum s) * quantum s * den
      = num / (den * quantum s) * (den * quantum s) := by
        rw [Nat.mul_assoc, Nat.mul_comm (quantum s) den]
    _ ≤ num := this

theorem rounded_spec {num den s r : Nat} (h : rounded num den s = some r) :
    0 < den ∧ r = roundDown num den s ∧ r * den ≤ num := by
  unfold rounded at h
  split at h
  · cases h
  · rename_i hd
    split at h
    · cases h
      exact ⟨Nat.pos_of_ne_zero hd, rfl, roundDown_le _ _ _⟩
    · cases h

/-- A prorated fee never exceeds the fee while the remaining time is within the term. -/
theorem prorate_le {fee remaining term s r : Nat} (h : prorate fee remaining term s = some r)
    (ht : remaining ≤ term) : r ≤ fee := by
  obtain ⟨hp, _, hle⟩ := rounded_spec h
  refine Nat.le_of_mul_le_mul_right (Nat.le_trans hle ?_) hp
  exact Nat.mul_le_mul_left fee ht

/-! ## Exact split -/

/-- Hand out one extra quantum to the first members while the residual lasts. -/
def split (u base : Nat) : Nat → Nat → List Nat
  | 0, _ => []
  | n + 1, residual =>
    if u ≤ residual then (base + u) :: split u base n (residual - u)
    else base :: split u base n residual

/-- What is left after the split. -/
def leftover (u : Nat) : Nat → Nat → Nat
  | 0, residual => residual
  | n + 1, residual =>
    if u ≤ residual then leftover u n (residual - u) else leftover u n residual

theorem split_length (u base : Nat) : ∀ n r, (split u base n r).length = n
  | 0, _ => rfl
  | n + 1, r => by unfold split; split <;> simp [split_length u base n]

theorem split_sum (u base : Nat) : ∀ n r,
    (split u base n r).sum + leftover u n r = n * base + r
  | 0, r => by simp [split, leftover]
  | n + 1, r => by
    unfold split leftover
    by_cases h : u ≤ r
    · simp only [h, if_true, List.sum_cons]
      have := split_sum u base n (r - u)
      rw [Nat.succ_mul]; omega
    · simp only [h, if_false, List.sum_cons]
      have := split_sum u base n r
      rw [Nat.succ_mul]; omega

theorem leftover_lt (u : Nat) : ∀ n r, r < u → leftover u n r = r
  | 0, _, _ => rfl
  | n + 1, r, h => by unfold leftover; rw [if_neg (Nat.not_le.2 h)]; exact leftover_lt u n r h

theorem leftover_mul (u : Nat) (hu : 0 < u) : ∀ n k, k ≤ n → leftover u n (k * u) = 0
  | 0, k, h => by rw [Nat.le_zero.1 h]; simp [leftover]
  | n + 1, 0, _ => by
    rw [Nat.zero_mul]; exact leftover_lt u (n + 1) 0 hu
  | n + 1, k + 1, h => by
    unfold leftover
    rw [if_pos (by rw [Nat.succ_mul]; exact Nat.le_add_left _ _), Nat.succ_mul, Nat.add_sub_cancel]
    exact leftover_mul u hu n k (Nat.le_of_succ_le_succ h)

theorem split_bounds (u base : Nat) : ∀ n r, ∀ x ∈ split u base n r, base ≤ x ∧ x ≤ base + u
  | 0, _, x, h => by simp [split] at h
  | n + 1, r, x, h => by
    unfold split at h
    split at h
    · rcases List.mem_cons.1 h with rfl | h
      · exact ⟨Nat.le_add_right _ _, Nat.le_refl _⟩
      · exact split_bounds u base n _ x h
    · rcases List.mem_cons.1 h with rfl | h
      · exact ⟨Nat.le_refl _, Nat.le_add_right _ _⟩
      · exact split_bounds u base n _ x h

theorem split_dvd {u base : Nat} (hb : u ∣ base) : ∀ n r, ∀ x ∈ split u base n r, u ∣ x
  | 0, _, x, h => by simp [split] at h
  | n + 1, r, x, h => by
    unfold split at h
    split at h
    · rcases List.mem_cons.1 h with rfl | h
      · exact Nat.dvd_add hb (Nat.dvd_refl u)
      · exact split_dvd hb n _ x h
    · rcases List.mem_cons.1 h with rfl | h
      · exact hb
      · exact split_dvd hb n _ x h

/-- The refund list of `distribute_hf_join_refunds`, with its checked arithmetic. -/
def refunds (fee n s : Nat) : Option (List Nat) := do
  let base ← perMember fee n s
  let spread ← checkedMul base n
  let residual ← checkedSub fee spread
  if representable (base + quantum s) ∧ leftover (quantum s) n residual = 0
  then some (split (quantum s) base n residual) else none

/-- Conservation of the join fee: the refunds sum to it exactly, one per member, and each is a
multiple of the last place. -/
theorem refunds_exact {fee n s : Nat} {l : List Nat} (h : refunds fee n s = some l) :
    l.sum = fee ∧ l.length = n ∧ ∀ x ∈ l, quantum s ∣ x := by
  unfold refunds at h
  simp only [Option.bind_eq_bind, Option.bind_eq_some_iff] at h
  obtain ⟨base, hb, spread, hs, residual, hr, h⟩ := h
  split at h
  · rename_i hz
    cases h
    obtain ⟨_, rfl⟩ := checkedMul_eq_some.1 hs
    obtain ⟨hle, _, rfl⟩ := checkedSub_eq_some.1 hr
    have := split_sum (quantum s) base n (fee - base * n)
    rw [hz.2] at this
    refine ⟨?_, split_length _ _ _ _, split_dvd ?_ _ _⟩
    rotate_left
    · rw [(rounded_spec hb).2.1]; exact roundDown_dvd _ _ _
    rw [Nat.mul_comm n base] at this
    omega
  · cases h

/-- The residual check never fails: rounding leaves less than one quantum per member. -/
theorem leftover_zero {fee n s base : Nat} (hf : quantum s ∣ fee)
    (hb : perMember fee n s = some base) : leftover (quantum s) n (fee - base * n) = 0 := by
  obtain ⟨hn, rfl, _⟩ := rounded_spec hb
  have hu := quantum_pos s
  obtain ⟨m, hm⟩ := hf
  unfold roundDown
  generalize quantum s = u at *
  subst hm
  have hq : u * m / (n * u) = m / n := by
    rw [Nat.mul_comm u m, Nat.mul_div_mul_right _ _ hu]
  have hd : n * (m / n) + m % n = m := Nat.div_add_mod m n
  have hres : u * m - m / n * u * n = m % n * u := by
    have e : u * m = m / n * u * n + m % n * u := by
      conv => lhs; rw [← hd]
      rw [Nat.mul_add, Nat.mul_comm u (m % n)]
      congr 1
      rw [Nat.mul_comm (m / n) u, Nat.mul_assoc, Nat.mul_comm n]
    omega
  rw [hq, hres]
  exact leftover_mul u hu n _ (Nat.le_of_lt (Nat.mod_lt _ hn))

/-- The only refusals of the split are domain overflows. -/
theorem refunds_total {fee n s base : Nat} (hf : quantum s ∣ fee)
    (hb : perMember fee n s = some base)
    (h1 : representable (base * n) = true) (h2 : representable (fee - base * n) = true)
    (h3 : representable (base + quantum s) = true) : ∃ l, refunds fee n s = some l := by
  have hle : base * n ≤ fee := (rounded_spec hb).2.2
  unfold refunds
  rw [hb]
  simp only [Option.bind_eq_bind, Option.bind_some]
  rw [show checkedMul base n = some (base * n) from checkedMul_eq_some.2 ⟨h1, rfl⟩]
  simp only [Option.bind_some]
  rw [show checkedSub fee (base * n) = some (fee - base * n) from
    checkedSub_eq_some.2 ⟨hle, h2, rfl⟩]
  simp only [Option.bind_some]
  rw [if_pos ⟨h3, leftover_zero hf hb⟩]
  exact ⟨_, rfl⟩

end Iroha.Isi.Soracloud.Hf
